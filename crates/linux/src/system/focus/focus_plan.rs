//! The decisions of `focus_window::run` over values: each takes what the
//! transaction just read and returns what to do next, so every branch is
//! checked without a desktop and the transaction is checked on a real one.

use std::time::Duration;

use agent_desktop_core::{AdapterError, DeliverySemantics, WindowInfo};

use super::focus_cause::{Cause, modal_after_write, refusal};
use super::focus_client_view::ClientView;
use super::focus_frame_view::FrameView;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::process::process_lookup::Lookup;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::surface_state::{Owner, SurfaceState};
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::DesktopPlacement;
use crate::system::x11::stacking::types::StackingSnapshot;
use crate::system::x11::{ClientList, X11Read};

fn owner_changed() -> AdapterError {
    AdapterError::stale_ref_because(
        "The activation target's window owner or process instance changed or could not be verified",
    )
}

pub(super) fn process_verdict(lookup: Lookup, win: &WindowInfo) -> Result<(), AdapterError> {
    match lookup {
        Lookup::Found(facts) if win.process_instance.as_deref() != Some(&facts.instance) => Err(
            AdapterError::stale_ref_because("The window belongs to a different process instance"),
        ),
        Lookup::Gone => Err(AdapterError::stale_ref_because(
            "The window's process has exited",
        )),
        Lookup::Found(_) | Lookup::Unreadable => Ok(()),
    }
}

pub(super) fn gate_of(desktop: &DesktopTransport) -> Result<(), AdapterError> {
    match desktop {
        DesktopTransport::X11Native(_) => Ok(()),
        DesktopTransport::Wayland(_) => Err(refusal(Cause::WaylandSession)),
        DesktopTransport::BusOnly(_) => Err(refusal(Cause::NoDisplay)),
    }
}

pub(super) fn active_of(clients: X11Read<ClientList>) -> Result<Option<u32>, AdapterError> {
    match clients {
        X11Read::Ready(ClientList { active, .. }) => Ok(active),
        X11Read::NoManager => Err(refusal(Cause::NoWindowManager)),
        X11Read::Unavailable | X11Read::NotX11 => Err(refusal(Cause::X11Unavailable)),
    }
}

fn client_of(state: &SurfaceState) -> Result<u32, Cause> {
    match &state.correlation {
        X11Read::Ready(NativeCorrelation::UniqueBijection(client)) => Ok(*client),
        X11Read::Ready(NativeCorrelation::Ambiguous(_)) => Err(Cause::AmbiguousWindow),
        X11Read::Ready(NativeCorrelation::Incomplete) => Err(Cause::WindowNotMapped),
        X11Read::NoManager => Err(Cause::NoWindowManager),
        X11Read::Unavailable | X11Read::NotX11 => Err(Cause::X11Unavailable),
    }
}

/// The decision before the first write: the read must name one client and
/// prove the stored owner. A proven owner change ends the ref first; a read
/// that failed keeps its own cause; an owner the read cannot prove authorizes
/// no write, since the desktop switch carries no owner check of its own.
pub(super) fn first_client(state: &SurfaceState) -> Result<u32, AdapterError> {
    if matches!(state.owner, Owner::Replaced | Owner::Gone) {
        return Err(owner_changed());
    }
    let client = client_of(state).map_err(refusal)?;
    match state.owner {
        Owner::Same(_) => Ok(client),
        _ => Err(owner_changed()),
    }
}

/// The decision before every write after the first: a surface read taken
/// after the previous write must still show the stored owner and the one
/// client the first read named.
pub(super) fn authorize(state: &SurfaceState, client: u32) -> Result<(), AdapterError> {
    if first_client(state)? == client {
        Ok(())
    } else {
        Err(owner_changed())
    }
}

pub(super) fn lift_cause(frame: &FrameView, view: &ClientView) -> Option<Cause> {
    (frame.minimized == Some(true))
        .then_some(Cause::WindowMinimized)
        .or_else(|| view.hidden.then_some(Cause::WindowHidden))
}

pub(super) fn view_of(snapshot: &StackingSnapshot, client: u32) -> Result<ClientView, Cause> {
    let window = snapshot
        .stack
        .iter()
        .find(|window| window.id == client)
        .ok_or(Cause::ManagerEvidenceMissing)?;
    let other_desktop = match (window.desktop, snapshot.current_desktop) {
        (DesktopPlacement::On(desktop), Some(current)) if desktop != current => Some(desktop),
        _ => None,
    };
    if other_desktop.is_none() && !window.flags.hidden && !window.flags.mapped {
        return Err(Cause::WindowNotMapped);
    }
    Ok(ClientView {
        hidden: window.flags.hidden && other_desktop.is_none(),
        other_desktop,
    })
}

