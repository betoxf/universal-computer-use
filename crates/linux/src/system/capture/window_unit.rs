use agent_desktop_core::Rect;

use crate::tree::Extents;

const FRAME_TOLERANCE: f64 = 0.01;
const CLIENT_TOLERANCE: f64 = 0.02;

/// Which drawable of a window a capture takes: the window manager's frame, the
/// client alone, or neither because no size agrees with the reported bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Frame,
    Client,
    Unproven,
}

fn mismatch(size: Extents, bounds: Rect) -> Option<f64> {
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return None;
    }
    let width = (f64::from(size.width) / bounds.width - 1.0).abs();
    let height = (f64::from(size.height) / bounds.height - 1.0).abs();
    Some(width.max(height))
}

/// The drawable whose size is nearest the bounds among those within their
/// tolerance, the client on a tie, else `Unproven`. A thin frame within the
/// frame tolerance never wins over a client that is the bounds rectangle.
pub(crate) fn choose(client: Extents, frame: Option<Extents>, bounds: Option<Rect>) -> Unit {
    let Some(bounds) = bounds else {
        return Unit::Unproven;
    };
    let client = mismatch(client, bounds).filter(|off| *off <= CLIENT_TOLERANCE);
    let frame = frame
        .and_then(|size| mismatch(size, bounds))
        .filter(|off| *off <= FRAME_TOLERANCE);
    match (client, frame) {
        (Some(client), Some(frame)) if frame < client => Unit::Frame,
        (Some(_), _) => Unit::Client,
        (None, Some(_)) => Unit::Frame,
        (None, None) => Unit::Unproven,
    }
}

#[cfg(test)]
#[path = "window_unit_tests.rs"]
mod tests;
