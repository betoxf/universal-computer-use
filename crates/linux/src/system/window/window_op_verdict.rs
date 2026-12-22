use std::time::Duration;

use agent_desktop_core::{
    AdapterError, DeliverySemantics, ErrorCode, Rect, WindowOp, WindowReadback,
};
use serde_json::{Value, json};

use super::native_correlation::NativeCorrelation;
use super::surface_state::{Owner, Placement, SurfaceState};
use super::toplevel_hint::HintMatch;
use super::window_op_hold::Shadow;
use crate::system::display::session_capabilities::SessionCapabilities;

use crate::system::focus::focus_cause::Cause;
use crate::system::x11::X11Read;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::system::x11::control::{AllowedActions, ControlError};

/// How far a read-back rectangle may sit from the requested one, in pixels,
/// and still count as the request satisfied.
pub(in crate::system) const POSITION_TOLERANCE: i32 = 2;

/// How long a window manager gets to apply a request before the read-back is
/// final.
/// How often a read-back or a wait is repeated.
pub(in crate::system) const POLL: Duration = Duration::from_millis(25);

pub(in crate::system) const SETTLE_BUDGET: Duration = Duration::from_millis(250);

const MAX_DIMENSION: f64 = 1_000_000.0;
const MAX_COORDINATE: f64 = 1_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system) enum Verdict {
    Satisfied,
    Pending,
    Mismatch,
}

fn near(wanted: i64, observed: i32) -> bool {
    (wanted - i64::from(observed)).abs() <= i64::from(POSITION_TOLERANCE)
}

fn field(wanted: Option<i64>, observed: i32) -> bool {
    wanted.is_none_or(|wanted| near(wanted, observed))
}

pub(in crate::system) fn holds(write: &WindowWrite, observed: &WindowFacts) -> bool {
    match write {
        WindowWrite::MoveResize {
            x,
            y,
            width,
            height,
        } => {
            field(x.map(i64::from), observed.client.x)
                && field(y.map(i64::from), observed.client.y)
                && field(width.map(i64::from), observed.client.width)
                && field(height.map(i64::from), observed.client.height)
        }
        WindowWrite::Iconify => observed.hidden,
        WindowWrite::SetMaximized(true) => {
            observed.maximized_vertical && observed.maximized_horizontal
        }
        WindowWrite::SetMaximized(false) => {
            !observed.maximized_vertical && !observed.maximized_horizontal
        }
    }
}

/// Judges one read-back of the window against what was asked. A read-back
/// that does not hold is `Pending` while the window manager may still be
/// applying the request and `Mismatch` only once `at_limit` says it is not.
pub(in crate::system) fn judge(
    write: &WindowWrite,
    observed: &WindowFacts,
    at_limit: bool,
) -> Verdict {
    match (holds(write, observed), at_limit) {
        (true, _) => Verdict::Satisfied,
        (false, false) => Verdict::Pending,
        (false, true) => Verdict::Mismatch,
    }
}

