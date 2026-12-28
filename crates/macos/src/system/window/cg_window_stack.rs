//! The on-screen window stack in true front-to-back order.

use agent_desktop_core::{AdapterError, Deadline};

use super::cg_window::{dictionaries_with, ensure_before_deadline};
use super::stack_window::StackWindow;

/// One read of every on-screen window in true front-to-back order, at every
/// layer (the Dock, menus and banners cover a point too), without reading
/// process identity or names. A caller that only compares owner pids must not
/// fail on a window owned by a process it cannot inspect.
pub(crate) fn capture_stack_once(deadline: Deadline) -> Result<Vec<StackWindow>, AdapterError> {
    ensure_before_deadline(deadline)?;
    let dictionaries = dictionaries_with(
        core_graphics::window::kCGWindowListOptionOnScreenOnly
            | core_graphics::window::kCGWindowListExcludeDesktopElements,
    )?;
    let records = dictionaries
        .iter()
        .map(StackWindow::from_dictionary)
        .collect::<Result<Vec<_>, _>>()?;
    ensure_before_deadline(deadline)?;
    Ok(records.into_iter().flatten().collect())
}

#[cfg(test)]
#[path = "cg_window_stack_tests.rs"]
mod tests;
