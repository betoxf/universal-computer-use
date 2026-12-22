use super::{
    BoundedCommand, DEFAULT_STDOUT_CAP_BYTES, STDERR_TAIL_BYTES, StreamKind, run, start_drain,
};
use crate::system::process::bounded_capture::Capture;
use agent_desktop_core::{Deadline, ErrorCode};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(in crate::system::process) const PID_FILE_ENV: &str = "AD_BOUNDED_TEST_PID_FILE";
pub(in crate::system::process) const SCRIPT_ENV: &str = "AD_BOUNDED_TEST_SCRIPT";
pub(in crate::system::process) const OBEYS_TERM: &str = "echo $$ > \"$1\"; sleep 30; :";
pub(in crate::system::process) const IGNORES_TERM: &str =
    "trap '' TERM; echo $$ > \"$1\"; sleep 30; :";

pub(in crate::system::process) fn command(
    script: &str,
    pid_file: &Path,
    timeout: Duration,
) -> BoundedCommand {
    BoundedCommand {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            script.into(),
            "sh".into(),
            pid_file.display().to_string(),
        ],
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        working_dir: std::env::temp_dir(),
        deadline: Deadline::from_duration(timeout).unwrap(),
        stdin: None,
        policy: super::RunPolicy::piped(),
    }
}

pub(in crate::system::process) fn pid_file(_label: &str) -> PathBuf {
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-bounded").into_path();
    dir.join("pid")
}

pub(in crate::system::process) fn group_has_running_member(group: i32) -> bool {
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .any(|pid| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            let rest = stat
                .rsplit_once(')')
                .map_or("", |(_, rest)| rest.trim_start());
            let mut fields = rest.split_whitespace();
            let state = fields.next().unwrap_or("Z");
            let process_group = fields.nth(1).and_then(|field| field.parse::<i32>().ok());
            state != "Z" && process_group == Some(group)
        })
}

