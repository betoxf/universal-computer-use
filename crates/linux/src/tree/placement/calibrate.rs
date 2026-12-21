use super::extents::is_sentinel;
use crate::tree::Extents;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::properties::toolkit_trust::reports_global_position;

const ORIGIN_TOLERANCE: i64 = 1;

/// The rectangle a pointer can be aimed at, in screen coordinates: the
/// toolkit's own for global-position toolkits, the window rectangle moved to
/// the client origin otherwise, and `None` when neither can be proved. The
/// screen extents of a toolkit that does not report them globally are never a
/// position: GTK 4 reads `[0, 0, w, h]` for nearly every node.
pub(crate) fn pointer_bounds(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client_origin: Option<(i32, i32)>,
) -> Option<Extents> {
    if reports_global_position(toolkit) {
        return Some(screen);
    }
    if is_sentinel(window) {
        return None;
    }
    window.offset(client_origin?)
}

/// Whether the screen rectangle and the window rectangle describe the same
/// place once the window rectangle is moved to the client origin, to within
/// one pixel on each axis.
pub(crate) fn origins_agree(screen: Extents, window: Extents, client_origin: (i32, i32)) -> bool {
    let near = |screen: i32, window: i32, origin: i32| {
        (i64::from(screen) - i64::from(window) - i64::from(origin)).abs() <= ORIGIN_TOLERANCE
    };
    near(screen.x, window.x, client_origin.0) && near(screen.y, window.y, client_origin.1)
}

/// A target's rectangle in the pointer frame, and where the window sits in
/// that frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Calibrated {
    pub(crate) rect: Extents,
    pub(crate) window_origin: (i32, i32),
    /// The origins disagree and only the toolkit's screen rectangle places the
    /// target, so delivery needs the point query to land on the target.
    pub(crate) screen_only: bool,
}

/// The geometry a hit test may rely on, or `None` when it cannot be proved.
/// A global-position toolkit is accepted only when its screen extents agree
/// with its window extents and the window's X11 client origin; any other
/// toolkit is accepted only as its window extents moved to the client origin.
pub(crate) fn calibrate(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client_origin: Option<(i32, i32)>,
) -> Option<Calibrated> {
    let origin = client_origin?;
    if reports_global_position(toolkit) && !origins_agree(screen, window, origin) {
        return None;
    }
    let rect = pointer_bounds(toolkit, screen, window, Some(origin))?;
    let window_origin = if reports_global_position(toolkit) {
        window_point((window.x, window.y), (screen.x, screen.y))?
    } else {
        origin
    };
    Some(Calibrated {
        rect,
        window_origin,
        screen_only: false,
    })
}

fn within(inner: Extents, outer: Extents) -> bool {
    let end = |origin: i32, size: i32| i64::from(origin) + i64::from(size);
    inner.width > 0
        && inner.height > 0
        && inner.x >= outer.x
        && inner.y >= outer.y
        && end(inner.x, inner.width) <= end(outer.x, outer.width)
        && end(inner.y, inner.height) <= end(outer.y, outer.height)
}

/// The calibration of a global-position toolkit whose window origin drifts
/// from the X client origin: its screen rectangle stands only while it lies
/// inside the X client rectangle, and the result is marked `screen_only`.
/// Any other case is `None`.
pub(crate) fn calibrate_by_screen(
    toolkit: &ToolkitId,
    screen: Extents,
    window: Extents,
    client: Extents,
) -> Option<Calibrated> {
    if !reports_global_position(toolkit) || is_sentinel(window) || !within(screen, client) {
        return None;
    }
    Some(Calibrated {
        rect: screen,
        window_origin: window_point((window.x, window.y), (screen.x, screen.y))?,
        screen_only: true,
    })
}

/// The point in window coordinates for a point in the pointer frame.
pub(crate) fn window_point(window_origin: (i32, i32), point: (i32, i32)) -> Option<(i32, i32)> {
    Some((
        point.0.checked_sub(window_origin.0)?,
        point.1.checked_sub(window_origin.1)?,
    ))
}

/// The popup's window-coordinate origin can be nonzero. Translate its local
/// root to its own X11 origin before placing an item in screen coordinates.
pub(crate) fn popup_origin(origin: (i32, i32), root: Extents) -> Option<(i32, i32)> {
    window_point((root.x, root.y), origin)
}

#[cfg(test)]
#[path = "calibrate_tests.rs"]
mod tests;

/// Fits a screen-space AT-SPI frame to either the bare client bounds or the
/// outer decorated bounds including WM frame extents.
pub(super) fn fitted_screen_scale(
    client: &crate::system::x11::X11Client,
    bounds: Extents,
    frame: Extents,
) -> Option<super::transform::Quarter> {
    let decorated = client.extents.and_then(|extents| {
        let left = i32::try_from(extents.left).ok()?;
        let right = i32::try_from(extents.right).ok()?;
        let top = i32::try_from(extents.top).ok()?;
        let bottom = i32::try_from(extents.bottom).ok()?;
        Some(Extents {
            x: bounds.x.checked_sub(left)?,
            y: bounds.y.checked_sub(top)?,
            width: bounds.width.checked_add(left)?.checked_add(right)?,
            height: bounds.height.checked_add(top)?.checked_add(bottom)?,
        })
    });
    let bare = super::transform::fitted_scale(bounds, frame);
    let outer = decorated.and_then(|rect| {
        let scale = super::transform::fitted_scale(rect, frame)?;
        let scaled = scale.scale_rect(frame)?;
        (super::transform::holds_within_tolerance(scaled, rect)
            && super::transform::holds_within_tolerance(rect, scaled))
        .then_some(scale)
    });
    match (bare, outer) {
        (Some(a), Some(b)) if a != b => None,
        _ => bare.or(outer),
    }
}

/// Resolves the scale and logical top-left offset for a `--window-xy` point
/// given the AT-SPI `frame`, shadow-trimmed `listed` bounds, and client shadow.
pub(crate) fn window_point_scale(
    frame: Extents,
    listed: agent_desktop_core::Rect,
    shadow: (i32, i32, i32, i32),
    calibrated: Option<super::transform::Quarter>,
) -> Option<(super::transform::Quarter, (i32, i32))> {
    let (l, t, r, bot) = shadow;
    let bare = Extents {
        x: listed.x.round() as i32,
        y: listed.y.round() as i32,
        width: listed.width.round() as i32,
        height: listed.height.round() as i32,
    };
    if let Some(s) = super::transform::fitted_scale(bare, frame) {
        return Some((s, (0, 0)));
    }
    if shadow != (0, 0, 0, 0) {
        let outer = Extents {
            x: bare.x.saturating_sub(l),
            y: bare.y.saturating_sub(t),
            width: bare.width.saturating_add(l).saturating_add(r),
            height: bare.height.saturating_add(t).saturating_add(bot),
        };
        if let Some(s) = super::transform::fitted_scale(outer, frame) {
            return Some((s, (l, t)));
        }
    }
    calibrated.map(|s| (s, (0, 0)))
}
