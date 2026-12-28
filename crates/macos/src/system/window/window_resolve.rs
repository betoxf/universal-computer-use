use agent_desktop_core::{AdapterError, Deadline, ErrorCode, WindowInfo};

use crate::system::window::cg_window::WindowRecord;
use crate::system::window::window_address::{
    WindowAddress, WindowUse, address, element_by_title, elements_for_number, prepare_for_read,
    windows_for_pid,
};
use crate::tree::{AXElement, element_for_pid};

pub(crate) struct WindowIdentityEvidence<'a> {
    pub pid: i32,
    pub app: Option<&'a str>,
    pub process_instance: Option<&'a str>,
    pub title: Option<&'a str>,
    pub bounds_hash: Option<u64>,
}

/// The one accessibility window a window command mutates. An application can
/// expose two accessibility windows for one window number, and a command cannot
/// choose between them, so it reports `AMBIGUOUS_TARGET` rather than acting on
/// either.
pub(crate) fn window_element_for_command(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<AXElement, AdapterError> {
    match address(win)? {
        WindowAddress::Title { pid, title } => element_by_title(pid, title, deadline),
        WindowAddress::Number => elements_for_number(win, WindowUse::Command, deadline)?
            .pop()
            .ok_or_else(|| window_not_accessible(&win.id)),
    }
}

/// Every accessibility window a read observes the window through, in the order
/// the application lists them. Two of them can carry one window number, which a
/// read reports on instead of refusing.
pub(crate) fn observation_window_elements(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    match address(win)? {
        WindowAddress::Title { pid, title } => Ok(vec![element_by_title(pid, title, deadline)?]),
        WindowAddress::Number => elements_for_number(win, WindowUse::Observation, deadline),
    }
}

/// The window a read observes, which is the first accessibility window the
/// application lists for it.
pub(crate) fn observation_window_element(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<AXElement, AdapterError> {
    match observation_window_elements(win, deadline)?
        .into_iter()
        .next()
    {
        Some(element) => Ok(element),
        None => Err(window_not_accessible(&win.id)),
    }
}

pub(crate) fn resolve_capture_window(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<WindowInfo, AdapterError> {
    let (_, record) = locate_verified_record_until(win, deadline)?;
    window_info_from_record(win, &record)
}

pub(crate) fn resolve_window_strict(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<WindowInfo, AdapterError> {
    let (window_number, record) = locate_verified_record_until(win, deadline)?;
    let ax_state =
        crate::system::window::window_ax_state::read_until(record.pid, &[window_number], deadline)?;
    verify_window_record(win, &record)?;
    let mut resolved = window_info_from_record(win, &record)?;
    resolved.state.minimized = ax_state.minimized_by_id.get(&window_number).copied();
    resolved.state.is_focused = matches!(
        ax_state.focused,
        Some((_, Some(focused_number))) if focused_number == window_number
    );
    Ok(resolved)
}

fn locate_verified_record_until(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<(i64, WindowRecord), AdapterError> {
    let record = exact_record(&win.id, deadline)?;
    verify_window_record(win, &record)?;
    Ok((record.window_number, record))
}

pub(crate) fn exact_record(id: &str, deadline: Deadline) -> Result<WindowRecord, AdapterError> {
    let window_number = parse_window_number(id).ok_or_else(|| invalid_window_id(id))?;
    crate::system::window::cg_window_exact::exact_window_record_until(window_number, deadline)?
        .ok_or_else(|| window_not_found(id))
}

pub(crate) fn verify_window_identity_until(
    id: &str,
    evidence: WindowIdentityEvidence<'_>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let record = exact_record(id, deadline)?;
    if !window_record_matches_source(&record, &evidence) {
        return Err(window_identity_mismatch(id));
    }
    let Some(process_instance) = evidence.process_instance else {
        return Err(window_identity_mismatch(id));
    };
    if !crate::system::process::process_identity::matches_instance(evidence.pid, process_instance)?
    {
        return Err(window_identity_mismatch(id));
    }
    Ok(())
}

fn window_record_matches_source(
    record: &WindowRecord,
    evidence: &WindowIdentityEvidence<'_>,
) -> bool {
    if record.pid != evidence.pid
        || evidence
            .app
            .is_some_and(|app| !app.is_empty() && record.app_name != app)
        || evidence.process_instance.is_none()
        || record.process_instance.as_deref() != evidence.process_instance
    {
        return false;
    }
    let bounds_changed = evidence.bounds_hash.is_some_and(|expected| {
        record
            .bounds
            .bounds_hash()
            .is_none_or(|actual| actual != expected)
    });
    if bounds_changed {
        tracing::debug!(
            expected_bounds_hash = ?evidence.bounds_hash,
            actual_bounds_hash = ?record.bounds.bounds_hash(),
            "window moved or resized while immutable source identity remained valid"
        );
    }
    let title_changed = evidence.title.is_some_and(|title| {
        !title.is_empty() && record.title.as_deref().unwrap_or(record.app_name.as_str()) != title
    });
    if title_changed {
        tracing::debug!("window title changed while immutable source identity remained valid");
    }
    true
}

/// The window number a window command or a read may act on: the number in the
/// id, matched to a live CoreGraphics record that still belongs to the same
/// process instance.
pub(crate) fn verified_window_number(
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<i64, AdapterError> {
    Ok(locate_verified_record_until(win, deadline)?.0)
}

pub(crate) fn parse_window_number(id: &str) -> Option<i64> {
    id.strip_prefix('w')?
        .strip_prefix('-')?
        .parse()
        .ok()
        .filter(|number| *number > 0)
}

fn verify_window_record(win: &WindowInfo, record: &WindowRecord) -> Result<(), AdapterError> {
    let pid = crate::system::process::process_identity::to_pid_t(win.pid)?;
    let evidence = WindowIdentityEvidence {
        pid,
        app: Some(&win.app),
        process_instance: win.process_instance.as_deref(),
        title: Some(&win.title),
        bounds_hash: None,
    };
    if !window_record_matches_source(record, &evidence) {
        return Err(window_identity_mismatch(&win.id));
    }
    let Some(instance) = evidence.process_instance else {
        return Err(window_identity_mismatch(&win.id));
    };
    if !crate::system::process::process_identity::matches_instance(pid, instance)? {
        return Err(window_identity_mismatch(&win.id));
    }
    Ok(())
}

fn window_info_from_record(
    win: &WindowInfo,
    record: &WindowRecord,
) -> Result<WindowInfo, AdapterError> {
    Ok(WindowInfo {
        id: win.id.clone(),
        title: record
            .title
            .clone()
            .unwrap_or_else(|| record.app_name.clone()),
        app: record.app_name.clone(),
        pid: crate::system::process::process_identity::from_pid_t(record.pid)?,
        process_instance: record.process_instance.clone(),
        bounds: Some(record.bounds),
        state: agent_desktop_core::WindowState {
            is_focused: win.state.is_focused,
            accessible: win.state.accessible,
            minimized: win.state.minimized,
            visible: Some(record.visible),
        },
    })
}

/// The duplicate policy a restore uses. Two accessibility windows can carry one
/// window number, and raising either one reorders the same window, so the front
/// guard raises the first the application lists instead of refusing the restore.
const RESTORE_DUPLICATES: crate::tree::application_windows::DuplicateWindows =
    crate::tree::application_windows::DuplicateWindows::KeepAll;

/// The accessibility window the front guard raises to give the user their window
/// back: the first one the application lists for the number.
pub(crate) fn ax_window_element_for_number(
    pid: i32,
    window_number: i64,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    let app = element_for_pid(pid);
    let listed = windows_for_pid(pid, deadline)?;
    let matched = crate::tree::application_windows::NumberedLookup {
        app: &app,
        pid,
        number: window_number,
        duplicates: RESTORE_DUPLICATES,
        deadline,
    }
    .find(&listed)?;
    Ok(first_listed(matched))
}

fn first_listed<T>(matched: Vec<T>) -> Option<T> {
    matched.into_iter().next()
}

#[cfg(target_os = "macos")]
pub(crate) fn ax_window_id_with_deadline(
    window: &AXElement,
    deadline: Deadline,
) -> Result<Option<i64>, AdapterError> {
    prepare_for_read(window, deadline)?;
    let window_id = crate::system::window::window_bridge::window_id(window, deadline)?;
    crate::tree::locator_deadline::remaining(deadline)?;
    Ok(window_id)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn ax_window_id_with_deadline(
    _window: &AXElement,
    _deadline: Deadline,
) -> Result<Option<i64>, AdapterError> {
    Ok(None)
}

fn invalid_window_id(id: &str) -> AdapterError {
    AdapterError::new(ErrorCode::InvalidArgs, format!("Invalid window id: '{id}'"))
        .with_suggestion("Window ids come from 'list-windows' (format w-<number>).")
}

/// The window exists in the CoreGraphics inventory but the owning application
/// does not publish it through accessibility. Reporting it as missing
/// contradicts `list-windows`, which correctly still lists it: screenshots and
/// coordinate input address CoreGraphics windows, only the semantic path needs
/// an accessibility element.
pub(crate) fn window_not_accessible(id: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("Window '{id}' exists but is not exposed through accessibility"),
    )
    .with_details(serde_json::json!({
        "kind": "window_without_accessibility_element",
        "window_id": id,
    }))
    .with_suggestion(
        "This window supports screenshots and coordinate input only. Bring it on screen, \
         or target another window from 'list-windows'.",
    )
}

pub(crate) fn window_not_found(id: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::WindowNotFound,
        format!("Window '{id}' not found"),
    )
    .with_suggestion("Run 'list-windows' to see available windows and their IDs.")
}

fn window_identity_mismatch(id: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::WindowNotFound,
        format!("Window '{id}' identity mismatch"),
    )
    .with_suggestion("Run 'list-windows' to refresh window IDs, then retry.")
}

#[cfg(test)]
#[path = "window_resolve_tests.rs"]
mod tests;
