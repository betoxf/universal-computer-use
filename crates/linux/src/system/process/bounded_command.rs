use std::ffi::OsString;
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};

use super::bounded_capture::{
    Capture, EOF_GRACE, Files, STDERR_CAP_BYTES, StreamKind, start_drain,
};

use super::group_members::group_has_running_member;
use super::interrupt_forwarding::{ActiveGroup, BlockedSignals};

pub(crate) const STDERR_TAIL_BYTES: usize = 4096;
pub(crate) const OUTPUT_LIMIT_KIND: &str = "subprocess_output_limit";
#[cfg(test)]
pub(crate) const DEFAULT_STDOUT_CAP_BYTES: usize = 8 * 1024 * 1024;
const MAX_CLEANUP_RESERVE: Duration = Duration::from_millis(250);
const TERM_GRACE: Duration = Duration::from_millis(100);
const FIRST_PAUSE: Duration = Duration::from_millis(1);
const LONGEST_PAUSE: Duration = Duration::from_millis(20);
pub(crate) struct BoundedCommand {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<(OsString, OsString)>,
    pub(crate) working_dir: PathBuf,
    pub(crate) deadline: Deadline,
    pub(crate) stdin: Option<Vec<u8>>,
    pub(crate) policy: RunPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamMode {
    /// Output is drained live and interrupts are forwarded to the child group.
    Pipe,
    /// Output lands in memory files, the host's signal handlers stay untouched and a server the
    /// tool forked keeps running after the tool exits. A deadline still stops the whole group.
    File,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RunPolicy {
    pub(crate) mode: StreamMode,
    pub(crate) stdout_cap_bytes: usize,
    pub(crate) forward_stdin: bool,
}

impl RunPolicy {
    #[cfg(test)]
    pub(crate) const fn piped() -> Self {
        Self {
            mode: StreamMode::Pipe,
            stdout_cap_bytes: DEFAULT_STDOUT_CAP_BYTES,
            forward_stdin: false,
        }
    }

    pub(crate) const fn filed(stdout_cap_bytes: usize) -> Self {
        Self {
            mode: StreamMode::File,
            stdout_cap_bytes,
            forward_stdin: false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct BoundedOutput {
    pub(crate) status: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr_tail: Vec<u8>,
}

pub(crate) fn run(command: &BoundedCommand) -> Result<BoundedOutput, AdapterError> {
    let remaining = command.deadline.remaining();
    if remaining.is_zero() {
        return Err(AdapterError::timeout(
            "The command has no cleanup budget left",
        ));
    }
    let work_deadline = command
        .deadline
        .reserving((remaining / 4).min(MAX_CLEANUP_RESERVE));
    let forwards = command.policy.mode == StreamMode::Pipe;
    let blocked = forwards.then(BlockedSignals::block);
    let active = forwards.then(ActiveGroup::reserve).transpose()?;
    let files = match command.policy.mode {
        StreamMode::Pipe => None,
        StreamMode::File => Some(Files::new(command.policy.stdout_cap_bytes)?),
    };
    let mut child = spawn(command, files.as_ref())?;
    let group = i32::try_from(child.id()).map_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
        AdapterError::internal("The child process id does not fit a process group id")
    })?;
    if let Some(active) = &active {
        active.bind(group);
    }
    drop(blocked);
    feed_stdin(&mut child, command.stdin.as_deref());
    let capture = match files {
        Some(files) => Capture::Files(files),
        None => Capture::Pipes {
            stdout: child
                .stdout
                .take()
                .map(|pipe| start_drain(pipe, StreamKind::Whole, command.policy.stdout_cap_bytes)),
            stderr: child
                .stderr
                .take()
                .map(|pipe| start_drain(pipe, StreamKind::Tail, STDERR_CAP_BYTES)),
        },
    };
    let observed = wait_for_exit(&child, &capture, work_deadline);
    let grace = command.deadline.remaining().min(EOF_GRACE);
    let mut failures = Vec::new();
    let leader_held = !matches!(observed, Ok(Exit::ReapedElsewhere));
    if leader_held && (forwards || observed.is_err()) {
        stop_group(group, command.deadline, &mut failures);
    }
    if let Some(active) = &active {
        active.release();
    }
    let status = reap(&mut child, command.deadline, &mut failures);
    match observed {
        Ok(_) => capture.finish(status, grace),
        Err(error) => {
            let mut error = if capture.exceeded() {
                capture.limit_error()
            } else {
                error
            };
            if !failures.is_empty() {
                error = error.with_platform_detail(failures.join("; "));
            }
            Err(error)
        }
    }
}

fn clear_signal_mask() -> std::io::Result<()> {
    let mut empty: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe { libc::sigemptyset(&mut empty) };
    unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut()) };
    Ok(())
}

fn spawn(command: &BoundedCommand, files: Option<&Files>) -> Result<Child, AdapterError> {
    let mut builder = Command::new(&command.program);
    unsafe { builder.pre_exec(clear_signal_mask) };
    builder
        .args(&command.args)
        .env_clear()
        .envs(command.env.iter().map(|(name, value)| (name, value)))
        .current_dir(&command.working_dir)
        .stdin(if command.stdin.is_some() {
            Stdio::piped()
        } else if command.policy.forward_stdin {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .process_group(0);
    match files.map(Files::stdio).transpose() {
        Ok(Some((stdout, stderr))) => builder.stdout(stdout).stderr(stderr),
        Ok(None) => builder.stdout(Stdio::piped()).stderr(Stdio::piped()),
        Err(error) => return Err(not_started(&error)),
    };
    builder.spawn().map_err(|error| not_started(&error))
}

pub(super) fn not_started(error: &std::io::Error) -> AdapterError {
    AdapterError::internal(format!("Could not start the command: {error}"))
        .with_disposition(DeliverySemantics::not_delivered())
}

fn feed_stdin(child: &mut Child, payload: Option<&[u8]>) {
    let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), payload.map(<[u8]>::to_vec)) else {
        return;
    };
    std::thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
    });
}

