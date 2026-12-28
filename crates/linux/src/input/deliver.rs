//! The delivery decision of physical input: what a request asks for, which route
//! the session gives it, and the refusal when none does. `decide` is pure: it
//! reads nothing, so every record, fact and gesture is checked as a value.

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, DragParams, ErrorCode, InteractionLease,
    InteractionPolicy, MouseEvent, MouseEventKind, OperationReport, WindowInfo,
};

use serde_json::json;

use super::deliver_phase::{Lifecycle, Phase};
use super::keyboard::keysym_step::KeysymStep;
use super::mouse::drag_plan::plan_drag;
use super::mouse::pointer_report::with_event_count;
use super::plan::Plan;
use super::wayland::edge_stream::WaylandStream;
use super::wayland::sink::SinkKind;
use super::wayland::{edge_send, pointer_virtual};
use super::x11::receiver_read::window_focus_refusal;
use super::x11::{mouse_send, session};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{
    Intent, Refusal, Route, input_facts, input_route_with, refused_before_delivery,
};
use crate::system::display::session_services::Facts;
use crate::system::process::consent_surface::refuse_consent_surface_at;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub(crate) delivered_events: u32,
    /// A record of a dead call was found and its held input released before
    /// this call sent anything.
    pub(crate) emergency_release_posted: bool,
}

pub(crate) type Gate<'a> = &'a mut dyn FnMut() -> Result<(), AdapterError>;

/// Who must receive the input. The scope travels to the last gate.
#[derive(Debug, Clone)]
pub(crate) enum Scope {
    Seat,
    App,
    Window(WindowInfo),
}

/// What the input is. A pointer gesture names what its refusal calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Gesture {
    Keys,
    Pointer(&'static str),
    ShellClick,
    Standalone(&'static str),
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) gesture: Gesture,
    pub(crate) scope: Scope,
}

/// The route of a request, or the refusal that ends it before anything is sent.
#[derive(Debug)]
pub(crate) enum Decision {
    X11 { display: String },
    MutterRemoteDesktop,
    PortalEis,
    VirtualDevices,
    Refused(AdapterError),
}

