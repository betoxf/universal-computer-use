use agent_desktop_core::SnapshotSurface::{Alert, Popover, Sheet};
use agent_desktop_core::{
    AdapterError, AppInfo, Deadline, ErrorCode, ProcessIdentity, SnapshotSurface, WindowInfo,
};

use crate::system::process::process_identity;
use crate::system::window::{cg_window_exact, window_resolve};

use super::{AXElement, properties::element::element_for_pid, surface_kind, surface_read};

pub(crate) fn surface_window_for_app(
    app: &AppInfo,
    surface: SnapshotSurface,
    deadline: Deadline,
) -> Result<Option<WindowInfo>, AdapterError> {
    if !is_window_owned(surface) {
        return Ok(None);
    }
    visible_window_for_app(app, deadline, |window| {
        Ok(surface_kind::element_surface_kind(window, deadline)? == Some(surface))
    })
}

/// The visible window of `app` whose accessibility element `matches`, verified live.
pub(crate) fn visible_window_for_app(
    app: &AppInfo,
    deadline: Deadline,
    mut matches: impl FnMut(&AXElement) -> Result<bool, AdapterError>,
) -> Result<Option<WindowInfo>, AdapterError> {
    let instance = app.process_instance.as_deref().ok_or_else(|| {
        AdapterError::new(
            ErrorCode::ActionNotSupported,
            "Application has no process-instance identity",
        )
    })?;
    let identity =
        process_identity::require_core(&ProcessIdentity::new(app.pid, instance.to_string()))?;
    super::app_menu::observe(identity, deadline, || {
        let token = identity.token();
        for window in ax_windows_for_pid(identity.pid(), deadline)? {
            if !matches(&window)? {
                continue;
            }
            let Some(number) = window_resolve::ax_window_id_with_deadline(&window, deadline)?
                .filter(|number| *number > 0)
            else {
                continue;
            };
            if let Some(record) = cg_window_exact::exact_window_record_until(number, deadline)?
                && record.visible
                && record.pid == identity.pid()
                && record.process_instance.as_deref() == Some(token.as_str())
            {
                let mut info = record.into_window_info(false, Some(false), true)?;
                info.app = app.name.clone();
                return Ok(Some(info));
            }
        }
        Ok(None)
    })
}

pub(crate) fn recorded_surface_window(
    process: ProcessIdentity,
    window_id: &str,
    surface: SnapshotSurface,
    deadline: Deadline,
) -> Result<Option<WindowInfo>, AdapterError> {
    let Some(number) =
        window_resolve::parse_window_number(window_id).filter(|_| is_window_owned(surface))
    else {
        return Ok(None);
    };
    let identity = process_identity::require_core(&process)?;
    super::app_menu::observe(identity, deadline, || {
        let Some(record) = cg_window_exact::exact_window_record_until(number, deadline)? else {
            return Ok(None);
        };
        if record.visible
            && record.pid == identity.pid()
            && record.process_instance.as_deref() == Some(process.instance.as_str())
            && find_surface_with_number(identity.pid(), number, Some(surface), deadline)?.is_some()
        {
            return record.into_window_info(false, Some(false), true).map(Some);
        }
        Ok(None)
    })
}

/// The kind of surface that carries `window_number`, checking every top-level
/// window, then direct children, then deeper popovers so an expensive or cut
/// popover search on an earlier window never blocks a later match.
pub(crate) fn find_surface_with_number(
    pid: i32,
    window_number: i64,
    expected: Option<SnapshotSurface>,
    deadline: Deadline,
) -> Result<Option<SnapshotSurface>, AdapterError> {
    let windows = ax_windows_for_pid(pid, deadline)?;
    let search_popovers = expected.is_none_or(|kind| kind == Popover);
    find_surface_across_windows(
        &windows,
        |element| {
            if window_resolve::ax_window_id_with_deadline(element, deadline)? != Some(window_number)
            {
                return Ok(None);
            }
            Ok(surface_kind::element_surface_kind(element, deadline)?
                .filter(|kind| expected.is_none_or(|expected| expected == *kind)))
        },
        |window| surface_read::elements(window, "AXChildren", deadline),
        |window| {
            if !search_popovers {
                return Ok(None);
            }
            super::surfaces::popover_in_window(window, deadline)
        },
    )
}

fn find_surface_across_windows<T>(
    windows: &[T],
    mut numbered: impl FnMut(&T) -> Result<Option<SnapshotSurface>, AdapterError>,
    mut children: impl FnMut(&T) -> Result<Vec<T>, AdapterError>,
    mut popover: impl FnMut(&T) -> Result<Option<T>, AdapterError>,
) -> Result<Option<SnapshotSurface>, AdapterError> {
    for window in windows {
        if let Some(found) = numbered(window)? {
            return Ok(Some(found));
        }
    }
    let mut first_children_error = None;
    for window in windows {
        let listed = match children(window) {
            Ok(listed) => listed,
            Err(error) => {
                first_children_error.get_or_insert(error);
                continue;
            }
        };
        for child in &listed {
            if let Some(found) = numbered(child)? {
                return Ok(Some(found));
            }
        }
    }
    let mut first_popover_incomplete = None;
    for window in windows {
        match popover(window) {
            Ok(Some(found)) => {
                if let Some(kind) = numbered(&found)? {
                    return Ok(Some(kind));
                }
            }
            Ok(None) => {}
            Err(error)
                if error
                    .details
                    .as_ref()
                    .is_some_and(|details| details["complete"] == false) =>
            {
                first_popover_incomplete.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(error) = first_children_error.or(first_popover_incomplete) {
        return Err(error);
    }
    Ok(None)
}

pub(crate) fn ax_windows_for_pid(
    pid: i32,
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    let app = element_for_pid(pid);
    let mut windows = surface_read::elements(&app, "AXWindows", deadline)?;
    if let Some(focused) = surface_read::element(&app, "AXFocusedWindow", deadline)? {
        windows.retain(|window| window.0.is_null() || !super::same_element(window, &focused));
        windows.insert(0, focused);
    }
    Ok(windows)
}

fn is_window_owned(surface: SnapshotSurface) -> bool {
    matches!(surface, Sheet | Popover | Alert)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incomplete_popover() -> AdapterError {
        AdapterError::new(ErrorCode::ElementNotFound, "popover search cut")
            .with_details(serde_json::json!({ "complete": false }))
    }

    #[test]
    fn later_window_and_popover_match_before_or_past_popover_search_limit() {
        let mut popover_calls = 0;
        let top = find_surface_across_windows(
            &[1, 2],
            |&id| Ok((id == 2).then_some(Alert)),
            |_| Ok(Vec::new()),
            |_| {
                popover_calls += 1;
                Err(incomplete_popover())
            },
        )
        .unwrap();
        assert_eq!(top, Some(Alert));
        assert_eq!(popover_calls, 0);

        let later_popover = find_surface_across_windows(
            &[1, 2],
            |&id| Ok((id == 99).then_some(Popover)),
            |_| Ok(Vec::new()),
            |&id| match id {
                1 => Err(incomplete_popover()),
                _ => Ok(Some(99)),
            },
        )
        .unwrap();
        assert_eq!(later_popover, Some(Popover));

        let unmatched = find_surface_across_windows(
            &[1, 2],
            |_| Ok(None),
            |_| Ok(Vec::new()),
            |&id| match id {
                1 => Err(incomplete_popover()),
                _ => Ok(None),
            },
        )
        .unwrap_err();
        assert_eq!(unmatched.code, ErrorCode::ElementNotFound);
    }
}
