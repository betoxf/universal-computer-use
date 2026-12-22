//! One on-screen window as the covering check sees it.

use agent_desktop_core::{AdapterError, Point, Rect};

use super::cg_window::{
    WindowDictionary, bool_field, int_or_float_field, rect_field, required_int_field,
};

/// A window's identity, frame and whether it can take a click at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StackWindow {
    pub(crate) pid: i32,
    pub(crate) window_number: i64,
    pub(crate) bounds: Rect,
    pub(crate) visible: bool,
    pub(crate) alpha: f64,
}

impl StackWindow {
    /// One record from the window list; `None` when the window has no bounds.
    /// A window that omits `kCGWindowAlpha` is fully opaque.
    pub(crate) fn from_dictionary(
        dictionary: &WindowDictionary,
    ) -> Result<Option<Self>, AdapterError> {
        let pid = required_int_field(dictionary, "kCGWindowOwnerPID")?;
        let Some(bounds) = rect_field(dictionary, "kCGWindowBounds") else {
            return Ok(None);
        };
        Ok(Some(Self {
            pid: i32::try_from(pid).unwrap_or(0),
            window_number: required_int_field(dictionary, "kCGWindowNumber")?,
            bounds,
            visible: bool_field(dictionary, "kCGWindowIsOnscreen")?,
            alpha: int_or_float_field(dictionary, "kCGWindowAlpha").unwrap_or(1.0),
        }))
    }

    /// Whether this window could take a click at `point`: on screen, not
    /// transparent, and holding the point.
    pub(crate) fn covers(&self, point: &Point) -> bool {
        self.visible && self.alpha > 0.0 && self.bounds.contains(point)
    }
}