/// The refusal of an edge that outlives one call. It is refused before any
/// session capability is read: holds need a daemon-owned transaction.
pub(crate) fn reject_standalone(what: &'static str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("Standalone {what} is unavailable in stateless mode"),
    )
    .with_details(json!({
        "raw_input_emitted": false,
        "requires_daemon_owned_transaction": true,
    }))
    .with_suggestion(
        "Use the atomic 'press', 'mouse-click' or 'drag'; spanning holds require a daemon-owned session that can release input after disconnect",
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

/// Accepts a request before any display lookup. A standalone edge never gets
/// past here.
pub(crate) fn request(request: &Request) -> Result<(), AdapterError> {
    match request.gesture {
        Gesture::Standalone(what) => Err(reject_standalone(what)),
        Gesture::Keys | Gesture::Pointer(_) | Gesture::ShellClick => Ok(()),
    }
}

fn intent_of(gesture: &Gesture) -> Option<Intent> {
    match gesture {
        Gesture::Keys => Some(Intent::Keyboard),
        Gesture::Pointer(_) => Some(Intent::Pointer),
        Gesture::ShellClick => Some(Intent::ShellPointer),
        Gesture::Standalone(_) => None,
    }
}

/// The refusal of a window-scoped press on a seat route: a seat route cannot
/// name the receiver, so the window never provably holds the focus.
pub(crate) fn window_not_active(window: &WindowInfo) -> AdapterError {
    window_focus_refusal(json!({ "window_id": window.id }))
}

/// The decision for a route already chosen. A refused route is a refusal; a
/// Wayland pointer is the one route every pointer caller words itself; a
/// seat route refuses a window scope.
pub(crate) fn decide_route(route: Result<Route, AdapterError>, request: &Request) -> Decision {
    let route = match route {
        Ok(route) => route,
        Err(error) => return Decision::Refused(error),
    };
    match (route, &request.gesture, &request.scope) {
        (_, Gesture::Standalone(what), _) => Decision::Refused(reject_standalone(what)),
        (Route::X11(display), _, _) => Decision::X11 { display },
        (
            Route::MutterRemoteDesktop | Route::VirtualDevices | Route::PortalEis,
            _,
            Scope::Window(window),
        ) => Decision::Refused(window_not_active(window)),
        (Route::MutterRemoteDesktop, _, _) => Decision::MutterRemoteDesktop,
        (Route::VirtualDevices, _, _) => Decision::VirtualDevices,
        (Route::PortalEis, _, _) => Decision::PortalEis,
        (Route::Unavailable(Refusal::WaylandSession), Gesture::Pointer(what), _) => {
            Decision::Refused(edge_send::pointer_refusal(what))
        }
        (route, _, _) => Decision::Refused(
            AdapterError::not_supported("physical input route")
                .with_details(json!({
                    "route": format!("{route:?}"),
                    "physical_delivery_started": false,
                }))
                .with_disposition(DeliverySemantics::not_delivered()),
        ),
    }
}

/// The one decision of physical input from the session record and the service
/// facts already read. Nothing is read here.
pub(crate) fn decide(caps: &SessionCapabilities, facts: &Facts, request: &Request) -> Decision {
    match intent_of(&request.gesture) {
        Some(intent) => decide_route(input_route_with(caps, facts, intent), request),
        None => decide_route(Ok(Route::Unknown), request),
    }
}

pub(crate) fn decided(
    caps: &SessionCapabilities,
    request: &Request,
    deadline: Deadline,
) -> Result<Decision, AdapterError> {
    self::request(request)?;
    let mut life = Lifecycle::at(Phase::Requested);
    life.step(Phase::Resolved)?;
    let facts = intent_of(&request.gesture)
        .map_or(Facts::UNREAD, |intent| input_facts(caps, intent, deadline));
    let decision = decide(caps, &facts, request);
    life.step(Phase::Planned)?;
    if matches!(decision, Decision::Refused(_)) {
        life.step(Phase::Refused)?;
    }
    Ok(decision)
}

pub(crate) fn send_plans(
    caps: &SessionCapabilities,
    plans: Vec<Plan>,
    gate: Gate<'_>,
    lease: &InteractionLease,
) -> Result<Delivery, AdapterError> {
    let request = Request {
        gesture: Gesture::Pointer("pointer_and_chord_input"),
        scope: Scope::Seat,
    };
    let delivery = match decided(caps, &request, lease.deadline())? {
        Decision::X11 { display } => session::run(&display, plans, gate, lease),
        Decision::MutterRemoteDesktop | Decision::VirtualDevices | Decision::PortalEis => {
            Err(edge_send::pointer_refusal("pointer_and_chord_input"))
        }
        Decision::Refused(error) => Err(error),
    };
    crate::system::window::surface_share::forget_shared();
    delivery
}

pub(crate) fn send_keysyms(
    caps: &SessionCapabilities,
    chunks: &[Vec<KeysymStep>],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    let request = Request {
        gesture: Gesture::Keys,
        scope: Scope::Seat,
    };
    match decided(caps, &request, deadline)? {
        Decision::X11 { .. } => Err(AdapterError::not_supported("x11_keysym_input")),
        Decision::MutterRemoteDesktop => edge_send::send_chunks(chunks, gate, deadline),
        Decision::VirtualDevices => {
            edge_send::send_chunks_via(SinkKind::VirtualDevices, chunks, gate, deadline)
        }
        Decision::PortalEis => {
            edge_send::send_chunks_via(SinkKind::PortalEis, chunks, gate, deadline)
        }
        Decision::Refused(error) => Err(error),
    }
}

/// Opens a persistent Wayland keyboard stream for echo-paced typing over the
/// compositor route chosen for this session.
pub(crate) fn open_keysym_stream(
    caps: &SessionCapabilities,
    upfront: &[KeysymStep],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<WaylandStream, AdapterError> {
    let request = Request {
        gesture: Gesture::Keys,
        scope: Scope::Seat,
    };
    match decided(caps, &request, deadline)? {
        Decision::X11 { .. } => Err(AdapterError::not_supported("x11_keysym_input")),
        Decision::MutterRemoteDesktop => {
            WaylandStream::open(SinkKind::RemoteDesktop, upfront, gate, deadline)
        }
        Decision::VirtualDevices => {
            WaylandStream::open(SinkKind::VirtualDevices, upfront, gate, deadline)
        }
        Decision::PortalEis => WaylandStream::open(SinkKind::PortalEis, upfront, gate, deadline),
        Decision::Refused(error) => Err(error),
    }
}

pub(crate) fn mouse_event(
    caps: &SessionCapabilities,
    event: &MouseEvent,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    event.point.validate()?;
    let event = MouseEvent {
        point: event.point.clone().pixel(),
        ..event.clone()
    };
    let gesture = match &event.kind {
        MouseEventKind::Down => Gesture::Standalone("mouse_event down"),
        MouseEventKind::Up => Gesture::Standalone("mouse_event up"),
        _ => Gesture::Pointer("mouse_event"),
    };
    let request = Request {
        gesture,
        scope: Scope::Seat,
    };
    if matches!(request.gesture, Gesture::Pointer(_))
        && let Some(kind) = pointer_virtual::selected(caps, lease.deadline())
    {
        refuse_consent_surface_at(caps, &[&event.point], lease.deadline())?;
        return pointer_virtual::mouse_event(caps, kind, &event, lease);
    }
    let decision = decided(caps, &request, lease.deadline())?;
    if let Decision::Refused(error) = decision {
        return Err(error);
    }
    refuse_consent_surface_at(caps, &[&event.point], lease.deadline())?;
    match decision {
        Decision::X11 { display } => {
            let plans = mouse_send::plans_for(&display, &event, lease)?;
            let delivery = session::run(
                &display,
                plans,
                &mut || refuse_consent_surface_at(caps, &[&event.point], lease.deadline()),
                lease,
            )?;
            Ok(with_event_count(
                OperationReport::pointer_dispatched(&event, false),
                &delivery,
            ))
        }
        Decision::MutterRemoteDesktop | Decision::VirtualDevices | Decision::PortalEis => {
            Err(edge_send::pointer_refusal("mouse_event"))
        }
        Decision::Refused(error) => Err(error),
    }
}

pub(crate) fn drag(
    caps: &SessionCapabilities,
    params: &DragParams,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    let deadline = lease.deadline();
    params.from.validate()?;
    params.to.validate()?;
    let params = DragParams {
        from: params.from.clone().pixel(),
        to: params.to.clone().pixel(),
        ..params.clone()
    };
    let request = Request {
        gesture: Gesture::Pointer("drag"),
        scope: Scope::Seat,
    };
    if let Some(kind) = pointer_virtual::selected(caps, deadline) {
        refuse_consent_surface_at(caps, &[&params.from, &params.to], deadline)?;
        return pointer_virtual::drag(caps, kind, &params, lease);
    }
    let decision = decided(caps, &request, deadline)?;
    if let Decision::Refused(error) = decision {
        return Err(error);
    }
    refuse_consent_surface_at(caps, &[&params.from, &params.to], deadline)?;
    match decision {
        Decision::X11 { display } => {
            let plan = plan_drag(&params, deadline)?;
            let delivery = session::run(
                &display,
                vec![plan],
                &mut || refuse_consent_surface_at(caps, &[&params.from, &params.to], deadline),
                lease,
            )?;
            Ok(with_event_count(
                OperationReport::drag_dispatched(&params),
                &delivery,
            ))
        }
        Decision::MutterRemoteDesktop | Decision::VirtualDevices | Decision::PortalEis => {
            Err(edge_send::pointer_refusal("drag"))
        }
        Decision::Refused(error) => Err(error),
    }
}

pub(crate) fn ensure_budget(deadline: Deadline) -> Result<(), AdapterError> {
    deadline.ensure_remaining().map_err(refused_before_delivery)
}

pub(crate) fn ensure_keyboard_policy(policy: InteractionPolicy) -> Result<(), AdapterError> {
    policy.require(
        agent_desktop_core::Effect::FocusSteal,
        "Physical keyboard fallback",
    )
}

pub(crate) fn ensure_headed_click_policy(policy: InteractionPolicy) -> Result<(), AdapterError> {
    policy.require(
        agent_desktop_core::Effect::FocusSteal,
        "Physical pointer input",
    )?;
    policy.require(
        agent_desktop_core::Effect::CursorMove,
        "Physical pointer input",
    )
}

#[cfg(test)]
#[path = "deliver_standalone_tests.rs"]
mod standalone_tests;

#[cfg(test)]
#[path = "deliver_decide_tests.rs"]
mod decide_tests;
