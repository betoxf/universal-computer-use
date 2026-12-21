//! The one reducer that turns the session record into the `status` routes. It asks `route_for`
//! through the same entry points that decide delivery, so a status answer cannot differ from one.

use serde_json::{Value, json};

use super::session_capabilities::{DesktopTransport, SessionCapabilities};
use super::session_route::{Intent, Route, capture_route_with, input_route_with};
use super::session_services::Facts;
use crate::system::shell::extension::ExtensionState;

const HEADED_ONLY: &str = "headed_only";
const AVAILABLE: &str = "available";
const UNAVAILABLE: &str = "unavailable";

fn x11_native(caps: &SessionCapabilities) -> bool {
    matches!(caps.desktop(), DesktopTransport::X11Native(_))
}

pub(crate) fn x11_answers(
    caps: &SessionCapabilities,
    deadline: agent_desktop_core::Deadline,
) -> bool {
    if caps.x11_control().is_none() {
        return false;
    }
    caps.forget_x11_answer();
    caps.require_x11(deadline).is_ok()
}

pub(crate) fn display_name(caps: &SessionCapabilities, x11_answers: bool) -> &'static str {
    match caps.desktop() {
        DesktopTransport::Wayland(_) => "wayland",
        DesktopTransport::X11Native(_) if x11_answers => "x11",
        DesktopTransport::X11Native(_) | DesktopTransport::BusOnly(_) => "none",
    }
}

fn status_of(route: Option<Route>) -> &'static str {
    match route {
        Some(Route::Unavailable(_) | Route::Unknown) | None => UNAVAILABLE,
        Some(_) => HEADED_ONLY,
    }
}

fn route_status(
    caps: &SessionCapabilities,
    facts: &Facts,
    intent: Intent,
    x11_answers: bool,
) -> &'static str {
    if x11_native(caps) && !x11_answers {
        return UNAVAILABLE;
    }
    let route = match intent {
        Intent::Capture => capture_route_with(caps, facts).ok(),
        _ => input_route_with(caps, facts, intent).ok(),
    };
    status_of(route)
}

fn window_control_status(caps: &SessionCapabilities, x11_answers: bool) -> &'static str {
    match caps.x11_control() {
        Some(_) if x11_answers => AVAILABLE,
        _ => UNAVAILABLE,
    }
}

/// The `status` surface. `x11_answers` is true only after the bounded X
/// handshake and read (`require_x11`) succeeded; a listener row proves nothing.
/// `extension` is the GNOME Shell extension's state, reported on a Wayland
/// desktop only.
pub(crate) fn surface(
    caps: &SessionCapabilities,
    facts: &Facts,
    x11_answers: bool,
    extension: ExtensionState,
) -> Value {
    let of = |intent| route_status(caps, facts, intent, x11_answers);
    let mut surface = json!({
        "display": display_name(caps, x11_answers),
        "routes": {
            "pointer": of(Intent::Pointer),
            "shell_pointer": of(Intent::ShellPointer),
            "keyboard": of(Intent::Keyboard),
            "window_control": window_control_status(caps, x11_answers),
            "capture": of(Intent::Capture),
            "clipboard": of(Intent::Clipboard),
        },
    });
    if caps.wayland_desktop() {
        surface["shell_extension"] = json!(extension.as_str());
    }
    surface
}

#[cfg(test)]
#[path = "session_status_tests.rs"]
mod tests;
