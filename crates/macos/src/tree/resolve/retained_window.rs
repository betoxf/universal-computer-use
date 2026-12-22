#[cfg(target_os = "macos")]
use agent_desktop_core::{AdapterError, Deadline, RefEntry, SnapshotSurface};

#[cfg(target_os = "macos")]
use crate::tree::AXElement;

#[cfg(target_os = "macos")]
const OWNER_HOPS: usize = 8;

/// Whether a window-surface ref's element still belongs to one of the
/// application's open windows. A closed window keeps answering for its orphaned
/// children, so role and identifier reads alone cannot tell the element is gone.
/// Surfaces that no window owns have nothing to check.
#[cfg(target_os = "macos")]
pub(super) fn owning_window_is_live(
    entry: &RefEntry,
    element: &AXElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    if entry.source.source_surface != SnapshotSurface::Window
        || entry.source.source_window_id.is_none()
    {
        return Ok(true);
    }
    let pid = crate::system::process::process_identity::to_pid_t(entry.process.pid)?;
    let application = crate::tree::properties::element::element_for_pid(pid);
    let container = read_or_dead(element, "AXWindow", deadline)?;
    let windows = crate::tree::application_windows::read(&application, deadline)?;
    let parent = |node: &AXElement| read_or_dead(node, "AXParent", deadline);
    let is_open = |windows: &[AXElement], candidate: &AXElement| {
        windows
            .iter()
            .any(|window| crate::tree::properties::capabilities::same_element(window, candidate))
    };
    let number = super::resolve_roots::source_window_number(entry);
    open_after_stages(
        windows,
        |windows| reaches_open_window(element, container.clone(), |c| is_open(windows, c), parent),
        [
            &mut |listed: &[AXElement]| {
                crate::tree::application_windows::read_current(&application, listed, deadline)
            },
            &mut |_: &[AXElement]| {
                Ok(number
                    .map(|number| crate::tree::off_space_windows::recover(pid, &[number], deadline))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(_, window)| window)
                    .collect())
            },
        ],
    )
}

type WindowStage<'a, T> = &'a mut dyn FnMut(&[T]) -> Result<Vec<T>, AdapterError>;

/// Checks the listed windows, then adds the windows of each later stage and
/// checks again, so a window found only by a later stage still counts as open.
fn open_after_stages<T>(
    mut windows: Vec<T>,
    mut check: impl FnMut(&[T]) -> Result<bool, AdapterError>,
    stages: [WindowStage<'_, T>; 2],
) -> Result<bool, AdapterError> {
    if check(&windows)? {
        return Ok(true);
    }
    for stage in stages {
        let more = stage(&windows)?;
        if more.is_empty() {
            continue;
        }
        windows.extend(more);
        if check(&windows)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Walks from the element's window container (or the element itself when it
/// reports none, as a window does) up through its parents until it meets an
/// open window. A chain that ends first belongs to a window that is gone.
fn reaches_open_window<T: Clone>(
    element: &T,
    container: Option<T>,
    is_open: impl Fn(&T) -> bool,
    mut parent: impl FnMut(&T) -> Result<Option<T>, AdapterError>,
) -> Result<bool, AdapterError> {
    let mut current = container.unwrap_or_else(|| element.clone());
    for _ in 0..OWNER_HOPS {
        if is_open(&current) {
            return Ok(true);
        }
        match parent(&current)? {
            Some(next) => current = next,
            None => return Ok(false),
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn read_or_dead(
    element: &AXElement,
    attribute: &str,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    match crate::tree::surface_read::element(element, attribute, deadline) {
        Err(error)
            if error
                .details
                .as_ref()
                .and_then(|details| details["ax_error"].as_i64())
                == Some(i64::from(accessibility_sys::kAXErrorInvalidUIElement)) =>
        {
            Ok(None)
        }
        other => other,
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "retained_window_tests.rs"]
mod tests;
