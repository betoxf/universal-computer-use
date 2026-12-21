use agent_desktop_core::{AdapterError, DeliverySemantics};

use super::refusal::{self, Standing};
use super::{Live, Request};
use crate::system::process::liveness::Liveness;
use crate::system::x11::X11Read;
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::Toplevel;

const DIALOG_LOOK_EVERY: u32 = 4;
const SETTLE_LOOKS: u32 = 4;

/// What the first read of the process's windows decides.
#[derive(Debug)]
pub(super) enum Plan {
    Gone,
    Refuse(AdapterError),
    RefuseUnlessGone(AdapterError),
    Proceed(Vec<Toplevel>),
}

/// The decision from the first read of the windows, the kernel's answer, and
/// the session: no route, a stopped or windowless process, and a Wayland
/// session that cannot watch focus are all refused before a request goes out.
pub(super) struct Reading<'a> {
    pub(super) route: X11Read<Vec<Toplevel>>,
    pub(super) liveness: Liveness,
    pub(super) wayland: bool,
    pub(super) budget_spent: bool,
    pub(super) request: &'a Request<'a>,
    pub(super) timeout: AdapterError,
}

pub(super) fn plan(reading: Reading<'_>) -> Plan {
    let request = reading.request;
    let windows = match reading.route {
        X11Read::Ready(windows) => windows,
        X11Read::NotX11 | X11Read::NoManager if reading.wayland => {
            return Plan::RefuseUnlessGone(refusal::wayland_session(request));
        }
        X11Read::NotX11 | X11Read::NoManager => {
            return Plan::RefuseUnlessGone(refusal::no_route(request));
        }
        X11Read::Unavailable if reading.budget_spent => {
            return Plan::Refuse(reading.timeout.unsent());
        }
        X11Read::Unavailable => {
            return Plan::RefuseUnlessGone(refusal::unavailable(request));
        }
    };
    match reading.liveness {
        Liveness::Gone => return Plan::Gone,
        Liveness::Stopped => return Plan::Refuse(AdapterError::app_unresponsive(request.name)),
        Liveness::Alive => {}
    }
    if windows.is_empty() {
        return Plan::RefuseUnlessGone(if reading.wayland {
            refusal::wayland_session(request)
        } else {
            refusal::windowless(request)
        });
    }
    if reading.wayland && !request.policy.allow_focus_steal {
        return Plan::Refuse(refusal::wayland_headless_graceful(request));
    }
    Plan::Proceed(windows)
}

/// The refusal a prompt in the windows calls for, before any request is sent.
pub(super) fn prompt_refusal(standing: &Standing, request: &Request<'_>) -> Option<AdapterError> {
    if standing.has_dialog() {
        return Some(refusal::dialog_pending(request, standing, false));
    }
    standing
        .dialogs_unknown()
        .then(|| refusal::dialogs_unknown(request))
}

fn failure_of(timeout: AdapterError, request: &Request<'_>, error: ControlError) -> AdapterError {
    match error {
        ControlError::TimedOut => timeout.unsent(),
        ControlError::StaleWindow => AdapterError::stale_ref_because(
            "The close target's window owner or process instance changed or could not be verified",
        ),
        ControlError::SendFailed => {
            refusal::send_failed(request, error).with_disposition(DeliverySemantics::uncertain())
        }
        other => refusal::send_failed(request, other),
    }
}

/// How the requests to the windows went, folded one result at a time.
pub(super) struct FanOut {
    sent: usize,
    delivery: DeliverySemantics,
    first_failure: Option<AdapterError>,
}

/// How a fan-out ended.
#[derive(Debug)]
pub(super) enum Settled {
    Sent,
    Failed {
        error: AdapterError,
        check_gone: bool,
    },
}

impl FanOut {
    pub(super) fn new() -> Self {
        Self {
            sent: 0,
            delivery: DeliverySemantics::not_delivered(),
            first_failure: None,
        }
    }