/// Whether the window can already be active with no write: no desktop
/// switch, no lift, and the display server names it. The frame's own report
/// is the second half of the proof.
pub(super) fn may_be_active(
    view: &ClientView,
    frame: &FrameView,
    active: Option<u32>,
    client: u32,
) -> bool {
    view.other_desktop.is_none() && lift_cause(frame, view).is_none() && active == Some(client)
}

pub(super) fn frame_reports_active(frame: Option<&FrameView>) -> bool {
    frame.and_then(|frame| frame.active) == Some(true)
}

/// A dialog that its toolkit marks modal or presents as a dialog frame and
/// never reports active has no frame measure to give; for it the display
/// server naming the window active and the input focus lying in it are the
/// evidence.
pub(super) fn silent_dialog(frame: Option<&FrameView>) -> bool {
    frame.is_some_and(|frame| {
        (frame.modal == Some(true) || frame.dialog) && frame.active != Some(true)
    })
}

pub(super) fn timeout_cause(before: Option<u32>, after: Option<u32>, client: u32) -> Cause {
    match (before, after) {
        (_, Some(now)) if now == client => Cause::FrameNotActive,
        (None, None) => Cause::ActivationNotGranted,
        _ => Cause::ActivationRefused,
    }
}

pub(super) struct Poll {
    pub(super) active: Option<u32>,
    pub(super) client: u32,
    pub(super) done: bool,
    pub(super) looked: bool,
    pub(super) deadline_expired: bool,
    pub(super) frame_deadline_expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    Done,
    TimedOut,
    Hold { frame_phase: bool },
}

/// One turn of the wait for focus. With a first look, a request the manager
/// has not acted on by then, the display server still naming another window,
/// ends the wait early: a granted request shows within tens of milliseconds,
/// so the wait that follows is spent on the resend and not on a request nobody
/// is acting on. A window the manager already names gets the longer frame
/// deadline to report itself active.
pub(super) fn wait_step(poll: &Poll) -> Wait {
    if poll.done {
        return Wait::Done;
    }
    let on_client = poll.active == Some(poll.client);
    let unanswered = !on_client && poll.looked;
    let waiting_for_the_frame = on_client && !poll.frame_deadline_expired;
    if (poll.deadline_expired || unanswered) && !waiting_for_the_frame {
        Wait::TimedOut
    } else {
        Wait::Hold {
            frame_phase: on_client,
        }
    }
}

pub(super) fn looked(first_look: Option<Duration>, elapsed: Duration) -> bool {
    first_look.is_some_and(|look| elapsed >= look)
}

pub(super) fn send_failure(error: ControlError) -> AdapterError {
    match error {
        ControlError::StaleWindow => owner_changed(),
        ControlError::SendFailed => {
            refusal(Cause::ActivationNotSent).with_disposition(DeliverySemantics::uncertain())
        }
        _ => refusal(Cause::ActivationNotSent),
    }
}

/// The refusal of a wait that ended without the window active. A modal
/// dialog that took the focus is named; an open overview is the cause when
/// the manager grants nothing; the request went out, so it is never
/// not_delivered.
pub(super) fn failed_wait(cause: Cause, modal: Option<String>, overview: bool) -> AdapterError {
    match modal {
        Some(dialog) => modal_after_write(&dialog),
        None => refusal(if overview { Cause::OverviewOpen } else { cause })
            .with_disposition(DeliverySemantics::delivered_unverified()),
    }
}

pub(super) fn was_ignored(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details["cause"].as_str())
        .is_some_and(|cause| {
            cause == Cause::ActivationNotGranted.as_str()
                || cause == Cause::ActivationRefused.as_str()
        })
}

/// The disposition of an error raised after the first write: the write's own
/// delivery, unless the error is a first-write refusal.
pub(super) fn stamped(error: AdapterError, prior: DeliverySemantics) -> AdapterError {
    if prior == DeliverySemantics::not_delivered() {
        error
    } else {
        error.with_disposition(prior)
    }
}

#[cfg(test)]
#[path = "focus_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "focus_wait_tests.rs"]
mod wait_tests;
