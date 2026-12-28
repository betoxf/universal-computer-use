use agent_desktop_core::{AdapterError, AppInfo, AppPresentation, Deadline, ProcessId};

use super::process_identity;
use super::process_table::{ProcessRow, process_snapshot};
use super::window::window_enum::{EnumeratedWindow, enumerate_top_level};
use super::window::window_ops::passes_filter;

const PROTECTED_PROCESSES: &[&str] = &[
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "smss.exe",
    "lsaiso.exe",
    "dwm.exe",
    "explorer.exe",
];

/// Exact case-insensitive `.exe` image-name match against the session- and
/// shell-critical set. Near-misses (`iexplore.exe`, `explorer++.exe`, a name
/// merely containing `lsass`) are deliberately not protected.
pub(crate) fn is_protected_process(identifier: &str) -> bool {
    let image = identifier.rsplit(['\\', '/']).next().unwrap_or(identifier);
    PROTECTED_PROCESSES
        .iter()
        .any(|protected| image.eq_ignore_ascii_case(protected))
}

/// The owning processes of the agent-facing window set - the "apps with a
/// window" population `list_apps` reports.
///
/// Checks `deadline` between windows, matching `process_state.rs:140-153`:
/// the enumeration itself is cheap, but the budget still bounds however long
/// the whole walk is allowed to take before the app assembly loop starts its
/// own per-window process-handle work.
#[cfg(target_os = "windows")]
fn owning_processes(deadline: Deadline) -> Result<Vec<EnumeratedWindow>, AdapterError> {
    #[cfg(test)]
    enumeration_calls::record();

    let mut owners = Vec::new();
    let failure = std::cell::RefCell::new(None);
    let mut seen = 0usize;
    enumerate_top_level(|window| {
        if seen > 0 {
            if let Err(error) = deadline.ensure_remaining() {
                *failure.borrow_mut() = Some(error);
                return false;
            }
        }
        seen += 1;
        if passes_filter(&window) {
            owners.push(window);
        }
        true
    })?;
    if let Some(error) = failure.into_inner() {
        return Err(error);
    }
    Ok(owners)
}

#[cfg(not(target_os = "windows"))]
fn owning_processes(_deadline: Deadline) -> Result<Vec<EnumeratedWindow>, AdapterError> {
    Ok(Vec::new())
}

/// The live `list_apps` inventory.
///
/// Every listed app owns at least one agent-facing window (the A16-1 filter)
/// and corroborates its identity against the process table. The table is read
/// completely or the inventory fails, so a pid present in the window inventory
/// but absent from the table is a process that exited after its window was
/// enumerated, and it is left out of the listing like its window. The process
/// generation the inventory captured is re-read at assembly time and compared,
/// so a mid-listing generation change also fails the inventory. `bundle_id`
/// has no Windows analogue and is recorded, not faked.
///
/// Every listed app is `foreground`: the filter keeps only visible, uncloaked,
/// non-tool top-level windows, which is the set the taskbar shows.
///
/// Bounds every native call under `deadline`, refusing before any
/// enumeration when the budget is already spent and checking it again
/// between the per-window process-handle reads the assembly loop performs.
pub(crate) fn list_apps_live(deadline: Deadline) -> Result<Vec<AppInfo>, AdapterError> {
    deadline.ensure_remaining()?;
    let owners = owning_processes(deadline)?;
    let snapshot = process_snapshot()?;
    let snapshot_by_pid: std::collections::HashMap<u32, &ProcessRow> = snapshot
        .iter()
        .map(|row| (u32::from(row.pid), row))
        .collect();

    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for (index, window) in owners.into_iter().enumerate() {
        if index > 0 {
            deadline.ensure_remaining()?;
        }
        let Some((pid, token)) = process_token_of(window.handle) else {
            continue;
        };
        if !seen.insert(pid) {
            continue;
        }
        let Some(row) = snapshot_by_pid.get(&u32::from(pid)) else {
            continue;
        };
        if let Some(window_token) = token.as_deref() {
            let fresh = process_identity::token_for_pid(pid).ok().flatten();
            if fresh.as_deref() != Some(window_token) {
                return Err(AdapterError::internal(
                    "window and process identities disagree for an app",
                ));
            }
        }
        apps.push(AppInfo {
            aliases: Vec::new(),
            name: row.name.clone(),
            pid,
            bundle_id: None,
            process_instance: token,
            presentation: Some(AppPresentation::Foreground),
        });
    }
    apps.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(apps)
}

/// The application pid and token for a window, by the rule list-windows uses.
fn process_token_of(
    handle: super::window::window_enum::WindowHandle,
) -> Option<(ProcessId, Option<String>)> {
    let pid = super::window::frame_identity::application_pid(handle)?;
    let token = process_identity::token_for_pid(pid).ok().flatten();
    Some((pid, token))
}

#[cfg(test)]
pub(super) mod enumeration_calls {
    use std::cell::Cell;

    thread_local! {
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn record() {
        crate::system::test_support::call_counter::record(&COUNT);
    }

    pub(super) fn take() -> usize {
        crate::system::test_support::call_counter::take(&COUNT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_already_expired_deadline_returns_timeout_without_enumerating() {
        enumeration_calls::take();
        let expired = Deadline::after(0).expect("a zero-timeout deadline is constructible");

        let error = list_apps_live(expired).expect_err("an expired deadline must refuse listing");

        assert_eq!(error.code, agent_desktop_core::ErrorCode::Timeout);
        assert_eq!(
            enumeration_calls::take(),
            0,
            "an already-expired deadline must perform no native enumeration"
        );
    }

    #[test]
    fn protected_list_members_match_exactly_case_insensitively() {
        for name in PROTECTED_PROCESSES {
            assert!(is_protected_process(name), "{name} must be protected");
            assert!(
                is_protected_process(&name.to_ascii_uppercase()),
                "{name} must match case-insensitively"
            );
        }
        assert!(is_protected_process("explorer.exe"));
        assert!(is_protected_process(r"C:\Windows\explorer.exe"));
    }

    #[test]
    fn near_miss_image_names_are_not_protected() {
        assert!(!is_protected_process("iexplore.exe"));
        assert!(!is_protected_process("explorer++.exe"));
        assert!(!is_protected_process("notepad.exe"));
        assert!(!is_protected_process("my-lsass-helper.exe"));
        assert!(!is_protected_process("lsass"));
        assert!(!is_protected_process("lsass.exe.bak"));
    }
}
