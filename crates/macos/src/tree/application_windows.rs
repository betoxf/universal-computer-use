//! The one reader of an application's windows. `AXWindows` names only the
//! windows of the current Space, so a caller that does not find the window it
//! needs there asks for the main and focused windows next, which stay readable
//! when the list is short, and last for a window on another Space that the
//! window server reports (`off_space_windows`). Each step runs only when the
//! one before it left the caller without its window.

use agent_desktop_core::{AdapterError, Deadline};

use super::{AXElement, same_element};

pub(crate) fn read(app: &AXElement, deadline: Deadline) -> Result<Vec<AXElement>, AdapterError> {
    super::surface_read::elements(app, "AXWindows", deadline)
}

/// The main and focused windows that `listed` leaves out.
pub(crate) fn read_current(
    app: &AXElement,
    listed: &[AXElement],
    deadline: Deadline,
) -> Result<Vec<AXElement>, AdapterError> {
    current_outside(
        listed,
        |attribute| super::surface_read::element(app, attribute, deadline),
        |element| is_window(element, deadline),
        same_element,
    )
}

pub(crate) fn is_window(element: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    Ok(super::surface_read::string(element, "AXRole", deadline)?.as_deref() == Some("AXWindow"))
}

fn current_outside<T>(
    listed: &[T],
    mut read_current: impl FnMut(&str) -> Result<Option<T>, AdapterError>,
    mut is_window: impl FnMut(&T) -> Result<bool, AdapterError>,
    same: impl Fn(&T, &T) -> bool,
) -> Result<Vec<T>, AdapterError> {
    let mut outside: Vec<T> = Vec::new();
    for attribute in ["AXMainWindow", "AXFocusedWindow"] {
        let Some(candidate) = read_current(attribute)? else {
            continue;
        };
        let known = listed
            .iter()
            .chain(outside.iter())
            .any(|window| same(window, &candidate));
        if !known && is_window(&candidate)? {
            outside.push(candidate);
        }
    }
    Ok(outside)
}

/// Where to find the accessibility window that carries one window number.
pub(crate) struct NumberedLookup<'a> {
    pub(crate) app: &'a AXElement,
    pub(crate) pid: i32,
    pub(crate) number: i64,
    pub(crate) duplicates: DuplicateWindows,
    pub(crate) deadline: Deadline,
}

impl NumberedLookup<'_> {
    /// The windows with the number, given the app's listed windows. An empty
    /// answer means no window the app exposes carries it.
    pub(crate) fn find(&self, listed: &[AXElement]) -> Result<Vec<AXElement>, AdapterError> {
        let matched = self.select(listed)?;
        if !matched.is_empty() {
            return Ok(matched);
        }
        let current = read_current(self.app, listed, self.deadline)?;
        let matched = self.select(&current)?;
        if !matched.is_empty() {
            return Ok(matched);
        }
        Ok(
            super::off_space_windows::recover(self.pid, &[self.number], self.deadline)
                .into_iter()
                .map(|(_, window)| window)
                .collect(),
        )
    }

    fn select(&self, windows: &[AXElement]) -> Result<Vec<AXElement>, AdapterError> {
        numbered(
            windows,
            self.number,
            self.duplicates,
            |window| {
                crate::system::window::window_resolve::ax_window_id_with_deadline(
                    window,
                    self.deadline,
                )
            },
            |window| is_window(window, self.deadline),
        )
    }
}

/// What two accessibility windows for one window number mean: a window command
/// needs exactly one, while a saved ref keeps every match and lets its path and
/// identity name the element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DuplicateWindows {
    Reject,
    KeepAll,
}

pub(crate) fn numbered<T: Clone>(
    windows: &[T],
    number: i64,
    duplicates: DuplicateWindows,
    mut read_number: impl FnMut(&T) -> Result<Option<i64>, AdapterError>,
    mut is_window: impl FnMut(&T) -> Result<bool, AdapterError>,
) -> Result<Vec<T>, AdapterError> {
    let mut matched = Vec::new();
    for window in windows {
        if read_number(window)? == Some(number) && is_window(window)? {
            matched.push(window.clone());
        }
    }
    if duplicates == DuplicateWindows::Reject && matched.len() > 1 {
        return Err(duplicate_error(matched.len(), number));
    }
    Ok(matched)
}

fn duplicate_error(match_count: usize, number: i64) -> AdapterError {
    AdapterError::ambiguous_target(format!(
        "Multiple AX windows matched verified CoreGraphics window w-{number}"
    ))
    .with_details(serde_json::json!({
        "kind": "source_window_number_ambiguous",
        "source_window_id": format!("w-{number}"),
        "candidate_count": match_count,
    }))
}

#[cfg(test)]
#[path = "application_windows_tests.rs"]
mod tests;
