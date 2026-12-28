//! The one chooser that turns the session's capabilities and an intent into a route.

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};

use super::display_error::{DisplayCause, display_cause_error};
use super::session_capabilities::{DesktopTransport, SessionCapabilities};
use super::session_services::{Facts, Service, ServiceFact};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Intent {
    Keyboard,
    Pointer,
    ShellPointer,
    Capture,
    Clipboard,
    CursorOverlay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    NoDisplay(DisplayCause),
    WaylandSession,
    ServiceAbsent,
    NoGrant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    X11(String),
    MutterRemoteDesktop,
    VirtualDevices,
    PortalEis,
    PortalScreenshot,
    WlScreenCopy,
    WlClipboardTool,
    WlDataControl,
    Unknown,
    Unavailable(Refusal),
}

impl Intent {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 6] = [
        Self::Keyboard,
        Self::Pointer,
        Self::ShellPointer,
        Self::Capture,
        Self::Clipboard,
        Self::CursorOverlay,
    ];
}

fn through(fact: ServiceFact, route: Route) -> Route {
    match fact {
        ServiceFact::Present => route,
        ServiceFact::Unread => Route::Unknown,
        ServiceFact::Absent => Route::Unavailable(Refusal::ServiceAbsent),
    }
}

fn portal(facts: &Facts) -> Route {
    match facts.portal_grant {
        ServiceFact::Present => Route::PortalEis,
        ServiceFact::Unread => Route::Unknown,
        ServiceFact::Absent => Route::Unavailable(Refusal::NoGrant),
    }
}

fn capture_route_from(facts: &Facts) -> Route {
    if facts.portal_screenshot == ServiceFact::Present {
        Route::PortalScreenshot
    } else if facts.native_capture == ServiceFact::Present {
        Route::WlScreenCopy
    } else if facts.portal_screenshot == ServiceFact::Unread
        || facts.native_capture == ServiceFact::Unread
    {
        Route::Unknown
    } else {
        Route::Unavailable(Refusal::ServiceAbsent)
    }
}

fn clipboard_route_from(facts: &Facts) -> Route {
    if facts.wl_clipboard_tools == ServiceFact::Present {
        Route::WlClipboardTool
    } else if facts.native_clipboard == ServiceFact::Present {
        Route::WlDataControl
    } else if facts.wl_clipboard_tools == ServiceFact::Unread
        || facts.native_clipboard == ServiceFact::Unread
    {
        Route::Unknown
    } else {
        Route::Unavailable(Refusal::ServiceAbsent)
    }
}

fn on_wayland(facts: &Facts, intent: Intent) -> Route {
    match intent {
        Intent::ShellPointer => match facts.remote_desktop {
            ServiceFact::Absent => portal(facts),
            fact => through(fact, Route::MutterRemoteDesktop),
        },
        Intent::Keyboard => match (facts.remote_desktop, facts.virtual_keyboard) {
            (ServiceFact::Absent, ServiceFact::Absent) => portal(facts),
            (ServiceFact::Absent, fact) => through(fact, Route::VirtualDevices),
            (fact, _) => through(fact, Route::MutterRemoteDesktop),
        },
        Intent::Pointer => match (
            facts.virtual_pointer,
            facts.remote_desktop,
            facts.portal_grant,
        ) {
            (ServiceFact::Present, _, _) => Route::VirtualDevices,
            (_, ServiceFact::Absent, ServiceFact::Present) => Route::PortalEis,
            (_, ServiceFact::Absent, ServiceFact::Absent) => Route::Unavailable(Refusal::NoGrant),
            (_, ServiceFact::Absent, ServiceFact::Unread) => Route::Unknown,
            _ => Route::Unavailable(Refusal::WaylandSession),
        },
        Intent::Capture => capture_route_from(facts),
        Intent::Clipboard => clipboard_route_from(facts),
        Intent::CursorOverlay => Route::Unavailable(Refusal::WaylandSession),
    }
}

/// Whether any Wayland input intent needs a portal grant if none is held.
pub(crate) fn portal_requirement(facts: &Facts) -> ServiceFact {
    let mut facts = *facts;
    facts.portal_grant = ServiceFact::Absent;
    let routes = [Intent::Keyboard, Intent::Pointer, Intent::ShellPointer]
        .map(|intent| on_wayland(&facts, intent));
    if routes.contains(&Route::Unavailable(Refusal::NoGrant)) {
        ServiceFact::Present
    } else if routes.contains(&Route::Unknown) {
        ServiceFact::Unread
    } else {
        ServiceFact::Absent
    }
}

pub(crate) fn route_for(caps: &SessionCapabilities, facts: &Facts, intent: Intent) -> Route {
    match caps.desktop() {
        DesktopTransport::X11Native(display) => Route::X11(display.clone()),
        DesktopTransport::Wayland(_) => on_wayland(facts, intent),
        DesktopTransport::BusOnly(cause) => Route::Unavailable(Refusal::NoDisplay(cause.clone())),
    }
}

pub(crate) fn refused_before_delivery(mut error: AdapterError) -> AdapterError {
    error.details.get_or_insert_with(|| serde_json::json!({}))["physical_delivery_started"] =
        false.into();
    error.with_disposition(DeliverySemantics::not_delivered())
}

