//! How a window is addressed: the accessibility windows its CoreGraphics
//! number names, and the one its title names. A command mutates one
//! accessibility window per number and refuses a second; a read observes the
//! first one the application lists.

use agent_desktop_core::{AdapterError, Deadline, WindowInfo};

use crate::tree::application_windows::DuplicateWindows;
use crate::tree::{AXElement, element_for_pid, properties::attributes::set_messaging_timeout};

/// What the caller does with a window decides how many accessibility windows
/// carrying its number are acceptable: a command mutates one and reports
/// `AMBIGUOUS_TARGET` for a second, while a read observes whichever the
/// application lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowUse {
    Command,
    Observation,
}

impl WindowUse {
    fn duplicates(self) -> DuplicateWindows {
        match self {
            Self::Command => DuplicateWindows::Reject,
            Self::Observation => DuplicateWindows::KeepAll,
        }
    }
}

pub(crate) enum WindowAddress<'a> {
    Title { pid: i32, title: &'a str },
    Number,
}

pub(crate) fn address(win: &WindowInfo) -> Result<WindowAddress<'_>, AdapterError> {
    if win.is_process_owner() && win.title.is_empty() {
        return Err(AdapterError::app_has_no_window(&win.app));
    }
    if win.id.is_empty() {
        return Ok(WindowAddress::Title {
            pid: crate::system::process::process_identity::to_pid_t(win.pid)?,
            title: &win.title,
        });
    }
    Ok(WindowAddress::Number)
}

/// The accessibility windows that carry the window's verified number, in the
/// order the application lists them.
pub(crate) fn elements_for_number(
    win: &WindowInfo,
    window_use: WindowUse,
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    crate::tree::locator_deadline::remaining(deadline)?;
    let number = crate::system::window::window_resolve::verified_window_number(win, deadline)?;
    let pid = crate::system::process::process_identity::to_pid_t(win.pid)?;
    elements_for_known_number(pid, number, window_use, deadline)
}

/// The accessibility windows that carry a window number the caller has just
/// verified against the live window list.
pub(crate) fn elements_for_known_number(
    pid: i32,
    number: i64,
    window_use: WindowUse,
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    crate::tree::locator_deadline::remaining(deadline)?;
    let app = element_for_pid(pid);
    let listed = windows_for_pid(pid, deadline)?;
    crate::tree::application_windows::NumberedLookup {
        app: &app,
        pid,
        number,
        duplicates: window_use.duplicates(),
        deadline,
    }
    .find(&listed)
}

pub(crate) fn element_by_title(
    pid: i32,
    requested_title: &str,
    deadline: Deadline,
) -> Result<AXElement, AdapterError> {
    let windows = windows_for_pid(pid, deadline)?;
    let mut exact = Vec::new();
    let mut window_count = 0_usize;
    let mut only_window = None;
    for window in windows {
        if crate::tree::resolve::resolve_ax_read::read_string(&window, "AXRole", deadline)?
            .as_deref()
            != Some("AXWindow")
        {
            continue;
        }
        window_count += 1;
        only_window = Some(window.clone());
        let title =
            crate::tree::resolve::resolve_ax_read::read_string(&window, "AXTitle", deadline)?;
        if title.as_deref() == Some(requested_title) && !requested_title.is_empty() {
            exact.push(window);
        }
    }
    if exact.len() == 1 {
        return Ok(exact.remove(0));
    }
    if exact.len() > 1 {
        return Err(AdapterError::ambiguous_target(format!(
            "Multiple windows have the exact title '{requested_title}'"
        ))
        .with_details(serde_json::json!({
            "kind": "window_title_ambiguous",
            "title": requested_title,
            "candidate_count": exact.len(),
        })));
    }
    if requested_title.is_empty() && window_count == 1 {
        return only_window.ok_or_else(|| {
            crate::system::window::window_resolve::window_not_found(requested_title)
        });
    }
    Err(crate::system::window::window_resolve::window_not_found(
        requested_title,
    ))
}

pub(crate) fn windows_for_pid(
    pid: i32,
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    let app = element_for_pid(pid);
    #[cfg(target_os = "macos")]
    {
        crate::tree::application_windows::read(&app, deadline)
    }
    #[cfg(not(target_os = "macos"))]
    {
        prepare_for_read(&app, deadline)?;
        let windows = crate::tree::properties::attributes::copy_ax_array_result(&app, "AXWindows")
            .ok()
            .flatten()
            .unwrap_or_default();
        crate::tree::locator_deadline::remaining(deadline)?;
        Ok(windows)
    }
}

pub(crate) fn prepare_for_read(
    element: &AXElement,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    crate::tree::locator_deadline::remaining(deadline)?;
    set_messaging_timeout(element, deadline)?;
    Ok(())
}

#[cfg(test)]
#[path = "window_address_tests.rs"]
mod tests;
