use super::AXElement;
use agent_desktop_core::{Deadline, Rect};

/// Whether each scroll bar exists: `None` when it was not read or could not be.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ScrollBars {
    pub(crate) horizontal: Option<bool>,
    pub(crate) vertical: Option<bool>,
}

const UNBOUNDED: f64 = 1.0e9;

/// The rectangle a clipping element clips by. SwiftUI reports a scroll area
/// frame sized and offset by its content, so along an axis that has no scroll
/// bar the frame says nothing about what is visible. Nothing scrolls out of
/// view there, so that axis does not clip and the enclosing clips bound it. A
/// scroll bar that was not read, or could not be, keeps the reported frame.
pub(crate) fn clip_bounds(
    role: &str,
    bounds: Option<Rect>,
    horizontal_bar: Option<bool>,
    vertical_bar: Option<bool>,
) -> Option<Rect> {
    let mut clip = bounds?;
    if role != "AXScrollArea" {
        return Some(clip);
    }
    if horizontal_bar == Some(false) {
        (clip.x, clip.width) = (-UNBOUNDED, 2.0 * UNBOUNDED);
    }
    if vertical_bar == Some(false) {
        (clip.y, clip.height) = (-UNBOUNDED, 2.0 * UNBOUNDED);
    }
    Some(clip)
}

/// `clip_bounds` for an element read live: both scroll bars cost one read each,
/// and only a scroll area pays for them.
pub(crate) fn live_clip_bounds(
    element: &AXElement,
    role: &str,
    bounds: Option<Rect>,
    deadline: Deadline,
) -> Option<Rect> {
    let bar = |attribute| {
        super::surface_read::element(element, attribute, deadline)
            .ok()
            .map(|bar| bar.is_some())
    };
    if role != "AXScrollArea" {
        return bounds;
    }
    clip_bounds(
        role,
        bounds,
        bar("AXHorizontalScrollBar"),
        bar("AXVerticalScrollBar"),
    )
}

#[cfg(test)]
#[path = "scroll_clip_tests.rs"]
mod tests;
