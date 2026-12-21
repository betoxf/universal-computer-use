//! The wait for a closed application to exit.
//!
//! A close request can be answered by a dialog instead of an exit: a save
//! prompt keeps the process alive until someone answers it. The wait ends in
//! exactly one of three ways, and only one of them says the application
//! exited.

use agent_desktop_core::{AdapterError, DeliverySemantics, ProcessId, SurfaceInfo};

#[cfg(target_os = "windows")]
use agent_desktop_core::Deadline;

/// Where the wait stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseWait {
    Waiting,
    Exited,
    Blocked,
    TimedOut,
}

/// What one look at the process showed. `Expired` carries the count of open
/// sheets read once the budget ran out, which is the only time they are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseSight {
    Gone,
    Alive,
    Expired { sheets: usize },
}

impl CloseWait {
    pub(crate) fn advance(self, sight: CloseSight) -> Self {
        match (self, sight) {
            (Self::Waiting, CloseSight::Gone) => Self::Exited,
            (Self::Waiting, CloseSight::Alive) => Self::Waiting,
            (Self::Waiting, CloseSight::Expired { sheets: 0 }) => Self::TimedOut,
            (Self::Waiting, CloseSight::Expired { .. }) => Self::Blocked,
            (ended, _) => ended,
        }
    }
}

/// The timeout of a wait that ended with the process still running. Sheets
/// that are open are named, because the application is waiting on them, not
/// busy.
pub(crate) fn unexited_error(
    timeout: AdapterError,
    app: &str,
    pid: ProcessId,
    force: bool,
    sheets: &[SurfaceInfo],
) -> AdapterError {
    let mut details = serde_json::json!({
        "app": app,
        "pid": u32::from(pid),
        "force": force,
    });
    let mut error = timeout;
    if !sheets.is_empty() {
        details["cause"] = serde_json::json!("dialog_pending");
        details["sheets"] = sheets
            .iter()
            .map(|sheet| serde_json::json!({ "id": sheet.id, "title": sheet.title }))
            .collect();
        error = error.with_suggestion(
            "A dialog is open and waiting for an answer, so the application has not exited. Run list-surfaces or snapshot to read it, answer it, or retry with --force.",
        );
    }
    error
        .with_details(details)
        .with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(target_os = "windows")]
const EXIT_POLL: std::time::Duration = std::time::Duration::from_millis(25);

#[cfg(target_os = "windows")]
const SHEET_PROBE_MS: u64 = 400;

#[cfg(target_os = "windows")]
pub(crate) fn wait_for_exit(
    id: &str,
    pid: ProcessId,
    instance: &str,
    force: bool,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    use super::close::after_termination;

    let mut state = CloseWait::Waiting;
    let mut sheets = Vec::new();
    loop {
        let sight =
            if super::close::process_observed_gone(pid, instance).map_err(after_termination)? {
                CloseSight::Gone
            } else if deadline.is_expired() {
                if !force {
                    sheets = open_sheets(pid, instance);
                }
                CloseSight::Expired {
                    sheets: sheets.len(),
                }
            } else {
                CloseSight::Alive
            };
        state = state.advance(sight);
        match state {
            CloseWait::Exited => return Ok(()),
            CloseWait::TimedOut | CloseWait::Blocked => {
                return Err(unexited_error(
                    deadline.timeout_error(),
                    id,
                    pid,
                    force,
                    &sheets,
                ));
            }
            CloseWait::Waiting => {
                deadline.ensure_remaining().map_err(after_termination)?;
                let pause = deadline
                    .remaining_slice(EXIT_POLL)
                    .map_err(after_termination)?;
                std::thread::sleep(pause.min(EXIT_POLL));
            }
        }
    }
}

/// The sheets the process shows now, read under their own short budget
/// because the wait's budget is spent by the time they matter. A read that
/// fails reports none: the timeout is still true, only less specific.
#[cfg(target_os = "windows")]
pub(crate) fn open_sheets(pid: ProcessId, instance: &str) -> Vec<SurfaceInfo> {
    let identity = agent_desktop_core::ProcessIdentity {
        pid,
        instance: instance.to_string(),
    };
    sheets_under_probe(sheet_probe_deadline(), |probe| {
        crate::tree::surface_inventory::list_surfaces_for_process(identity, probe)
    })
}

/// The budget the sheet probe reads under. It is detached because the wait's
/// deadline has already expired when the probe runs, so inheriting it would
/// spend the probe before its first read and hide the open dialog.
#[cfg(target_os = "windows")]
pub(crate) fn sheet_probe_deadline() -> Result<Deadline, AdapterError> {
    Deadline::detached_after(SHEET_PROBE_MS)
}

#[cfg(target_os = "windows")]
fn sheets_under_probe(
    probe: Result<Deadline, AdapterError>,
    read: impl FnOnce(Deadline) -> Result<Vec<SurfaceInfo>, AdapterError>,
) -> Vec<SurfaceInfo> {
    let Ok(probe) = probe else {
        return Vec::new();
    };
    read(probe)
        .unwrap_or_default()
        .into_iter()
        .filter(is_pending_dialog)
        .collect()
}

/// Whether a surface entry is an open dialog. A modal read that faulted is
/// recorded on the window entry as unclassified `sheet`, not as an absence,
/// so it counts: the application may be waiting on a dialog nobody could read.
pub(crate) fn is_pending_dialog(surface: &SurfaceInfo) -> bool {
    let sheet = agent_desktop_core::SnapshotSurface::Sheet.as_str();
    surface.kind == sheet || surface.unclassified.iter().any(|kind| kind == sheet)
}

#[cfg(test)]
#[path = "close_wait_tests.rs"]
mod tests;