fn rectangle(rect: &Rect) -> Value {
    json!({ "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height })
}

fn requested_of(write: &WindowWrite) -> Value {
    match write {
        WindowWrite::MoveResize {
            x,
            y,
            width,
            height,
        } => json!({ "x": x, "y": y, "width": width, "height": height }),
        WindowWrite::Iconify => json!({ "hidden": true }),
        WindowWrite::SetMaximized(on) => json!({ "maximized": on }),
    }
}

pub(in crate::system) fn observed_of(observed: Option<&WindowFacts>) -> Value {
    observed.map_or(Value::Null, |facts| {
        json!({
            "x": facts.client.x,
            "y": facts.client.y,
            "width": facts.client.width,
            "height": facts.client.height,
            "hidden": facts.hidden,
            "maximized_vertical": facts.maximized_vertical,
            "maximized_horizontal": facts.maximized_horizontal,
        })
    })
}

/// The error of a request whose read-back never held: what was asked, what
/// was seen, and for a rectangle the display bounds a clamp came from.
pub(in crate::system) fn unverified(
    write: &WindowWrite,
    observed: Option<&WindowFacts>,
    displays: &[Rect],
) -> AdapterError {
    let (cause, message, suggestion) = match observed {
        Some(_) => (
            "readback_mismatch",
            "The window manager left the window other than requested",
            "The window manager or the window's size hints constrained the request, and a window cannot be larger than the screen; read the held size from 'list-windows'",
        ),
        None => (
            "readback_unavailable",
            "The window could not be read back after the request, so its effect is unknown",
            "Run 'list-windows' to see the window as it is now before sending the request again",
        ),
    };
    let mut details = json!({
        "cause": cause,
        "requested": requested_of(write),
        "observed": observed_of(observed),
    });
    if observed.is_some() && matches!(write, WindowWrite::MoveResize { .. }) {
        details["display_bounds"] = displays.iter().map(rectangle).collect();
    }
    AdapterError::new(ErrorCode::ActionFailed, message)
        .with_suggestion(suggestion)
        .with_details(details)
        .with_disposition(DeliverySemantics::delivered_unverified())
}

fn invalid(message: &str) -> AdapterError {
    AdapterError::new(ErrorCode::InvalidArgs, message)
        .with_disposition(DeliverySemantics::not_delivered())
}

/// The write an operation asks for, or `None` for a restore, which reads the
/// window first. A size or place that is not one is refused.
pub(in crate::system) fn requested(op: &WindowOp) -> Result<Option<WindowWrite>, AdapterError> {
    Ok(match *op {
        WindowOp::Resize { width, height } => {
            let valid = |side: f64| (0.5..=MAX_DIMENSION).contains(&side);
            if !valid(width) || !valid(height) {
                return Err(invalid(
                    "Window width and height must be finite, at least one pixel, and at most 1000000",
                ));
            }
            Some(WindowWrite::MoveResize {
                x: None,
                y: None,
                width: Some(width.round() as u32),
                height: Some(height.round() as u32),
            })
        }
        WindowOp::Move { x, y } => {
            let valid = |axis: f64| axis.is_finite() && axis.abs() <= MAX_COORDINATE;
            if !valid(x) || !valid(y) {
                return Err(invalid(
                    "Window coordinates must be finite and within -1000000..=1000000",
                ));
            }
            Some(WindowWrite::MoveResize {
                x: Some(x.round() as i32),
                y: Some(y.round() as i32),
                width: None,
                height: None,
            })
        }
        WindowOp::Minimize => Some(WindowWrite::Iconify),
        WindowOp::Maximize => Some(WindowWrite::SetMaximized(true)),
        WindowOp::Restore => None,
    })
}

pub(in crate::system) fn refused(
    code: ErrorCode,
    cause: &str,
    message: &str,
    suggestion: &str,
) -> AdapterError {
    AdapterError::new(code, message)
        .with_suggestion(suggestion)
        .with_details(json!({ "cause": cause, "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(in crate::system) fn unreadable() -> AdapterError {
    refused(
        ErrorCode::ActionFailed,
        "x11_unavailable",
        "The display server did not describe the window in time",
        "Run 'list-windows' to confirm the window, then retry",
    )
}

pub(in crate::system) fn unsupported_session<T>(read: &X11Read<T>) -> AdapterError {
    match read {
        X11Read::NotX11 => refused(
            ErrorCode::ActionNotSupported,
            "wayland_session",
            "A Wayland session lets no client move, resize, minimize or maximize another client's window",
            "Run the desktop session on X11 with a window manager, or operate the window yourself",
        ),
        X11Read::NoManager => refused(
            ErrorCode::ActionNotSupported,
            "no_window_manager",
            "No window manager is running, so nothing can apply the request",
            "Run the desktop session with a window manager, or operate the window yourself",
        ),
        X11Read::Ready(_) | X11Read::Unavailable => unreadable(),
    }
}

pub(in crate::system) fn native_wayland(correlation: HintMatch) -> AdapterError {
    let mut error = unsupported_session(&X11Read::<()>::NotX11);
    if let Some(serde_json::Value::Object(details)) = error.details.as_mut() {
        details.extend(correlation.refusal_details());
    }
    error
}

pub(in crate::system) fn no_client(cause: Cause) -> AdapterError {
    match cause {
        Cause::AmbiguousWindow => AdapterError::ambiguous_target(
            "More than one display window matches this window, so none is changed",
        )
        .with_suggestion("Give the windows different titles, then retry")
        .with_details(json!({ "cause": cause.as_str(), "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered()),
        _ => refused(
            ErrorCode::ActionNotSupported,
            cause.as_str(),
            "The window has no client on the display, so it cannot be changed from here",
            "Run 'list-windows' to confirm the window is mapped, then retry",
        ),
    }
}

pub(in crate::system) fn write_failed(error: ControlError) -> AdapterError {
    match error {
        ControlError::StaleWindow => {
            AdapterError::stale_ref_because("The window owner changed or could not be verified")
                .with_disposition(DeliverySemantics::not_delivered())
        }
        ControlError::BadWindow => refused(
            ErrorCode::WindowNotFound,
            "window_destroyed",
            "The window no longer exists on the display",
            "Run 'list-windows' to find the window again",
        ),
        ControlError::NoDisplay => unreadable(),
        ControlError::TimedOut => {
            AdapterError::timeout("The display server did not accept the request in time")
                .with_disposition(DeliverySemantics::not_delivered())
        }
        ControlError::SendFailed => AdapterError::new(
            ErrorCode::ActionFailed,
            "The request could not be written to the display server",
        )
        .with_suggestion("Run 'list-windows' to see whether the window changed, then retry")
        .with_disposition(DeliverySemantics::uncertain()),
    }
}

/// A window the window manager lists as not maximizable or not resizable
/// cannot do it, so the request is refused before any write. A manager that
/// set no list gives no evidence, and the request goes on.
pub(in crate::system) fn ensure_window_capability(
    allowed: AllowedActions,
    op: &WindowOp,
) -> Result<(), AdapterError> {
    let (permitted, verb, action) = match op {
        WindowOp::Maximize => (allowed.maximize, "maximized", "_NET_WM_ACTION_MAXIMIZE"),
        WindowOp::Resize { .. } => (allowed.resize, "resized", "_NET_WM_ACTION_RESIZE"),
        WindowOp::Minimize | WindowOp::Move { .. } | WindowOp::Restore => return Ok(()),
    };
    if permitted != Some(false) {
        return Ok(());
    }
    Err(refused(
        ErrorCode::ActionNotSupported,
        "operation_not_allowed",
        &format!("This window cannot be {verb}: the window manager does not allow {action}"),
        "Run 'list-windows' and pick a window that offers this operation",
    ))
}

/// What a successful window operation read back before it answered. A
/// restore is left unverified because its branches can lift a minimized
/// window, clear maximization, return a saved place, or change nothing; no
/// single readback scope describes every successful restore.
pub(in crate::system) fn window_readback(op: &WindowOp) -> Option<WindowReadback> {
    (!matches!(op, WindowOp::Restore))
        .then(|| WindowReadback::for_window_op(op, f64::from(POSITION_TOLERANCE), "pixels"))
}

pub(in crate::system) fn stale_owner() -> AdapterError {
    AdapterError::stale_ref_because(
        "The window belongs to a different process instance or the process has exited",
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The client and shadow of the frame, from a surface read before any write.
pub(in crate::system) fn locate(
    state: &SurfaceState,
    caps: &SessionCapabilities,
    hint: impl FnOnce() -> HintMatch,
) -> Result<(u32, Shadow), AdapterError> {
    if !matches!(state.owner, Owner::Same(_)) {
        return Err(stale_owner());
    }
    let correlation = match &state.correlation {
        X11Read::Ready(correlation) => correlation,
        _ if caps.wayland_desktop() => return Err(native_wayland(hint())),
        other => return Err(unsupported_session(other)),
    };
    match correlation {
        NativeCorrelation::UniqueBijection(id) => {
            let shadow = match state.placement {
                Placement::Known { shadow, .. } => shadow,
                Placement::Unknown(_) => (0, 0, 0, 0),
            };
            Ok((*id, shadow))
        }
        NativeCorrelation::Ambiguous(_) => Err(no_client(Cause::AmbiguousWindow)),
        NativeCorrelation::Incomplete if caps.wayland_desktop() => Err(native_wayland(hint())),
        NativeCorrelation::Incomplete => Err(no_client(Cause::WindowNotMapped)),
    }
}

pub(in crate::system) fn ownership_unverified() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The window's ownership could not be read back after the operation",
    )
    .with_suggestion("Run 'list-windows' to confirm the window before retrying")
    .with_details(serde_json::json!({ "cause": "ownership_unverified" }))
    .with_disposition(DeliverySemantics::delivered_unverified())
}

pub(in crate::system) fn owner_changed() -> AdapterError {
    AdapterError::new(
        ErrorCode::WindowNotFound,
        "The window disappeared or its owner changed during the operation",
    )
    .with_suggestion("Run 'list-windows' to find the window again")
    .with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(test)]
#[path = "window_op_verdict_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "window_op_capability_tests.rs"]
mod capability_tests;

#[cfg(test)]
#[path = "window_op_report_tests.rs"]
mod report_tests;
