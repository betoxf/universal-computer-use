use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, InteractionLease, WindowInfo};

use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::menu::overview::overview_open;
use crate::system::process::{proc_stat, process_facts};
use crate::system::window::window_op::window_op_verdict::POLL;
use crate::system::x11::control::activate::ACTIVATION_GRACE;
use crate::system::{SharedBus, bus::window_id, shell};

use super::active_proof;
use super::focus_cause::{Cause, lift_refusal, modal_refusal, refusal, wayland_refusal};
use super::focus_plan::{
    Poll, Wait, active_of, authorize, failed_wait, first_client, frame_reports_active, gate_of,
    lift_cause, looked, may_be_active, process_verdict, send_failure, silent_dialog, stamped,
    timeout_cause, view_of, wait_step, was_ignored,
};
use super::focus_txn::FocusTxn;
use super::key_dispatch;
use super::restore_minimized::Lifted;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::window::wayland_toplevels::{activated_for, hint_for};
use crate::system::x11::X11Read;

const FIRST_LOOK: Duration = Duration::from_millis(100);

/// How long a frame gets to report itself active once the window manager
/// already names it. Chromium and Electron report it after their own focus
/// event, which took 1.8 s on an idle box and more on a loaded one.
const FRAME_REPORT_GRACE: Duration = Duration::from_millis(6_000);

/// Whether `run` sent the window manager an activation request. `Quiet`
/// covers every success that sent nothing: a window already active by both
/// measures, an open menu holding the grab, or a shell surface that takes
/// no activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system) enum Activation {
    Sent,
    Quiet,
}

impl Activation {
    pub(in crate::system) const fn dispatched(self) -> bool {
        matches!(self, Self::Sent)
    }
}

/// Whether the window is active by both measures: the display server names
/// it and its own frame, an application-owned popup or an open menu agrees,
/// or it is a dialog that never reports and holds the input focus.
fn is_active(txn: &FocusTxn, client: u32) -> (Option<u32>, bool) {
    let active = txn.active();
    if active != Some(client) {
        return (active, false);
    }
    let frame = txn.frame().ok();
    let done = frame_reports_active(frame.as_ref())
        || txn.app_frame_active()
        || txn.menu_open()
        || (silent_dialog(frame.as_ref()) && txn.input_focus_in(client));
    (active, done)
}

fn wait_for_focus(
    txn: &FocusTxn,
    client: u32,
    before: Option<u32>,
    (deadline, frame_deadline): (Deadline, Deadline),
    first_look: Option<Duration>,
) -> Result<(), Cause> {
    let started = Instant::now();
    loop {
        let (active, done) = is_active(txn, client);
        let poll = Poll {
            active,
            client,
            done,
            looked: looked(first_look, started.elapsed()),
            deadline_expired: deadline.is_expired(),
            frame_deadline_expired: frame_deadline.is_expired(),
        };
        match wait_step(&poll) {
            Wait::Done => return Ok(()),
            Wait::TimedOut => return Err(timeout_cause(before, active, client)),
            Wait::Hold { frame_phase } => {
                let phase = if frame_phase {
                    frame_deadline
                } else {
                    deadline
                };
                txn.wait_for_change(phase.capped(POLL));
            }
        }
    }
}

fn ask_and_wait(
    txn: &FocusTxn,
    client: u32,
    before: Option<u32>,
    deadline: Deadline,
    untimed: bool,
) -> Result<Activation, AdapterError> {
    txn.arm_wake();
    let sent = if untimed {
        txn.send_untimed(client)
    } else {
        txn.send(client)
    };
    sent.map_err(send_failure)?;
    let first_look = (!untimed).then_some(FIRST_LOOK);
    let deadlines = (
        deadline.capped(ACTIVATION_GRACE),
        deadline.capped(FRAME_REPORT_GRACE),
    );
    match wait_for_focus(txn, client, before, deadlines, first_look) {
        Ok(()) => Ok(Activation::Sent),
        Err(cause) => Err(failed_wait(
            cause,
            txn.modal_over(client),
            overview_open() == Some(true),
        )),
    }
}

