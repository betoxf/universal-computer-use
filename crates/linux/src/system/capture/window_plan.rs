use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, DisplayInfo, ErrorCode, Rect, WindowInfo,
};

use super::display::scale_for;
use super::pixels::MAX_PIXELS;
use super::window_obstruction::Cover;
use super::window_unit::{Unit, choose};
use crate::system::x11::FrameExtents;
use crate::system::x11::capture::grab::{DrawableInfo, GrabError, GrabRect, MapState, Raw};
use crate::tree::Extents;

/// Where a window sits on the display: its client area, the client-side
/// shadow inset, the frame the window manager draws and that frame's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Geometry {
    pub(crate) client: Extents,
    pub(crate) inset: (i16, i16),
    pub(crate) frame: Option<Extents>,
    pub(crate) frame_id: Option<u32>,
}

/// What one grab takes: the drawable, the rectangle it reads inside it and
/// the area of the window that rectangle shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) drawable: u32,
    pub(crate) rect: Extents,
    pub(crate) area: GrabRect,
}

/// The way a window's own pixels are read: straight from the drawable, or
/// through a redirect that holds them whatever is drawn over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Plain,
    Redirect,
}

pub(crate) fn refusal(code: ErrorCode, message: &str, suggestion: &str) -> AdapterError {
    AdapterError::new(code, message)
        .with_suggestion(suggestion)
        .with_disposition(DeliverySemantics::not_delivered())
}

fn not_viewable(compositing: bool) -> AdapterError {
    let message = if compositing {
        "The window is not viewable, so it has no pixels to capture"
    } else {
        "The window is not viewable and the window manager does not composite, so it has no pixels to capture"
    };
    refusal(
        ErrorCode::InvalidArgs,
        message,
        "Restore the window with 'restore', then retry",
    )
}

pub(crate) fn stopped(window: &WindowInfo) -> AdapterError {
    AdapterError::app_unresponsive(&window.app).with_details(serde_json::json!({
        "pid": window.pid,
        "process_instance": window.process_instance,
    }))
}

pub(crate) fn covered() -> AdapterError {
    refusal(
        ErrorCode::ActionFailed,
        "Another window is drawn over this window and its own pixels could not be read",
        "Raise the window with 'focus-window', or move what covers it, then retry",
    )
    .with_details(serde_json::json!({ "reason": "covered" }))
}

pub(crate) fn changed() -> AdapterError {
    AdapterError::stale_ref_because("The window changed while it was being captured")
        .with_suggestion("Run 'list-windows' to refresh window identifiers, then retry")
}

pub(crate) fn needs_instance(window: &WindowInfo) -> Result<(), AdapterError> {
    if window.process_instance.is_some() {
        return Ok(());
    }
    Err(refusal(
        ErrorCode::InvalidArgs,
        "Exact window screenshot requires a process instance token",
        "Refresh the target with 'list-windows', then retry",
    ))
}

/// The adapter error of a failed grab or drawable read. A window that goes
/// away mid-capture is a stale target, not a missing one.
pub(crate) fn grab_failure(error: GrabError, deadline: Deadline) -> AdapterError {
    match error {
        GrabError::Gone => {
            AdapterError::stale_ref_because("The window closed while it was being captured")
                .with_suggestion("Run 'list-windows' to refresh window identifiers, then retry")
        }
        GrabError::OffScreen => AdapterError::from(GrabError::OffScreen)
            .with_suggestion("Move the window fully onto the screen, then retry")
            .with_details(serde_json::json!({ "reason": "off_screen" })),
        GrabError::Timeout => deadline.timeout_error(),
        other => other.into(),
    }
}

pub(crate) fn inside_shadow(rect: Extents, shadow: Option<FrameExtents>) -> (Extents, (i16, i16)) {
    let inset = shadow.and_then(|shadow| {
        let left = i32::try_from(shadow.left).ok()?;
        let right = i32::try_from(shadow.right).ok()?;
        let top = i32::try_from(shadow.top).ok()?;
        let bottom = i32::try_from(shadow.bottom).ok()?;
        let width = rect.width.checked_sub(left)?.checked_sub(right)?;
        let height = rect.height.checked_sub(top)?.checked_sub(bottom)?;
        let inset = (i16::try_from(left).ok()?, i16::try_from(top).ok()?);
        (width > 0 && height > 0).then(|| {
            (
                Extents {
                    x: rect.x + left,
                    y: rect.y + top,
                    width,
                    height,
                },
                inset,
            )
        })
    });
    inset.unwrap_or((rect, (0, 0)))
}

