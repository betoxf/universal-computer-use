use agent_desktop_core::{Rect, WindowOp};

use super::window_postcondition::TOLERANCE;

const SETTLED_READS: u32 = 15;
const SETTLE_EPSILON: f64 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum GeometryVerdict {
    Pending,
    Reached,
    Clamped(Rect),
}

/// Which half of a window frame a write sets: where it sits or how big it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeometryAxis {
    Position,
    Size,
}

impl GeometryAxis {
    pub(crate) fn of(op: &WindowOp) -> Self {
        match op {
            WindowOp::Move { .. } => Self::Position,
            _ => Self::Size,
        }
    }

    fn pair(self, frame: Rect) -> (f64, f64) {
        match self {
            Self::Position => (frame.x, frame.y),
            Self::Size => (frame.width, frame.height),
        }
    }

    fn close(self, a: Rect, b: Rect) -> bool {
        let (a, b) = (self.pair(a), self.pair(b));
        (a.0 - b.0).abs() <= TOLERANCE && (a.1 - b.1).abs() <= TOLERANCE
    }
}

/// Tells a window that reached the requested geometry from one the system held
/// at another. A window cannot pass the edge of its display or its own size
/// limits, so a geometry that differs from the request and holds still for
/// `SETTLED_READS` is the effect that landed, not a write still in flight. The
/// first reads after the write can still show the frame the window started at,
/// so one read is never enough, and a clamp back to that frame is still a clamp.
#[derive(Clone)]
pub(crate) struct GeometryWatch {
    axis: GeometryAxis,
    expected: Rect,
    anchor: Option<(f64, f64)>,
    unchanged_reads: u32,
}

impl GeometryWatch {
    pub(crate) fn new(axis: GeometryAxis, expected: Rect) -> Self {
        Self {
            axis,
            expected,
            anchor: None,
            unchanged_reads: 0,
        }
    }

    pub(crate) fn observe(&mut self, actual: Rect) -> GeometryVerdict {
        if self.axis.close(actual, self.expected) {
            return GeometryVerdict::Reached;
        }
        let pair = self.axis.pair(actual);
        let held = self.anchor.is_some_and(|anchor| {
            (anchor.0 - pair.0).abs() <= SETTLE_EPSILON
                && (anchor.1 - pair.1).abs() <= SETTLE_EPSILON
        });
        if held {
            self.unchanged_reads += 1;
        } else {
            self.anchor = Some(pair);
            self.unchanged_reads = 0;
        }
        if self.unchanged_reads >= SETTLED_READS {
            GeometryVerdict::Clamped(actual)
        } else {
            GeometryVerdict::Pending
        }
    }
}

#[cfg(test)]
#[path = "window_geometry_watch_tests.rs"]
mod tests;
