use crate::system::process::process_instance::same_run;
use agent_desktop_core::{
    ActionResult, AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionLease,
    InteractionPolicy, KeyCombo, ProcessIdentity, WindowInfo,
};
use serde_json::json;

use super::active_proof;
use super::focus_cause::headless_press_refusal;
use crate::input::deliver::{Decision, Gesture, Request, Scope, decide_route, window_not_active};
use crate::input::physical::target_keyboard::{Chord, press_for_process};
use crate::input::physical::target_world::LiveWorld;
use crate::system::display::display_error::display_cause_error;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Intent, Route};
use crate::system::process::consent_surface::{
    refuse_consent_surface, refuse_focused_consent_surface,
};
use crate::system::process::process_lookup::Lookup;
use crate::system::window::window_ops::{require_complete_frames, windows_of_process};
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{ClientList, DisplayReader, X11Read};
use crate::system::{
    SharedBus, listed_app_name,
    process::{proc_stat, process_facts},
};

/// What the key gate reads about the desktop: the frame that holds the
/// focus and the process that owns the display's active window.
struct KeyTxn<'a> {
    bus: &'a SharedBus,
}

impl KeyTxn<'_> {
    fn focused_window(
        &self,
        pid: u32,
        deadline: Deadline,
    ) -> Result<Option<WindowInfo>, AdapterError> {
        let (windows, read) =
            windows_of_process(self.bus, &SessionCapabilities::current(), pid, deadline)?;
        let focused = windows.into_iter().find(|window| window.state.is_focused);
        if focused.is_none() {
            require_complete_frames(read)?;
        }
        Ok(focused)
    }

    fn active_client_pid(&self, deadline: Deadline) -> Option<u32> {
        let caps = SessionCapabilities::current();
        let X11Read::Ready(ClientList { active, clients }) =
            DisplayReader::new(&caps).clients_within(deadline)
        else {
            return None;
        };
        let active = active?;
        clients
            .iter()
            .find(|client| client.id == active)
            .and_then(|client| client.pid)
    }
}