/// Makes the window active through the window manager and returns only when
/// the display server and the window's own frame both say it is. The answer
/// says whether an activation request was really sent, so a caller never
/// claims a dispatch the already-active shortcut skipped. Every write after
/// the first is authorized by a surface read taken after the previous write.
pub(in crate::system) fn run(
    txn: &FocusTxn,
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<Activation, AdapterError> {
    window_id::decode(&win.id)
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    process_verdict(process_facts::lookup(win.pid.get()), win)?;
    if proc_stat::is_stopped(win.pid.get()) {
        return Err(AdapterError::app_unresponsive(&win.app));
    }
    if matches!(txn.caps().desktop(), DesktopTransport::Wayland(_)) {
        return keep_active(txn, win, deadline);
    }
    gate_of(txn.caps().desktop())?;
    let frame = txn.frame()?;
    let active = active_of(txn.clients())?;
    let client = first_client(&txn.surface())?;
    if overview_open() == Some(true) {
        return Err(refusal(Cause::OverviewOpen));
    }
    let view = view_of_txn(txn, client)?;
    if let Some(dialog) = txn.modal_blocker(client) {
        return Err(modal_refusal(&dialog));
    }
    if may_be_active(&view, &frame, active, client)
        && (frame.active == Some(true) || txn.app_frame_active() || txn.menu_open())
    {
        return Ok(Activation::Quiet);
    }
    let mut prior_delivery = DeliverySemantics::not_delivered();
    let outcome = (|| {
        let (mut frame, mut view) = (frame, view);
        if let Some(desktop) = view.other_desktop {
            prior_delivery = DeliverySemantics::uncertain();
            txn.switch_desktop(desktop)
                .map_err(|_| refusal(Cause::ActivationNotSent))?;
            prior_delivery = DeliverySemantics::delivered_unverified();
            authorize(&txn.surface(), client)?;
            frame = txn.frame()?;
            view = view_of_txn(txn, client)?;
        }
        let mut lifted_window = false;
        let before = match lift_cause(&frame, &view) {
            Some(cause) => {
                let lifted = txn.lift(client)?;
                lifted_window = true;
                prior_delivery = DeliverySemantics::delivered_unverified();
                if let Lifted::StillHidden { manager } = lifted {
                    return Err(lift_refusal(cause, &manager));
                }
                if is_active(txn, client).1 {
                    return Ok(Activation::Sent);
                }
                txn.active()
            }
            None => active,
        };
        if lifted_window {
            authorize(&txn.surface(), client)?;
        }
        match ask_and_wait(txn, client, before, deadline, false) {
            Err(error) if was_ignored(&error) => {
                if deadline.is_expired() {
                    return Err(AdapterError::timeout(
                    "The lease ran out before the window manager answered the activation request",
                )
                .with_disposition(DeliverySemantics::delivered_unverified()));
                }
                authorize(&txn.surface(), client).map_err(|_| error)?;
                ask_and_wait(txn, client, txn.active(), deadline, true).map_err(|error| {
                    error.with_disposition(DeliverySemantics::delivered_unverified())
                })
            }
            outcome => outcome,
        }
    })();
    outcome.map_err(|error| stamped(error, prior_delivery))
}

/// A Wayland session activates nothing, and AT-SPI state alone cannot prove
/// that the target owns compositor focus, so a targeted press keeps the
/// refusal unless the shared proof shows the compositor agrees.
fn keep_active(
    txn: &FocusTxn,
    win: &WindowInfo,
    deadline: Deadline,
) -> Result<Activation, AdapterError> {
    let frame = txn
        .frame()
        .map_err(|_| wayland_refusal(hint_for(txn.caps(), win, deadline)))?;
    active_proof::verdict(
        frame.active,
        txn.own_frame(),
        txn.active_frames().as_deref(),
        || activated_for(txn.caps(), &win.title, deadline),
    )
    .refusal()
    .map_err(|_| wayland_refusal(hint_for(txn.caps(), win, deadline)))?;
    Ok(Activation::Quiet)
}

fn view_of_txn(
    txn: &FocusTxn,
    client: u32,
) -> Result<super::focus_client_view::ClientView, AdapterError> {
    let X11Read::Ready(snapshot) = txn.stacking(client) else {
        return Err(refusal(if txn.display_answers() {
            Cause::ManagerEvidenceMissing
        } else {
            Cause::X11Unavailable
        }));
    };
    view_of(&snapshot, client).map_err(refusal)
}

pub(in crate::system) fn focus_window(
    bus: &SharedBus,
    win: &WindowInfo,
    lease: &InteractionLease,
) -> Result<Activation, AdapterError> {
    if shell::is_shell_window(win) {
        return Ok(Activation::Quiet);
    }
    let deadline = lease.deadline();
    let caps = SessionCapabilities::current();
    key_dispatch::require_display(&caps, deadline)
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    let txn = FocusTxn::new(bus, win, caps, deadline)?;
    run(&txn, win, deadline)
}

#[cfg(test)]
#[path = "focus_seam_manager_tests.rs"]
pub(in crate::system::focus) mod seam_manager;

#[cfg(test)]
#[path = "focus_seam_world_tests.rs"]
pub(in crate::system::focus) mod seam_world;

#[cfg(test)]
#[path = "focus_seam_tests.rs"]
mod seam_tests;

#[cfg(test)]
#[path = "focus_direct_tests.rs"]
mod direct_tests;
