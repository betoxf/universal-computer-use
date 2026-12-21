use std::time::Instant;

use agent_desktop_core::{
    AdapterError, AppInfo, InteractionLease, InteractionPolicy, OperationReport,
};

use super::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::menu::menu_surface::NestedDialogs;
use crate::system::menu::surfaces;
use crate::system::process::liveness::Liveness;
use crate::system::process::ownership::Ownership;
use crate::system::process::process_facts;
use crate::system::process::process_instance::ProcessInstance;
use crate::system::process::process_lookup::Lookup;
use crate::system::process::protected;
use crate::system::x11::X11Read;
use crate::system::x11::control;
use crate::system::x11::control::ControlError;
use crate::system::x11::control::control_send::close_window;
use crate::system::x11::protocol::Toplevel;
use agent_desktop_core::Deadline;
use force::Target;

mod force;
mod graceful;
mod refusal;

const LATE_READ_MS: u64 = 300;

/// What the caller asked to close: the listed application and whether to end
/// it without asking.
struct Request<'a> {
    name: &'a str,
    pid: u32,
    instance: Option<&'a str>,
    force: bool,
    policy: InteractionPolicy,
}

/// The reads and sends a graceful close makes against the live session.
struct Live<'a> {
    bus: &'a SharedBus,
    caps: &'a SessionCapabilities,
    target: Target<'a>,
}

impl Live<'_> {
    fn ownership(&self) -> Result<Ownership, AdapterError> {
        protected::ownership(
            self.caps,
            self.bus,
            self.target.pid,
            self.target.instance,
            self.target.deadline,
        )
    }

    fn toplevels(&self) -> X11Read<Vec<Toplevel>> {
        control::toplevels_of(self.caps, self.target.pid, self.target.deadline)
    }

    fn toplevels_late(&self) -> X11Read<Vec<Toplevel>> {
        match Deadline::detached_after(LATE_READ_MS) {
            Ok(deadline) => control::toplevels_of(self.caps, self.target.pid, deadline),
            Err(_) => X11Read::Unavailable,
        }
    }

    fn nested_dialogs(&self) -> Result<NestedDialogs, AdapterError> {
        let deadline = self.target.deadline;
        let look = deadline.capped(deadline.remaining() / 2);
        let read = surfaces::nested_dialog_titles(self.bus, self.target.pid, look);
        deadline.ensure_remaining()?;
        Ok(read.unwrap_or(NestedDialogs {
            titles: Vec::new(),
            complete: false,
        }))
    }

    fn request_close(&self, window: u32) -> Result<(), ControlError> {
        close_window(
            self.caps,
            window,
            self.target.pid,
            self.target.instance,
            self.target.deadline,
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Admission {
    Proceed,
    AlreadyGone,
}

/// Whether a close may start. The instance must be a known token, so an
/// unknown boot refuses before any read of the process. A process that is
/// gone or replaced is benign. Anything not proven to be the caller's is
/// refused before a request or a signal.
fn admit(
    request: &Request<'_>,
    liveness: impl FnOnce() -> Liveness,
    ownership: impl FnOnce() -> Result<Ownership, AdapterError>,
    facts: impl FnOnce() -> Lookup,
) -> Result<Admission, AdapterError> {
    let Some(instance) = request.instance else {
        return Err(refusal::missing_token(request));
    };
    if !ProcessInstance::parse(instance).is_some_and(|parsed| parsed.is_known()) {
        return Err(refusal::unproven(request));
    }
    if liveness() == Liveness::Gone {
        return Ok(Admission::AlreadyGone);
    }
    match ownership()? {
        Ownership::Proven => {}
        Ownership::Protected => return Err(refusal::protected(request.name)),
        Ownership::Unproven => return Err(refusal::unproven(request)),
    }
    match facts() {
        Lookup::Unreadable => Err(refusal::unreadable(request)),
        Lookup::Found(_) | Lookup::Gone => Ok(Admission::Proceed),
    }
}

/// The close of one process: admitted first, then a signalling or a
/// graceful close. The result is true only if a close request or signal was
/// delivered, and the reason the process left is never inferred.
fn run(live: &Live<'_>, request: &Request<'_>) -> Result<bool, AdapterError> {
    let admission = admit(
        request,
        || live.target.liveness(),
        || live.ownership(),
        || process_facts::lookup(request.pid),
    )?;
    if admission == Admission::AlreadyGone {
        return Ok(false);
    }
    if request.force {
        force::close(&live.target, request)
    } else {
        graceful::close(live, request)
    }
}

pub(crate) fn close_app(
    bus: &SharedBus,
    app: &AppInfo,
    force: bool,
    lease: &InteractionLease,
    policy: InteractionPolicy,
) -> Result<OperationReport, AdapterError> {
    let pid = app.pid.get();
    let caps = SessionCapabilities::current();
    let instance = app.process_instance.as_deref();
    let live = Live {
        bus,
        caps: &caps,
        target: Target {
            pid,
            instance: instance.unwrap_or_default(),
            deadline: lease.deadline(),
            started: Instant::now(),
        },
    };
    let request = Request {
        name: &app.name,
        pid,
        instance,
        force,
        policy,
    };
    OperationReport::from_close_dispatch(app, run(&live, &request))
}

#[cfg(test)]
#[path = "close_tests.rs"]
mod tests;