fn process_gone(process: &ProcessIdentity) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Target process instance is no longer running",
    )
    .with_details(json!({
        "pid": process.pid,
        "process_instance": process.instance,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn process_verdict(
    lookup: Lookup,
    stopped: bool,
    process: &ProcessIdentity,
) -> Result<(), AdapterError> {
    match lookup {
        Lookup::Found(facts) if !same_run(&facts.instance, &process.instance) => {
            Err(process_gone(process))
        }
        Lookup::Gone => Err(process_gone(process)),
        Lookup::Found(facts) if stopped => {
            Err(AdapterError::app_unresponsive(&listed_app_name(&facts))
                .with_disposition(DeliverySemantics::not_delivered()))
        }
        Lookup::Found(_) | Lookup::Unreadable => Ok(()),
    }
}

fn require_process(process: &ProcessIdentity) -> Result<(), AdapterError> {
    let pid = process.pid.get();
    process_verdict(
        process_facts::lookup(pid),
        proc_stat::is_stopped(pid),
        process,
    )
}

fn not_active(process: &ProcessIdentity, cause: &'static str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The target application does not own the active window, so no key was sent",
    )
    .with_details(json!({
        "check": "window_active",
        "cause": cause,
        "pid": process.pid,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn inactive(process: &ProcessIdentity, window: Option<&WindowInfo>) -> AdapterError {
    match window {
        Some(window) => window_not_active(window),
        None => not_active(process, "display_active_window"),
    }
}

/// Whether the display's active window is the process's. Only an X11 route has
/// the display's answer; a session that cannot activate a window answers
/// through the compositor's own record instead, which the gate asks separately.
pub(super) fn display_active(route: &Route, active_pid: Option<u32>, pid: u32) -> bool {
    !matches!(route, Route::X11(_)) || active_pid == Some(pid)
}

/// The focus the accessibility bus reports against the target: the exact
/// window when one is named, else any frame of the process.
pub(super) fn focus_verdict(
    focused: Result<Option<WindowInfo>, AdapterError>,
    process: &ProcessIdentity,
    window: Option<&WindowInfo>,
) -> Result<(), AdapterError> {
    if let Some(window) = window {
        return if focused.ok().flatten().is_some_and(|focused| {
            focused.id == window.id
                && focused.pid == process.pid
                && focused.process_instance.as_deref() == Some(process.instance.as_str())
        }) {
            Ok(())
        } else {
            Err(window_not_active(window))
        };
    }
    match focused? {
        Some(focused) if focused.pid == process.pid => Ok(()),
        Some(_) => Err(not_active(process, "other_application")),
        None => Err(not_active(process, "frame_not_active")),
    }
}

/// Requires display and accessibility focus proof before delivering a key.
/// Non-X11 routes also require compositor proof of the target window.
fn require_active(
    keys: &KeyTxn,
    route: &Route,
    process: &ProcessIdentity,
    window: Option<&WindowInfo>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let pid = process.pid.get();
    let x11 = matches!(route, Route::X11(_));
    let active = x11.then(|| keys.active_client_pid(deadline)).flatten();
    if !display_active(route, active, pid) {
        return Err(inactive(process, window));
    }
    let focused = keys.focused_window(pid, deadline);
    let target = window
        .cloned()
        .or_else(|| focused.as_ref().ok().and_then(Clone::clone));
    focus_verdict(focused, process, window)?;
    if x11 {
        return Ok(());
    }
    let target = target.ok_or_else(|| inactive(process, window))?;
    active_proof::prove_window(keys.bus, &SessionCapabilities::current(), &target, deadline)
}

fn window_identity_missing() -> AdapterError {
    AdapterError::stale_ref_because("The named window has no process identity, so no key was sent")
        .with_suggestion("Run 'list-windows' again and use the window's current id")
}

pub(super) fn after_delivery(
    gone: Result<(), AdapterError>,
    process: &ProcessIdentity,
    result: ActionResult,
) -> Result<ActionResult, AdapterError> {
    gone.map_err(|error| {
        error
            .with_details(json!({
                "pid": process.pid,
                "process_instance": process.instance,
                "physical_delivery_started": true,
            }))
            .with_disposition(DeliverySemantics::delivered_unverified())
    })?;
    Ok(result)
}

/// The window a press names and the X client that receives its keys.
struct WindowTarget<'a> {
    window: &'a WindowInfo,
    receiver: Option<u32>,
}

struct Gates<'a> {
    check: &'a dyn Fn(&Route) -> Result<(), AdapterError>,
    settled: &'a dyn Fn() -> Result<(), AdapterError>,
}

/// One chord for one process, run through its gates.
struct Press<'a> {
    physical: &'a LiveWorld<'a>,
    process: &'a ProcessIdentity,
    window: Option<WindowTarget<'a>>,
    combo: &'a KeyCombo,
    policy: InteractionPolicy,
    deadline: Deadline,
    gates: Gates<'a>,
}

fn press_in(request: Press<'_>) -> Result<ActionResult, AdapterError> {
    let Press {
        physical,
        process,
        window,
        combo,
        policy,
        deadline,
        gates,
    } = request;
    let Gates { check, settled } = gates;
    let scope = window
        .as_ref()
        .map_or(Scope::App, |target| Scope::Window(target.window.clone()));
    let decision = decide_route(
        physical.route(Intent::Keyboard, deadline),
        &Request {
            gesture: Gesture::Keys,
            scope,
        },
    );
    let route = match decision {
        Decision::X11 { display } => Route::X11(display),
        Decision::MutterRemoteDesktop => Route::MutterRemoteDesktop,
        Decision::VirtualDevices => Route::VirtualDevices,
        Decision::PortalEis => Route::PortalEis,
        Decision::Refused(error) => return Err(error),
    };
    physical.held_input_recordable(&route)?;
    let mut gate = || check(&route);
    let chord = Chord {
        combo,
        receiver: window.and_then(|target| target.receiver),
    };
    let result = press_for_process(physical, &chord, policy, &mut gate, deadline)?;
    after_delivery(settled(), process, result)
}

pub(super) fn require_display(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    match caps.desktop() {
        DesktopTransport::X11Native(_) => caps.require_x11(deadline).map(|_| ()),
        DesktopTransport::Wayland(_) => Ok(()),
        DesktopTransport::BusOnly(cause) => Err(display_cause_error(cause)),
    }
}

/// A headless Wayland press cannot activate a window and is refused before the
/// accessibility tree is read. A headed press still requires compositor focus proof.
fn press_display(
    caps: &SessionCapabilities,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    require_display(caps, deadline)
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    if caps.wayland_desktop() && !policy.is_headed() {
        return Err(headless_press_refusal());
    }
    Ok(())
}

/// A scoped press for one application.
pub(crate) fn press_key_for_app(
    bus: &SharedBus,
    process: ProcessIdentity,
    combo: &KeyCombo,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let caps = SessionCapabilities::current();
    press_display(&caps, policy, lease.deadline())?;
    let keys = KeyTxn { bus };
    let deadline = lease.deadline();
    refuse_consent_surface(process.pid.get(), deadline)?;
    let focus = caps.clone();
    press_in(Press {
        physical: &LiveWorld::with_caps(bus, lease, caps),
        process: &process,
        window: None,
        combo,
        policy,
        deadline,
        gates: Gates {
            check: &|route| {
                require_process(&process)?;
                refuse_focused_consent_surface(&focus, deadline)?;
                require_active(&keys, route, &process, None, deadline)
            },
            settled: &|| require_process(&process),
        },
    })
}

/// The one X client the window is, when the session is X11: the focus gate
/// checks the keys go there. Another session has no client to name.
fn window_client(
    bus: &SharedBus,
    caps: &std::sync::Arc<SessionCapabilities>,
    window: &WindowInfo,
    deadline: Deadline,
) -> Result<Option<u32>, AdapterError> {
    if !matches!(caps.desktop(), DesktopTransport::X11Native(_)) {
        return Ok(None);
    }
    let (_, state) = crate::system::capture::window_xid::read_window(bus, caps, window, deadline)?;
    crate::system::capture::window_xid::xid_or_error(state.correlation).map(Some)
}

pub(crate) fn press_key_for_window(
    bus: &SharedBus,
    window: &WindowInfo,
    combo: &KeyCombo,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let caps = SessionCapabilities::current();
    press_display(&caps, policy, lease.deadline())?;
    let instance = window
        .process_instance
        .as_deref()
        .filter(|instance| !instance.is_empty())
        .ok_or_else(window_identity_missing)?;
    let keys = KeyTxn { bus };
    let deadline = lease.deadline();
    let process = ProcessIdentity::new(window.pid, instance);
    refuse_consent_surface(window.pid.get(), deadline)?;
    let receiver = window_client(bus, &caps, window, deadline)?;
    let focus = caps.clone();
    press_in(Press {
        physical: &LiveWorld::with_caps(bus, lease, caps),
        process: &process,
        window: Some(WindowTarget { window, receiver }),
        combo,
        policy,
        deadline,
        gates: Gates {
            check: &|route| {
                require_process(&process)?;
                refuse_focused_consent_surface(&focus, deadline)?;
                require_active(&keys, route, &process, Some(window), deadline)
            },
            settled: &|| require_process(&process),
        },
    })
}

#[cfg(test)]
#[path = "key_dispatch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "key_dispatch_seam_tests.rs"]
mod seam_tests;
