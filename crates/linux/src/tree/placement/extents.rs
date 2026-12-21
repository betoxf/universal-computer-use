use agent_desktop_core::Rect;

/// Screen-space extents as the toolkit reports them. Zero and negative
/// values are reported values, not errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Extents {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

impl Extents {
    pub(crate) fn offset(self, by: (i32, i32)) -> Option<Self> {
        Some(Self {
            x: self.x.checked_add(by.0)?,
            y: self.y.checked_add(by.1)?,
            ..self
        })
    }
}

impl From<Extents> for Rect {
    fn from(extents: Extents) -> Self {
        Self {
            x: f64::from(extents.x),
            y: f64::from(extents.y),
            width: f64::from(extents.width),
            height: f64::from(extents.height),
        }
    }
}

pub(crate) fn is_sentinel(rect: Extents) -> bool {
    rect.x == i32::MIN || rect.y == i32::MIN
}

/// Whether a rectangle can be aimed at: both axes positive and no coordinate
/// at the `INT32_MIN` position a hidden GTK 3 widget reports.
pub(crate) fn aimable(rect: Extents) -> bool {
    rect.width > 0 && rect.height > 0 && !is_sentinel(rect)
}

/// Whether a node reports no usable size at a real position, as a toolkit
/// grouping node does with `-1` extents. The hidden sentinel position is not
/// a grouping node: such a widget is hidden and holds nothing a pointer reaches.
pub(crate) fn has_no_geometry(rect: Extents) -> bool {
    rect.x != i32::MIN && rect.y != i32::MIN && (rect.width <= 0 || rect.height <= 0)
}

/// Whether `point` lies in `rect` (half-open) and the rectangle is one a
/// pointer can reach. A zero axis, a negative size and the sentinel position
/// are values, not errors, and none of them can be hit.
pub(crate) fn admits(rect: Extents, point: (i32, i32)) -> bool {
    if !aimable(rect) {
        return false;
    }
    let inside = |origin: i32, extent: i32, at: i32| {
        i64::from(at) >= i64::from(origin) && i64::from(at) < i64::from(origin) + i64::from(extent)
    };
    inside(rect.x, rect.width, point.0) && inside(rect.y, rect.height, point.1)
}

/// The whole-pixel point a floating point one falls in, or `None` when it is
/// not finite or out of range.
pub(crate) fn pixel(x: f64, y: f64) -> Option<(i32, i32)> {
    let to_pixel = |value: f64| {
        let floor = value.floor();
        (floor.is_finite() && floor >= f64::from(i32::MIN) && floor <= f64::from(i32::MAX))
            .then_some(floor as i32)
    };
    Some((to_pixel(x)?, to_pixel(y)?))
}

fn overlaps(node: Extents, display: Extents) -> bool {
    let across = i64::from(node.x) < i64::from(display.x) + i64::from(display.width)
        && i64::from(node.x) + i64::from(node.width) > i64::from(display.x);
    let down = i64::from(node.y) < i64::from(display.y) + i64::from(display.height)
        && i64::from(node.y) + i64::from(node.height) > i64::from(display.y);
    across && down
}

/// Whether a rectangle of positive area in screen coordinates shares no area
/// with any display. Nothing read of either side is not evidence: a missing or
/// empty display list, a missing rectangle, a rectangle without area and the
/// `INT32_MIN` sentinel position all answer `false`.
pub(crate) fn off_every_display(node: Option<Extents>, displays: Option<&[Extents]>) -> bool {
    let (Some(node), Some(displays)) = (node, displays) else {
        return false;
    };
    aimable(node)
        && !displays.is_empty()
        && !displays.iter().any(|display| overlaps(node, *display))
}

#[cfg(test)]
#[path = "extents_tests.rs"]
mod tests;
