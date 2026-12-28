use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, ImageBuffer, ScreenshotTarget, WindowInfo,
};

use std::sync::Arc;

use crate::system::SharedBus;
use crate::system::capture::display::select;
use crate::system::capture::wayland_copy::capture_output;
use crate::system::capture::wayland_copy_model::CopyFailure;
use crate::system::capture::wayland_portal::{capture_wayland, window_unsupported};
use crate::system::capture::window::Capturer;
use crate::system::capture::{display, window};
use crate::system::display::list_wayland_displays;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Route, capture_route};
use crate::system::overlay::cursor_overlay;

/// How long a person has to answer the portal's first-use dialog. The command's
/// own budget is for calls that need no person; a person has to read the
/// dialog and click, and the portal needs a second more to answer. The portal
/// ends an unanswered dialog at 25 s and honours `Request.Close` only then, so a
/// shorter wait leaves a live dialog whose late Allow writes the desktop to a
/// file nobody removes. No caller deadline, inherited or not, shortens it.
pub(crate) const CONSENT_BUDGET_MS: u64 = 30_000;

pub(crate) fn consent_deadline(command: Deadline) -> Result<Deadline, AdapterError> {
    let consent = Deadline::detached_after(CONSENT_BUDGET_MS)?;
    Ok(if consent.remaining() > command.remaining() {
        consent
    } else {
        command
    })
}

/// Captures `target` by the session's route. A window is only ever captured on
/// X11; every Wayland window request is refused before any X11 call. A Wayland
/// full-screen capture of a session with one display tries shared memory first.
pub(crate) fn capture_with(
    cx: &Capturer,
    route: &Route,
    target: ScreenshotTarget,
    deadline: Deadline,
) -> Result<ImageBuffer, AdapterError> {
    if matches!(route, Route::PortalScreenshot | Route::WlScreenCopy)
        && !matches!(target, ScreenshotTarget::ExactWindow(_))
        && let Some(image) = prefer_copy(
            copy_screen(cx.caps(), &target, deadline),
            deadline.is_expired(),
            matches!(route, Route::PortalScreenshot),
        )?
    {
        return Ok(image);
    }
    match (route, target) {
        (Route::PortalScreenshot, target) => capture_wayland(&target, consent_deadline(deadline)?),
        (Route::WlScreenCopy, ScreenshotTarget::ExactWindow(_)) => Err(window_unsupported()),
        (Route::WlScreenCopy, _) => Err(AdapterError::not_supported("wayland_screen_copy")),
        (Route::X11(_), ScreenshotTarget::ExactWindow(window)) => {
            window::capture(cx, &window, false, deadline)
        }
        (Route::X11(_), target) => display::capture(cx, &target, deadline),
        (
            Route::MutterRemoteDesktop
            | Route::VirtualDevices
            | Route::PortalEis
            | Route::WlClipboardTool
            | Route::WlDataControl
            | Route::Unknown
            | Route::Unavailable(_),
            _,
        ) => Err(window_unsupported()),
    }
    .map_err(AdapterError::unsent)
}

/// The shared-memory capture of the display `target` names, or `None` where no
/// Wayland socket is reachable. The display's id is its `wl_output` name.
fn copy_screen(
    caps: &SessionCapabilities,
    target: &ScreenshotTarget,
    deadline: Deadline,
) -> Result<Option<Result<ImageBuffer, CopyFailure>>, AdapterError> {
    let DesktopTransport::Wayland(socket) = caps.desktop() else {
        return Ok(None);
    };
    let Ok(all) = list_wayland_displays(deadline) else {
        return Ok(None);
    };
    let (_, display) = select(&all, target)?;
    let name = display.id.split('+').next().unwrap_or_default();
    Ok(Some(capture_output(socket, Some(name), deadline).map(
        |mut image| {
            if display.scale.is_finite() && display.scale > 0.0 {
                image.scale_factor = display.scale;
            }
            image
        },
    )))
}

/// The shared-memory capture of the display, when one was made. When a portal
/// fallback exists, a non-terminal copy failure falls through to it; without
/// a portal, the real copy failure is surfaced instead of `wayland_screen_copy`.
fn prefer_copy(
    copied: Result<Option<Result<ImageBuffer, CopyFailure>>, AdapterError>,
    deadline_spent: bool,
    has_portal: bool,
) -> Result<Option<ImageBuffer>, AdapterError> {
    match copied? {
        Some(Ok(image)) => Ok(Some(image)),
        Some(Err(CopyFailure::Failed(error)))
            if !has_portal || (error.code == ErrorCode::Timeout && deadline_spent) =>
        {
            Err(error)
        }
        Some(Err(CopyFailure::Stopped(why))) if !has_portal => Err(AdapterError::new(
            ErrorCode::ActionFailed,
            format!("The display stopped during screen copy: {why}"),
        )),
        Some(Err(CopyFailure::Unsupported(why))) if !has_portal => {
            Err(AdapterError::not_supported("wayland_screen_copy").with_platform_detail(why))
        }
        Some(Err(_)) | None => Ok(None),
    }
}

/// Captures the window for the debug frame, refusing a window whose drawables
/// match no reported bounds rather than returning an image core would reject.
pub(crate) fn capture_frame_with(
    cx: &Capturer,
    route: &Route,
    window: &WindowInfo,
    deadline: Deadline,
) -> Result<ImageBuffer, AdapterError> {
    match route {
        Route::X11(_) => window::capture(cx, window, true, deadline),
        Route::MutterRemoteDesktop
        | Route::VirtualDevices
        | Route::PortalEis
        | Route::PortalScreenshot
        | Route::WlScreenCopy
        | Route::WlClipboardTool
        | Route::WlDataControl
        | Route::Unknown
        | Route::Unavailable(_) => Err(window_unsupported()),
    }
    .map_err(AdapterError::unsent)
}

fn with_capturer<T>(
    caps: &Arc<SessionCapabilities>,
    bus: &SharedBus,
    route: &Route,
    deadline: Deadline,
    run: impl FnOnce(&Capturer) -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    let cx = Capturer::new(caps, bus);
    match route {
        Route::X11(display) => cursor_overlay::with_hidden(display, deadline, || run(&cx)),
        Route::MutterRemoteDesktop
        | Route::VirtualDevices
        | Route::PortalEis
        | Route::PortalScreenshot
        | Route::WlScreenCopy
        | Route::WlClipboardTool
        | Route::WlDataControl
        | Route::Unknown
        | Route::Unavailable(_) => run(&cx),
    }
}

pub(crate) fn screenshot(
    bus: &SharedBus,
    target: ScreenshotTarget,
    deadline: Deadline,
) -> Result<ImageBuffer, AdapterError> {
    let caps = SessionCapabilities::current();
    let route = capture_route(&caps, deadline).map_err(AdapterError::unsent)?;
    with_capturer(&caps, bus, &route, deadline, |cx| {
        capture_with(cx, &route, target, deadline)
    })
    .map_err(AdapterError::unsent)
}

pub(crate) fn screenshot_window_frame(
    bus: &SharedBus,
    window: &WindowInfo,
    deadline: Deadline,
) -> Result<ImageBuffer, AdapterError> {
    let caps = SessionCapabilities::current();
    let route = capture_route(&caps, deadline).map_err(AdapterError::unsent)?;
    with_capturer(&caps, bus, &route, deadline, |cx| {
        capture_frame_with(cx, &route, window, deadline)
    })
    .map_err(AdapterError::unsent)
}

#[cfg(test)]
#[path = "screenshot_tests.rs"]
mod tests;