    /// The end of the fan-out when the budget is spent before the next
    /// request: what was already delivered stands, else a timeout.
    pub(super) fn out_of_budget(&self, timeout: AdapterError) -> Settled {
        if self.sent > 0 {
            return Settled::Sent;
        }
        Settled::Failed {
            error: timeout.with_disposition(self.delivery),
            check_gone: false,
        }
    }

    /// Folds in one request's result. `Some` ends the fan-out at once: a
    /// stale window means the owner changed, so no more requests go out.
    pub(super) fn record(
        &mut self,
        result: Result<(), ControlError>,
        request: &Request<'_>,
        timeout: AdapterError,
    ) -> Option<AdapterError> {
        match result {
            Ok(()) => {
                self.sent += 1;
                self.delivery = DeliverySemantics::delivered_unverified();
            }
            Err(ControlError::BadWindow) => {}
            Err(error @ ControlError::StaleWindow) => {
                return Some(failure_of(timeout, request, error).with_disposition(self.delivery));
            }
            Err(error) => {
                if error == ControlError::SendFailed && self.sent == 0 {
                    self.delivery = DeliverySemantics::uncertain();
                }
                self.first_failure
                    .get_or_insert_with(|| failure_of(timeout, request, error));
            }
        }
        None
    }

    pub(super) fn finish(self, request: &Request<'_>) -> Settled {
        if self.sent > 0 {
            return Settled::Sent;
        }
        let error = self
            .first_failure
            .unwrap_or_else(|| refusal::windowless(request))
            .with_disposition(self.delivery);
        let check_gone = self.delivery != DeliverySemantics::uncertain();
        Settled::Failed { error, check_gone }
    }
}

/// How the wait for an exit ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Waited {
    Gone,
    Dialog(Standing),
    TimedOut,
}

pub(super) fn looks_for_dialogs(tick: u32) -> bool {
    tick.is_multiple_of(DIALOG_LOOK_EVERY)
}

/// One turn of the wait for the exit. A dialog that opens meanwhile, the save
/// prompt a window raises in answer to its close request, ends the wait at
/// once: the process stays until someone answers it.
pub(super) fn wait_verdict(
    liveness: Liveness,
    standing: Option<Standing>,
    budget_spent: bool,
) -> Option<Waited> {
    if liveness == Liveness::Gone {
        return Some(Waited::Gone);
    }
    if let Some(standing) = standing
        && standing.has_dialog()
    {
        return Some(Waited::Dialog(standing));
    }
    budget_spent.then_some(Waited::TimedOut)
}

/// Folds one more read of the process into the settling prompt report. The
/// process is read again until two reads agree, and every count of the result
/// comes from the last read that still shows a prompt. Returns the report to
/// keep and whether another read is wanted.
pub(super) fn settle_read(latest: Standing, read: Option<Standing>) -> (Standing, bool) {
    match read {
        Some(read) if read.has_dialog() => {
            let agreed = read == latest;
            (read, !agreed)
        }
        _ => (latest, false),
    }
}

fn unless_gone(live: &Live<'_>, error: AdapterError) -> Result<bool, AdapterError> {
    if live.target.liveness() == Liveness::Gone {
        Ok(false)
    } else {
        Err(error)
    }
}

fn fan_out(live: &Live<'_>, request: &Request<'_>, windows: &[u32]) -> Result<bool, AdapterError> {
    let mut progress = FanOut::new();
    for window in windows {
        if live.target.remaining().is_zero() {
            let spent = progress.out_of_budget(live.target.deadline.timeout_error());
            return conclude(live, spent);
        }
        let result = live.request_close(*window);
        if let Some(error) = progress.record(result, request, live.target.deadline.timeout_error())
        {
            return Err(error);
        }
    }
    conclude(live, progress.finish(request))
}

