use std::collections::HashSet;
use std::path::{Path, PathBuf};

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionLease, LaunchArrival,
    LaunchFacts, ProcessId, system::launch_options::LaunchOptions,
    system::launch_result::LaunchResult,
};

use super::super::launch_path::{image_file_name, resolve_executable};
use super::super::process_identity;
use super::super::process_table::{ProcessRow, process_snapshot};
use super::launch_roots::{same_image_roots, started_ms_of};

pub(super) fn prepare(
    id: &str,
    options: &LaunchOptions,
    deadline: Deadline,
    lease: &InteractionLease,
) -> Result<(PathBuf, Option<LaunchResult>), AdapterError> {
    let matches = same_image_roots(matching_processes(image_file_name(id))?, started_ms_of);
    if !options.attach_if_running {
        if !matches.is_empty() {
            let pids: Vec<ProcessId> = matches.iter().map(|row| row.pid).collect();
            return Err(agent_desktop_core::launch_already_running(id, &pids));
        }
        return Ok((resolve_executable(id)?, None));
    }

    let executable = resolve_executable(id)?;
    if !options.args.is_empty() {
        return Ok((executable, None));
    }
    let windowed = if matches.is_empty() {
        None
    } else {
        super::launch_watch::windowed_pids(deadline)
    };
    let mut exact_matches = Vec::new();
    for row in matches {
        let Some(process) = ProcessPin::open(row.pid) else {
            continue;
        };
        let Some(image_path) = process.image_path() else {
            continue;
        };
        if same_executable_path(&executable, &image_path) {
            let identity =
                process_identity::ProcessIdentity::capture(row.pid)?.ok_or_else(|| {
                    AdapterError::new(
                        ErrorCode::AppUnresponsive,
                        "Running process has no exact process instance token",
                    )
                })?;
            exact_matches.push((row, identity, process));
        }
    }
    let owns_window: Vec<bool> = exact_matches
        .iter()
        .map(|(row, _, _)| {
            windowed
                .as_ref()
                .is_none_or(|pids| pids.contains(&row.pid.get()))
        })
        .collect();
    match attach_plan(&owns_window) {
        AttachPlan::Ambiguous => {
            let pids = exact_matches
                .iter()
                .zip(&owns_window)
                .filter(|(_, owns)| **owns)
                .map(|((row, _, _), _)| row.pid)
                .collect::<Vec<_>>();
            return Err(super::ambiguous_apps(&pids));
        }
        AttachPlan::Spawn => {}
        AttachPlan::Attach(index) => {
            let (row, identity, _process) = exact_matches.swap_remove(index);
            let token = identity.token();
            let target = super::launch_watch::Target {
                pid: row.pid,
                process_instance: &token,
                started_ms: identity.started_unix_ms(),
                resident: None,
            };
            let sighting = super::observe_window(&target, options, deadline)?;
            let window = sighting.seen.map(|seen| seen.window);
            let activation = options
                .activate
                .then(|| {
                    window.as_ref().map(|window| {
                        crate::system::window::window_activate::focus_window(window, lease)
                    })
                })
                .flatten();
            let mut result = super::launch_result(super::Reported {
                id,
                pid: row.pid,
                process_instance: token,
                window,
                arrival: LaunchArrival::Attached,
                suggestion: None,
            });
            if let Some(answer) = activation {
                let (facts, note) = activation_outcome(LaunchArrival::Attached.facts(), answer);
                result.disposition = facts.disposition();
                result.guidance.suggestion = note;
            }
            return Ok((executable, Some(result)));
        }
    }
    Ok((executable, None))
}

/// What a packaged launch does about instances of the id that already run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    Attach(ProcessId),
    Activate,
}

/// Chooses between attaching to a running instance of a packaged application
/// and activating the id.
///
/// The activation manager has no way to start a packaged application without
/// raising it, so a launch that asked for no activation attaches to the one
/// instance that shows a window and never calls it. A launch that carries
/// arguments or asked for activation needs the activation manager, which
/// forwards the arguments and raises the instance, and one that may not attach
/// refuses while an instance runs. Only a windowed instance can be attached
/// to, the way [`attach_plan`] decides it for a classic launch: one kept in the
/// tray is activated so it brings its own window forward, and several windowed
/// instances make a bare attach ambiguous. An unreadable window list is no
/// reason to raise the app either, so it counts every instance as windowed.
pub(super) fn start_decision(
    id: &str,
    options: &LaunchOptions,
    running: impl FnOnce(&str) -> Result<Vec<ProcessId>, AdapterError>,
    windowed: impl FnOnce() -> Option<HashSet<u32>>,
) -> Result<Start, AdapterError> {
    if !options.attach_if_running {
        refuse_if_running(id, &running(id)?)?;
        return Ok(Start::Activate);
    }
    if options.activate || !options.args.is_empty() {
        return Ok(Start::Activate);
    }
    let running = running(id)?;
    if running.is_empty() {
        return Ok(Start::Activate);
    }
    let shown = windowed();
    let owning: Vec<ProcessId> = running
        .into_iter()
        .filter(|pid| shown.as_ref().is_none_or(|pids| pids.contains(&pid.get())))
        .collect();
    match owning.as_slice() {
        [] => Ok(Start::Activate),
        [pid] => Ok(Start::Attach(*pid)),
        several => Err(super::ambiguous_apps(several)),
    }
}

