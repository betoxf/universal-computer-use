use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode, PermissionReport, PermissionState};

pub(crate) mod consent_helper;
pub(crate) mod consent_record;
pub(crate) mod grant_token;

use crate::system::SharedBus;
use crate::system::bus::probe_registry;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{Route, capture_route};
use crate::system::display::session_services::{Facts, Service};
use crate::system::x11::capture::grab::{DisplayGrabber, GrabError};

const CAPTURE_PROBE_SLICE: Duration = Duration::from_millis(1_000);

pub(crate) fn report(
    bus: &SharedBus,
    deadline: Deadline,
) -> Result<PermissionReport, AdapterError> {
    crate::input::held_sweep::sweep(deadline);
    let caps = SessionCapabilities::current();
    let probe_deadline = deadline.capped(CAPTURE_PROBE_SLICE);
    let capture = capture_availability(probe_capture(
        &capture_route(&caps, probe_deadline),
        &DisplayGrabber::new(&caps),
        probe_deadline,
    ));
    let mut report = report_from_probe(probe_accessibility(bus, deadline), capture)?;
    report.automation = automation(&caps, deadline);
    deadline.ensure_remaining()?;
    Ok(report)
}

/// The state of the portal grant: it is read only on a Wayland desktop, and it
/// matters only where no compositor service carries the input.
fn automation(caps: &SessionCapabilities, deadline: Deadline) -> PermissionState {
    if !caps.wayland_desktop() {
        return PermissionState::NotRequired;
    }
    let facts = grant_facts(caps, deadline);
    let dir = grant_token::token_dir();
    let pending = dir
        .as_deref()
        .is_some_and(|dir| consent_record::pending_alive(dir, consent_record::now_ms()));
    let last = dir.as_deref().and_then(consent_record::read_result);
    consent_record::automation_state(&facts, pending, last)
}

fn grant_facts(caps: &SessionCapabilities, deadline: Deadline) -> Facts {
    caps.facts_of(
        &[
            Service::RemoteDesktop,
            Service::VirtualKeyboard,
            Service::VirtualPointer,
            Service::PortalGrant,
        ],
        deadline,
    )
}

/// Starts the portal consent request where a Wayland session needs a grant.
pub(crate) fn request_grant(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if !caps.wayland_desktop() {
        return Ok(());
    }
    consent_helper::request_with(
        &grant_facts(caps, deadline),
        grant_token::token_dir().as_deref(),
        consent_helper::start,
    )
}

/// Whether the accessibility registry answers on the session bus, which is
/// what every snapshot surface reads through.
pub(crate) fn accessibility_answers(bus: &SharedBus, deadline: Deadline) -> bool {
    probe_accessibility(bus, deadline).is_ok()
}

fn probe_accessibility(bus: &SharedBus, deadline: Deadline) -> Result<(), AdapterError> {
    bus.probe(deadline)
        .and_then(|connection| probe_registry(bus, &connection, deadline))
}

/// Whether the session's capture route answered. Only an X11 display that
/// answers inside the deadline is `Reachable`; every other case, Wayland
/// included, is `Unknown` because nothing was learned about the route.
pub(crate) enum CaptureAvailability {
    Reachable,
    Unknown,
}

/// Probes the X11 display with one bounded request, and only for an X11
/// route: a Wayland session, a missing display and a display that does not
/// answer all learn nothing, and no portal is called.
pub(crate) fn probe_capture(
    route: &Result<Route, AdapterError>,
    grabber: &DisplayGrabber,
    deadline: Deadline,
) -> Option<Result<bool, GrabError>> {
    matches!(route, Ok(Route::X11(_))).then(|| grabber.compositing(deadline))
}

/// Whether the session's capture route answered. Only an X11 display that
/// answers inside the deadline is `Reachable`.
pub(crate) fn capture_availability(probed: Option<Result<bool, GrabError>>) -> CaptureAvailability {
    match probed {
        Some(Ok(_)) => CaptureAvailability::Reachable,
        _ => CaptureAvailability::Unknown,
    }
}

/// An unreachable bus is the accessibility permission being unavailable, so it
/// is reported as `Denied` with the cause-specific recovery step. A timeout or
/// an unexpected bus error stays an error: nothing was learned about the bus.
pub(crate) fn report_from_probe(
    probed: Result<(), AdapterError>,
    capture: CaptureAvailability,
) -> Result<PermissionReport, AdapterError> {
    let accessibility = match probed {
        Ok(()) => PermissionState::Granted,
        Err(error) if error.code == ErrorCode::PlatformNotSupported => PermissionState::Denied {
            suggestion: error
                .suggestion
                .unwrap_or_else(|| "Start the AT-SPI accessibility bus and retry".into()),
        },
        Err(error) => return Err(error),
    };
    Ok(PermissionReport {
        accessibility,
        screen_recording: match capture {
            CaptureAvailability::Reachable => PermissionState::NotRequired,
            CaptureAvailability::Unknown => PermissionState::Unknown,
        },
        automation: PermissionState::NotRequired,
    })
}

#[cfg(test)]
#[path = "permissions_tests.rs"]
mod tests;