fn conclude(live: &Live<'_>, settled: Settled) -> Result<bool, AdapterError> {
    match settled {
        Settled::Sent => Ok(true),
        Settled::Failed {
            error,
            check_gone: false,
        } => Err(error),
        Settled::Failed {
            error,
            check_gone: true,
        } => unless_gone(live, error),
    }
}

fn request_close(live: &Live<'_>, request: &Request<'_>) -> Result<bool, AdapterError> {
    let route = live.toplevels();
    let reading = Reading {
        route,
        liveness: live.target.liveness(),
        wayland: live.caps.wayland_desktop(),
        budget_spent: live.target.remaining().is_zero(),
        request,
        timeout: live.target.deadline.timeout_error(),
    };
    let windows = match plan(reading) {
        Plan::Gone => return Ok(false),
        Plan::Refuse(error) => return Err(error),
        Plan::RefuseUnlessGone(error) => return unless_gone(live, error),
        Plan::Proceed(windows) => windows,
    };
    let standing = match Standing::from_reads(windows, live.nested_dialogs()) {
        Ok(standing) => standing,
        Err(error) => return unless_gone(live, error.unsent()),
    };
    if let Some(refused) = prompt_refusal(&standing, request) {
        return Err(refused);
    }
    let ids: Vec<u32> = standing.windows.iter().map(|window| window.id).collect();
    fan_out(live, request, &ids)
}

fn read_standing(live: &Live<'_>) -> Option<Standing> {
    match live.toplevels() {
        X11Read::Ready(windows) => Standing::from_reads(windows, live.nested_dialogs()).ok(),
        _ => None,
    }
}

fn wait_gone(live: &Live<'_>) -> Waited {
    let mut tick = 0_u32;
    loop {
        let liveness = live.target.liveness();
        let standing = (liveness != Liveness::Gone && looks_for_dialogs(tick))
            .then(|| read_standing(live))
            .flatten();
        if let Some(waited) = wait_verdict(liveness, standing, live.target.remaining().is_zero()) {
            return waited;
        }
        live.target.pause();
        tick += 1;
    }
}

fn settled(live: &Live<'_>, first: Standing) -> Option<Standing> {
    let mut latest = first;
    for _ in 0..SETTLE_LOOKS {
        if live.target.liveness() == Liveness::Gone {
            return None;
        }
        if live.target.remaining().is_zero() {
            break;
        }
        live.target.pause();
        let (kept, more) = settle_read(latest, read_standing(live));
        latest = kept;
        if !more {
            break;
        }
    }
    (live.target.liveness() != Liveness::Gone).then_some(latest)
}

/// The close that never signals: close requests to every top-level of the
/// process, then a wait for it to exit. A process that does not exit by the
/// deadline is a `TIMEOUT` with the request delivered and its effect
/// unverified.
pub(super) fn close(live: &Live<'_>, request: &Request<'_>) -> Result<bool, AdapterError> {
    match live.target.liveness() {
        Liveness::Gone => return Ok(false),
        Liveness::Stopped => return Err(AdapterError::app_unresponsive(request.name)),
        Liveness::Alive => {}
    }
    let sent = request_close(live, request)?;
    if !sent && live.target.liveness() == Liveness::Gone {
        return Ok(false);
    }
    match wait_gone(live) {
        Waited::Gone => return Ok(sent),
        Waited::Dialog(first) => {
            return match settled(live, first) {
                Some(standing) => Err(refusal::dialog_pending(request, &standing, true)),
                None => Ok(sent),
            };
        }
        Waited::TimedOut => {}
    }
    let remaining = live.toplevels_late().ready();
    Err(refusal::waited_out(
        live.target.deadline.timeout_error(),
        request,
        remaining.as_deref(),
    ))
}

#[cfg(test)]
#[path = "graceful_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "graceful_prompt_tests.rs"]
mod prompt_tests;

#[cfg(test)]
#[path = "graceful_seam_tests.rs"]
mod seam_tests;