pub(in crate::system::process) fn group_ends(group: i32) -> bool {
    let started = Instant::now();
    while group_has_running_member(group) {
        if started.elapsed() > Duration::from_secs(10) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn deadline_stops_the_whole_group_including_a_term_ignoring_leader() {
    let pids = pid_file("deadline");
    let script = "trap '' TERM; echo $$ > \"$1\"; sleep 30 & wait";
    let started = Instant::now();

    let error = run(&command(script, &pids, Duration::from_secs(2)))
        .expect_err("the command must time out");

    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(group_ends(wait_for_pid(&pids)));
}

#[test]
fn stderr_flood_is_a_limit_error_with_a_tail_and_no_survivor() {
    let pids = pid_file("flood");
    let script = "echo $$ > \"$1\"; yes | head -c 20971520 >&2; sleep 30";

    let error = run(&command(script, &pids, Duration::from_secs(20)))
        .expect_err("the flood must be refused");

    let details = error.details.expect("limit details");
    assert_eq!(details["kind"], "subprocess_output_limit");
    assert_eq!(
        details["stderr_tail"].as_str().unwrap().len(),
        STDERR_TAIL_BYTES
    );
    assert!(group_ends(wait_for_pid(&pids)));
}

#[test]
fn a_signal_death_reports_128_plus_the_signal() {
    let pids = pid_file("signal");

    let output = run(&command("kill -TERM $$", &pids, Duration::from_secs(5))).unwrap();

    assert_eq!(output.status, Some(143));
}

#[test]
fn stdout_and_a_stderr_tail_come_back_on_a_normal_exit() {
    let pids = pid_file("normal");
    let script = "echo out; yes e | head -c 10000 >&2; exit 3";

    let output = run(&command(script, &pids, Duration::from_secs(5))).unwrap();

    assert_eq!(output.status, Some(3));
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr_tail.len(), STDERR_TAIL_BYTES);
}

#[test]
#[ignore = "re-executed as a child by an_interrupted_host_takes_the_active_group_with_it"]
fn helper_runs_a_slow_command() {
    let Some(pid_file) = std::env::var_os(PID_FILE_ENV) else {
        return;
    };
    let script = std::env::var(SCRIPT_ENV).unwrap_or_default();
    let _ = run(&command(
        &script,
        Path::new(&pid_file),
        Duration::from_secs(60),
    ));
}

#[test]
fn an_interrupted_host_takes_the_active_group_with_it() {
    assert_group_dies_with_host("obeys", OBEYS_TERM);
}

#[test]
fn an_interrupted_host_kills_a_group_that_ignores_term() {
    assert_group_dies_with_host("ignores", IGNORES_TERM);
}

pub(in crate::system::process) fn helper_name(helper: &str) -> String {
    let module = module_path!();
    let local = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{local}::{helper}")
}

fn assert_group_dies_with_host(label: &str, script: &str) {
    let pids = pid_file(&format!("host-{label}"));
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            &helper_name("helper_runs_a_slow_command"),
        ])
        .env(PID_FILE_ENV, &pids)
        .env(SCRIPT_ENV, script)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let group = loop {
        if let Ok(pid) = std::fs::read_to_string(&pids)
            .unwrap_or_default()
            .trim()
            .parse::<i32>()
        {
            break pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the helper never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(group_has_running_member(group));

    unsafe { libc::kill(host.id() as i32, libc::SIGTERM) };
    host.wait().unwrap();

    let survived = !group_ends(group);
    if survived {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    assert!(!survived, "the group outlived its interrupted host");
}

#[test]
fn a_grandchild_holding_stdout_does_not_outlive_a_successful_run() {
    let pids = pid_file("grandchild");
    let script = "echo $$ > \"$1\"; sleep 30 & exit 0";

    let output = run(&command(script, &pids, Duration::from_secs(10))).unwrap();

    assert_eq!(output.status, Some(0));
    assert!(group_ends(wait_for_pid(&pids)));
}

pub(in crate::system::process) fn wait_for_pid(path: &Path) -> i32 {
    let started = Instant::now();
    loop {
        if let Ok(pid) = std::fs::read_to_string(path)
            .unwrap_or_default()
            .trim()
            .parse::<i32>()
        {
            return pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the helper never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open_pipe() -> (std::fs::File, std::fs::File) {
    use std::os::fd::FromRawFd;
    let mut ends = [0_i32; 2];
    assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
    unsafe {
        (
            std::fs::File::from_raw_fd(ends[0]),
            std::fs::File::from_raw_fd(ends[1]),
        )
    }
}

#[test]
fn no_grace_left_is_a_timeout_and_never_a_truncated_success() {
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;
    let (reader, mut writer) = open_pipe();
    writer.write_all(&[b'x'; 1024]).unwrap();
    let drain = start_drain(reader, StreamKind::Whole, DEFAULT_STDOUT_CAP_BYTES);

    let outcome = Capture::Pipes {
        stdout: Some(drain),
        stderr: None,
    }
    .finish(std::process::ExitStatus::from_raw(0), Duration::ZERO);

    assert_eq!(outcome.unwrap_err().code, ErrorCode::Timeout);
}

#[test]
fn a_reader_that_never_sees_eof_does_not_block_a_success_with_grace_left() {
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;
    let (reader, mut writer) = open_pipe();
    writer.write_all(b"done\n").unwrap();
    let drain = start_drain(reader, StreamKind::Whole, DEFAULT_STDOUT_CAP_BYTES);

    let output = Capture::Pipes {
        stdout: Some(drain),
        stderr: None,
    }
    .finish(
        std::process::ExitStatus::from_raw(0),
        Duration::from_millis(100),
    )
    .unwrap();

    assert_eq!(output.stdout, b"done\n");
    drop(writer);
}

#[test]
fn stdin_bytes_reach_the_child_whole() {
    let mut spec = command("cat", &pid_file("stdin"), Duration::from_secs(10));
    spec.stdin = Some(vec![b'x'; 300_000]);
    let output = run(&spec).unwrap();
    assert_eq!(output.status, Some(0));
    assert_eq!(output.stdout.len(), 300_000);
}

#[test]
fn stdout_over_the_command_cap_is_an_output_limit_error() {
    let mut spec = command(
        "head -c 5000 /dev/zero",
        &pid_file("cap"),
        Duration::from_secs(10),
    );
    spec.policy.stdout_cap_bytes = 1000;
    let error = run(&spec).unwrap_err();
    let details = error.details.unwrap();
    assert_eq!(details["kind"], super::OUTPUT_LIMIT_KIND);
    assert_eq!(details["limit_bytes"], 1000);
}

#[test]
fn a_detached_child_holding_the_streams_does_not_delay_a_filed_command() {
    let mut spec = command(
        "sleep 5 & echo done",
        &pid_file("detached-file"),
        Duration::from_secs(10),
    );
    spec.policy = super::RunPolicy::filed(1024);
    let started = Instant::now();
    let output = run(&spec).unwrap();
    assert!(started.elapsed() < Duration::from_millis(100));
    assert_eq!(output.status, Some(0));
    assert_eq!(output.stdout, b"done\n");
}

#[test]
fn a_filed_command_leaves_the_server_it_forked_alive_and_a_piped_one_does_not() {
    for (policy, label, server_survives) in [
        (super::RunPolicy::filed(1024), "server-filed", true),
        (super::RunPolicy::piped(), "server-piped", false),
    ] {
        let pids = pid_file(label);
        let mut spec = command(
            "echo $$ > \"$1\"; sleep 30 >/dev/null 2>&1 & exit 0",
            &pids,
            Duration::from_secs(10),
        );
        spec.policy = policy;

        run(&spec).unwrap();

        let group = wait_for_pid(&pids);
        let started = Instant::now();
        let mut alive = group_has_running_member(group);
        while alive && !server_survives && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
            alive = group_has_running_member(group);
        }
        unsafe { libc::kill(-group, libc::SIGKILL) };
        assert_eq!(alive, server_survives, "{label}");
    }
}

#[test]
fn a_piped_command_waits_for_a_child_outside_its_group_up_to_the_grace() {
    let spec = command(
        "setsid sh -c 'echo $$ > \"$1\"; exec sleep 5' sh \"$1\" & while [ ! -s \"$1\" ]; do sleep 0.01; done; echo done",
        &pid_file("detached-pipe"),
        Duration::from_secs(10),
    );
    let started = Instant::now();
    run(&spec).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(200));
}

#[test]
fn a_filed_command_keeps_the_stderr_tail_and_the_stdout_cap() {
    let mut spec = command(
        "head -c 9000 /dev/zero | tr '\\0' e >&2; echo ok",
        &pid_file("filed-tail"),
        Duration::from_secs(10),
    );
    spec.policy = super::RunPolicy::filed(1024);
    let output = run(&spec).unwrap();
    assert_eq!(output.stderr_tail.len(), STDERR_TAIL_BYTES);
    let mut capped = command(
        "head -c 5000 /dev/zero",
        &pid_file("filed-cap"),
        Duration::from_secs(10),
    );
    capped.policy = super::RunPolicy::filed(1000);
    let details = run(&capped).unwrap_err().details.unwrap();
    assert_eq!(details["kind"], super::OUTPUT_LIMIT_KIND);
    assert_eq!(details["limit_bytes"], 1000);
}