/// The geometry of a window from what the display says of its client and of
/// the frame above it. A client that is not viewable has no pixels.
pub(crate) fn geometry_of(
    client: &DrawableInfo,
    frame: Option<(u32, &DrawableInfo)>,
    compositing: bool,
) -> Result<Geometry, AdapterError> {
    if !matches!(client.map_state, MapState::Viewable) {
        return Err(not_viewable(compositing));
    }
    let (area, inset) = inside_shadow(client.rect, client.shadow);
    Ok(Geometry {
        client: area,
        inset,
        frame: frame.map(|(_, described)| described.rect),
        frame_id: frame.map(|(id, _)| id),
    })
}

fn unit_of(geometry: &Geometry, bounds: Option<Rect>, strict: bool) -> Result<Unit, AdapterError> {
    let proven = choose(geometry.client, geometry.frame, bounds);
    if proven == Unit::Unproven && strict {
        return Err(refusal(
            ErrorCode::ActionFailed,
            "No drawable of the window matches the bounds the window reports",
            "Capture the window with 'screenshot --window-id' instead",
        ));
    }
    Ok(match proven {
        Unit::Unproven => Unit::Client,
        unit => unit,
    })
}

fn grab_rect_of(rect: Extents, inset: (i16, i16)) -> Result<GrabRect, AdapterError> {
    let too_large = || {
        refusal(
            ErrorCode::ActionFailed,
            "The window is too large to capture",
            "Make the window smaller, then retry",
        )
    };
    let width = u16::try_from(rect.width).map_err(|_| too_large())?;
    let height = u16::try_from(rect.height).map_err(|_| too_large())?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(too_large());
    }
    Ok(GrabRect {
        x: inset.0,
        y: inset.1,
        width,
        height,
    })
}

/// Which drawable and rectangle a grab takes. `strict` refuses a window whose
/// drawables match no reported bounds; otherwise such a window is grabbed as
/// its client area less its shadow, the rectangle `bounds` names.
pub(crate) fn plan_of(
    geometry: &Geometry,
    bounds: Option<Rect>,
    strict: bool,
    client: u32,
) -> Result<Plan, AdapterError> {
    let unit = unit_of(geometry, bounds, strict)?;
    let (drawable, rect, inset) = match (unit, geometry.frame_id, geometry.frame) {
        (Unit::Frame, Some(id), Some(rect)) => (id, rect, (0, 0)),
        _ => (client, geometry.client, geometry.inset),
    };
    Ok(Plan {
        drawable,
        rect,
        area: grab_rect_of(rect, inset)?,
    })
}

/// A plain grab only when nothing draws over the window or a compositor
/// keeps its pixels; an unknown cover is read through the redirect.
pub(crate) fn route_of(compositing: bool, cover: Cover) -> Route {
    if compositing || cover == Cover::Clear {
        Route::Plain
    } else {
        Route::Redirect
    }
}

/// A grab that could not prove the window's own paint through a redirect is a
/// covered window; every other failure keeps its own cause.
pub(crate) fn settled_grab(
    route: Route,
    outcome: Result<Raw, GrabError>,
    deadline: Deadline,
) -> Result<Raw, AdapterError> {
    match outcome {
        Ok(raw) => Ok(raw),
        Err(GrabError::UnprovenPaint) if route == Route::Redirect => Err(covered()),
        Err(error) => Err(grab_failure(error, deadline)),
    }
}

/// The scale of the display the window mostly lies on, one when the displays
/// could not be listed.
pub(crate) fn scale_of(
    displays: Option<&[DisplayInfo]>,
    bounds: Option<Rect>,
    rect: Extents,
) -> f64 {
    scale_for(
        displays.unwrap_or_default(),
        bounds.unwrap_or_else(|| rect.into()),
    )
}

#[cfg(test)]
#[path = "window_plan_tests.rs"]
mod tests;