/// How the command's leader ended. `Held` keeps it a zombie, so its pid and group id stay taken until `reap`;
/// `ReapedElsewhere` means another waiter freed them, so the group is never signalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    Held,
    ReapedElsewhere,
}

fn wait_for_exit(
    child: &Child,
    capture: &Capture,
    deadline: Deadline,
) -> Result<Exit, AdapterError> {
    let mut pause = FIRST_PAUSE;
    loop {
        if capture.exceeded() {
            return Err(AdapterError::internal(
                "The command output went over its cap",
            ));
        }
        match leader_exited(child.id()) {
            Ok(true) => return Ok(Exit::Held),
            Ok(false) => {}
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                return Ok(Exit::ReapedElsewhere);
            }
            Err(error) => {
                return Err(AdapterError::internal(format!(
                    "Could not read the command status: {error}"
                )));
            }
        }
        let slice = deadline
            .remaining_slice(pause)
            .map_err(|_| AdapterError::timeout("The command did not finish in time"))?;
        std::thread::sleep(slice);
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

/// Whether the child exited, seen with `WNOWAIT`: the child stays a zombie, so its group id cannot name another
/// group while this process signals it.
fn leader_exited(pid: u32) -> std::io::Result<bool> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    if unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } != 0 {
        let error = std::io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EINTR) => Ok(false),
            _ => Err(error),
        };
    }
    Ok(unsafe { info.si_pid() } != 0)
}

fn stop_group(group: i32, deadline: Deadline, failures: &mut Vec<String>) {
    signal_group(group, libc::SIGTERM, failures);
    let grace = deadline.capped(TERM_GRACE);
    while !grace.is_expired() && group_has_running_member(group) {
        std::thread::sleep(grace.remaining().min(Duration::from_millis(5)));
    }
    signal_group(group, libc::SIGKILL, failures);
}

/// Frees the leader's pid, and with it the group id, once nothing will signal the group again.
fn reap(child: &mut Child, deadline: Deadline, failures: &mut Vec<String>) -> ExitStatus {
    let mut pause = FIRST_PAUSE;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                return ExitStatus::from_raw(libc::SIGTERM);
            }
            Ok(None) if !deadline.is_expired() => {
                std::thread::sleep(deadline.remaining().min(pause));
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
            Ok(None) | Err(_) => {
                failures.push("the command could not be reaped before the deadline".to_owned());
                return ExitStatus::from_raw(libc::SIGKILL);
            }
        }
    }
}

fn signal_group(group: i32, signal: i32, failures: &mut Vec<String>) {
    if unsafe { libc::kill(-group, signal) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            failures.push(format!("signal {signal} to process group {group}: {error}"));
        }
    }
}

#[cfg(test)]
#[path = "bounded_command_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "bounded_command_leader_tests.rs"]
mod leader_tests;