/// The refusal a launch that may not attach gives while an instance of the id
/// runs.
pub(super) fn refuse_if_running(id: &str, running: &[ProcessId]) -> Result<(), AdapterError> {
    if running.is_empty() {
        Ok(())
    } else {
        Err(agent_desktop_core::launch_already_running(id, running))
    }
}

/// What the raise of a running instance's window answered the launch. A window
/// already in front satisfies the activation without a send, so the launch
/// does not claim a dispatch it never made. A refusal is reported in the
/// suggestion because attaching to the running instance itself succeeded.
pub(super) fn activation_outcome(
    attached: LaunchFacts,
    answer: Result<DeliverySemantics, AdapterError>,
) -> (LaunchFacts, Option<String>) {
    match answer {
        Ok(delivery) => (
            LaunchFacts {
                activation_dispatched: delivery != DeliverySemantics::not_delivered(),
                postcondition_observed: delivery == DeliverySemantics::delivered_verified()
                    || delivery == DeliverySemantics::not_delivered(),
                ..attached
            },
            None,
        ),
        Err(error) => (
            LaunchFacts {
                activation_dispatched: error.disposition != DeliverySemantics::not_delivered(),
                postcondition_observed: false,
                ..attached
            },
            Some(format!(
                "The window could not be brought forward: {}",
                error.message
            )),
        ),
    }
}

/// What a launch without arguments does about the running instances of its
/// program. A launch that carries arguments never gets here: attaching would
/// drop them, so it always spawns and the program forwards them the way the
/// system does, however many instances run. Only an instance that shows a
/// window can be attached to: a program that runs without one, such as an
/// application kept in the tray, is spawned again so that it can bring its
/// window forward itself. Several instances with a window make only a bare
/// attach ambiguous, because only a bare attach has to choose one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttachPlan {
    Spawn,
    Attach(usize),
    Ambiguous,
}

/// `owns_window` holds one entry per running instance: whether it owns an
/// agent-facing window.
pub(super) fn attach_plan(owns_window: &[bool]) -> AttachPlan {
    let mut windowed = owns_window
        .iter()
        .enumerate()
        .filter(|(_, owns)| **owns)
        .map(|(index, _)| index);
    match (windowed.next(), windowed.next()) {
        (None, _) => AttachPlan::Spawn,
        (Some(index), None) => AttachPlan::Attach(index),
        (Some(_), Some(_)) => AttachPlan::Ambiguous,
    }
}

pub(super) fn matching_processes(image: &str) -> Result<Vec<ProcessRow>, AdapterError> {
    Ok(process_snapshot()?
        .into_iter()
        .filter(|row| row.name.eq_ignore_ascii_case(image))
        .collect())
}

pub(super) fn same_file(expected: &Path, actual: &Path) -> bool {
    same_executable_path(expected, actual)
}

/// The image file of a running process, or `None` when it cannot be read.
pub(super) fn image_of(pid: ProcessId) -> Option<PathBuf> {
    ProcessPin::open(pid)?.image_path()
}

fn same_executable_path(expected: &Path, actual: &Path) -> bool {
    std::fs::canonicalize(expected)
        .ok()
        .zip(std::fs::canonicalize(actual).ok())
        .is_some_and(|(expected, actual)| expected == actual)
}

#[cfg(target_os = "windows")]
struct ProcessPin(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl ProcessPin {
    fn open(pid: ProcessId) -> Option<Self> {
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, u32::from(pid)) };
        (!handle.is_null()).then_some(Self(handle))
    }

    fn image_path(&self) -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;

        let mut buffer = vec![0_u16; 32_768];
        let mut size = buffer.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, buffer.as_mut_ptr(), &mut size) };
        if ok == 0 || size == 0 {
            return None;
        }
        Some(PathBuf::from(std::ffi::OsString::from_wide(
            &buffer[..size as usize],
        )))
    }
}

#[cfg(target_os = "windows")]
impl Drop for ProcessPin {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(not(target_os = "windows"))]
struct ProcessPin;

#[cfg(not(target_os = "windows"))]
impl ProcessPin {
    fn open(_pid: ProcessId) -> Option<Self> {
        None
    }

    fn image_path(&self) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
#[path = "launch_attach_tests.rs"]
mod tests;