fn refusal_error(intent: Intent, refusal: Refusal) -> AdapterError {
    refused_before_delivery(match refusal {
        Refusal::NoDisplay(cause) => display_cause_error(&cause),
        Refusal::WaylandSession => crate::system::focus::focus_cause::refusal(
            crate::system::focus::focus_cause::Cause::WaylandSession,
        ),
        Refusal::NoGrant => {
            crate::input::wayland::eis::no_grant("the session has no portal RemoteDesktop grant")
        }
        Refusal::ServiceAbsent => service_absent_error(intent),
    })
}

fn service_absent_error(intent: Intent) -> AdapterError {
    match intent {
        Intent::Capture => AdapterError::new(
            agent_desktop_core::ErrorCode::PlatformNotSupported,
            "No Wayland screenshot portal or compositor screen-copy protocol is available in this session",
        )
        .with_details(serde_json::json!({ "backend": "wayland_screen_copy" })),
        Intent::Clipboard => AdapterError::new(
            agent_desktop_core::ErrorCode::PlatformNotSupported,
            "No Wayland clipboard tool or compositor data-control protocol is available in this session",
        )
        .with_details(serde_json::json!({ "backend": "wayland_clipboard" })),
        _ => crate::input::wayland::desktop_error::unsupported_backend(
            "org.gnome.Mutter.RemoteDesktop has no owner on the session bus",
        )
        .with_details(serde_json::json!({ "backend": "org.gnome.Mutter.RemoteDesktop" })),
    }
}

fn unread_error() -> AdapterError {
    refused_before_delivery(
        AdapterError::timeout("The session bus did not say which input service answers")
            .with_suggestion("Retry once the session bus answers"),
    )
}

/// The route for input from facts already read. A refusal and an unread
/// service are errors that carry `physical_delivery_started: false`. A
/// Wayland pointer stays a route so each pointer caller words its own refusal.
pub(crate) fn input_route_with(
    caps: &SessionCapabilities,
    facts: &Facts,
    intent: Intent,
) -> Result<Route, AdapterError> {
    match route_for(caps, facts, intent) {
        Route::Unavailable(Refusal::WaylandSession) if intent == Intent::Pointer => {
            Ok(Route::Unavailable(Refusal::WaylandSession))
        }
        Route::Unavailable(refusal) => Err(refusal_error(intent, refusal)),
        Route::Unknown => Err(unread_error()),
        route => Ok(route),
    }
}

pub(super) fn services_read_for(intent: Intent) -> &'static [Service] {
    match intent {
        Intent::Keyboard | Intent::ShellPointer => &[Service::RemoteDesktop],
        Intent::Pointer => &[Service::RemoteDesktop, Service::VirtualPointer],
        Intent::Capture | Intent::Clipboard | Intent::CursorOverlay => &[],
    }
}

pub(super) fn read_input_facts(intent: Intent, read: &mut dyn FnMut(&[Service]) -> Facts) -> Facts {
    let mut facts = read(services_read_for(intent));
    if intent == Intent::Keyboard && facts.remote_desktop == ServiceFact::Absent {
        facts = read(&[Service::RemoteDesktop, Service::VirtualKeyboard]);
    }
    let compositor_carries = facts.remote_desktop == ServiceFact::Present
        || (intent == Intent::Keyboard && facts.virtual_keyboard == ServiceFact::Present)
        || (intent == Intent::Pointer && facts.virtual_pointer == ServiceFact::Present);
    if !compositor_carries {
        facts.portal_grant = read(&[Service::PortalGrant]).portal_grant;
    }
    facts
}

/// The service facts an input decision needs: only keyboard and pointer
/// input on a Wayland session read them. The portal grant is read only when
/// no compositor service carries the input.
pub(crate) fn input_facts(caps: &SessionCapabilities, intent: Intent, deadline: Deadline) -> Facts {
    match (caps.desktop(), intent) {
        (
            DesktopTransport::Wayland(_),
            Intent::Keyboard | Intent::ShellPointer | Intent::Pointer,
        ) => read_input_facts(intent, &mut |wanted| caps.facts_of(wanted, deadline)),
        _ => Facts::UNREAD,
    }
}

/// The route for input, from the facts the intent needs.
pub(crate) fn input_route(
    caps: &SessionCapabilities,
    intent: Intent,
    deadline: Deadline,
) -> Result<Route, AdapterError> {
    input_route_with(caps, &input_facts(caps, intent, deadline), intent)
}

/// The route for a capture, from the portal and native copy facts the
/// session reports.
pub(crate) fn capture_route(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<Route, AdapterError> {
    capture_route_with(caps, &capture_facts(caps, deadline))
}

/// The capture facts a Wayland session reads: a portal that can capture, and
/// the compositor's own copy protocol. Every other session reads none.
pub(crate) fn capture_facts(caps: &SessionCapabilities, deadline: Deadline) -> Facts {
    match caps.desktop() {
        DesktopTransport::Wayland(_) => caps.facts_of(
            &[Service::PortalScreenshot, Service::NativeCapture],
            deadline,
        ),
        _ => Facts::UNREAD,
    }
}

/// The capture route from facts already read: a portal known to be absent is
/// a refusal, and one not yet read still routes to the portal call.
pub(crate) fn capture_route_with(
    caps: &SessionCapabilities,
    facts: &Facts,
) -> Result<Route, AdapterError> {
    match route_for(caps, facts, Intent::Capture) {
        Route::Unknown => Ok(Route::PortalScreenshot),
        Route::Unavailable(refusal) => Err(refusal_error(Intent::Capture, refusal)),
        route => Ok(route),
    }
}

#[cfg(test)]
#[path = "session_route_tests.rs"]
mod tests;
