//! The platform-free decisions of a window-relative click, shared by every
//! adapter: whether the point is inside the live frame, whether the click is a
//! plain single left click, how far up the ancestors the search for an
//! actionable element goes, and the refusals. An adapter supplies only the
//! platform hit-test and the action.

use crate::{AdapterError, ErrorCode, MouseButton, MouseEvent, MouseEventKind, Point, Rect};

const ANCESTOR_DEPTH: usize = 4;

/// The only click an accessibility action can stand for: left button, one
/// click, no modifiers.
pub fn is_plain_click(event: &MouseEvent) -> bool {
    matches!(event.button, MouseButton::Left)
        && event.modifiers.is_empty()
        && matches!(event.kind, MouseEventKind::Click { count: 1 })
}

/// Refuses unsent a window-relative point outside a window of this
/// `(width, height)`, which spans `[0, size)` in each axis.
pub fn local_in_frame(size: (f64, f64), local: &Point) -> Result<Point, AdapterError> {
    let inside = (0.0..size.0).contains(&local.x) && (0.0..size.1).contains(&local.y);
    if !inside {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "--window-xy must be inside the window frame",
        )
        .unsent());
    }
    Ok(local.clone())
}

/// The screen point of a window-relative point, refused unsent when it lies
/// outside the frame.
pub fn to_screen(frame: &Rect, local: &Point) -> Result<Point, AdapterError> {
    let local = local_in_frame((frame.width, frame.height), local)?;
    Ok(Point {
        x: frame.x + local.x,
        y: frame.y + local.y,
    })
}

/// Refuses unsent every click an accessibility press cannot stand for.
pub fn require_plain_click(event: &MouseEvent) -> Result<(), AdapterError> {
    if is_plain_click(event) {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::ActionNotSupported,
        "A window click without synthetic input supports a plain single left click only",
    )
    .unsent())
}

/// The first element, starting at `start` and climbing at most
/// `ANCESTOR_DEPTH` ancestors, that `actionable` accepts.
pub fn find_actionable<T, E>(
    start: T,
    mut actionable: impl FnMut(&T) -> Result<bool, E>,
    mut parent: impl FnMut(&T) -> Result<Option<T>, E>,
) -> Result<Option<T>, E> {
    let mut current = start;
    for _ in 0..ANCESTOR_DEPTH {
        if actionable(&current)? {
            return Ok(Some(current));
        }
        match parent(&current)? {
            Some(next) => current = next,
            None => return Ok(None),
        }
    }
    Ok(actionable(&current)?.then_some(current))
}

/// A failed read of an optional property counts as absent, except a timeout,
/// which ends the search because the answer is unknown.
pub fn soft<T>(read: Result<T, AdapterError>) -> Result<Option<T>, AdapterError> {
    match read {
        Err(error) if error.code == ErrorCode::Timeout => Err(error),
        Err(_) => Ok(None),
        Ok(value) => Ok(Some(value)),
    }
}

pub fn nothing_actionable() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "Nothing at that point of the window can be pressed",
    )
    .unsent()
}

pub fn covered(message: impl Into<String>) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, message)
        .with_suggestion("Read the window again, or choose a point that is not covered")
        .unsent()
}

#[cfg(test)]
#[path = "window_point_tests.rs"]
mod tests;
