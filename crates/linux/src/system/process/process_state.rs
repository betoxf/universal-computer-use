use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::registry::Registry;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::registry::registry_app::RegistryApp;
use crate::system::window::surface_read::{SurfaceRead, read_frames_of};
use crate::system::window::window_ops::require_answered;
use agent_desktop_core::ProcessIdentity;
use agent_desktop_core::system::process_state::ProcessState;
use agent_desktop_core::{AdapterError, AppInfo, Deadline, DeliverySemantics, ErrorCode};

use super::liveness::{Liveness, liveness};
use super::proc_stat;
use crate::system::SharedBus;
use crate::system::registry::read_registry_for;

/// What the accessibility probe of a process answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::system) enum Probe {
    Answered,
    TimedOut,
    Unavailable,
}

/// What `process_state` reads: kernel liveness and accessibility probes.
/// Split out so the order of the reads can be tested.
pub(in crate::system) trait Observer {
    fn liveness(&self) -> Liveness;
    fn probe(&self) -> Probe;
    fn expired(&self) -> bool;
}

struct Live<'a> {
    bus: &'a SharedBus,
    pid: u32,
    instance: &'a str,
    deadline: Deadline,
}

impl Observer for Live<'_> {
    fn liveness(&self) -> Liveness {
        liveness(self.pid, self.instance)
    }

    fn probe(&self) -> Probe {
        if self.deadline.is_expired() {
            return Probe::Unavailable;
        }
        let Ok(registry) = read_registry_for(self.bus, Some(self.pid), self.deadline) else {
            return Probe::Unavailable;
        };
        let mut found = registry
            .apps
            .iter()
            .filter(|app| app.root.pid() == self.pid)
            .peekable();
        if found.peek().is_none() {
            Probe::Unavailable
        } else if found.any(|app| app.answered) {
            Probe::Answered
        } else {
            Probe::TimedOut
        }
    }

    fn expired(&self) -> bool {
        self.deadline.is_expired()
    }
}

/// The liveness answer. It never returns an error: a probe that cannot run
/// leaves the kernel's answer standing, and the token is read again after
/// the probes so a process id recycled meanwhile reads as exited.
pub(in crate::system) fn observe(observer: &impl Observer) -> ProcessState {
    let first = observer.liveness();
    if first == Liveness::Gone {
        return ProcessState::Exited { code: None };
    }
    let first_probe = observer.probe();
    let second_probe =
        if first == Liveness::Alive && first_probe == Probe::TimedOut && !observer.expired() {
            Some(observer.probe())
        } else {
            None
        };
    let final_liveness = observer.liveness();
    let answered = first_probe == Probe::Answered || second_probe == Some(Probe::Answered);
    let blocked = first_probe == Probe::TimedOut && second_probe == Some(Probe::TimedOut);
    match final_liveness {
        Liveness::Gone => ProcessState::Exited { code: None },
        Liveness::Stopped if answered => ProcessState::Running,
        Liveness::Stopped => ProcessState::Unresponsive,
        Liveness::Alive if !answered && blocked => ProcessState::Unresponsive,
        Liveness::Alive => ProcessState::Running,
    }
}

pub(crate) fn process_state(
    bus: &SharedBus,
    process: ProcessIdentity,
    deadline: Deadline,
) -> Result<ProcessState, AdapterError> {
    let live = Live {
        bus,
        pid: process.pid.get(),
        instance: &process.instance,
        deadline,
    };
    Ok(observe(&live))
}

/// The first selected application that is stopped: its own root did not
/// answer and the process is in a stopped state, while the bus daemon still
/// reports its process id. An application that merely answers slowly, or has
/// no windows, is not stopped.
pub(crate) fn stopped_target(
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    is_stopped: impl Fn(u32) -> bool,
) -> Option<AdapterError> {
    first_stopped(registry, select, is_stopped).map(|app| AdapterError::app_unresponsive(&app.name))
}

/// The application `stopped_target` names, for a caller that needs more of it
/// than its name.
pub(crate) fn first_stopped(
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    is_stopped: impl Fn(u32) -> bool,
) -> Option<&RegistryApp> {
    registry
        .apps
        .iter()
        .filter(|app| select(app) && !app.answered)
        .find(|app| is_stopped(app.root.pid()))
}

/// The applications a name matched, unless several matched and one of them is
/// stopped. A stopped application cannot be told from its running same-name
/// twin by anything it answers, so the name is not ambiguous: the stopped one
/// is the thing to tell the caller, as a scoped window listing tells it. A
/// single match is returned whatever its state, so a command on a stopped
/// application still reaches the application.
pub(crate) fn settle_matches(
    matched: Vec<AppInfo>,
    stopped: impl FnOnce() -> Option<AdapterError>,
) -> Result<Vec<AppInfo>, AdapterError> {
    if matched.len() < 2 {
        return Ok(matched);
    }
    match stopped() {
        Some(error) => Err(error),
        None => Ok(matched),
    }
}

/// The windows of the selected applications for a request that names its
/// target. When a selected application is stopped that is `APP_UNRESPONSIVE`
/// for it, whether or not another selected application has windows, rather
/// than a list that reads as complete. An empty list from a responsive
/// application stays empty.
pub(crate) fn scoped_windows_of(
    bus: &SharedBus,
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    deadline: Deadline,
) -> Result<Vec<ListedWindow>, AdapterError> {
    let SurfaceRead {
        windows, outcomes, ..
    } = read_frames_of(
        bus,
        &SessionCapabilities::current(),
        registry,
        &select,
        deadline,
    )?;
    let windows =
        stopped_target(registry, &select, proc_stat::is_stopped).map_or(Ok(windows), Err)?;
    require_answered(windows, &outcomes, true)
}

/// A named target that no registry application and no running process
/// matches is `APP_NOT_FOUND`, the answer `snapshot` and `list-surfaces` give
/// for the same name. A name that only a bus-less process matches stays an
/// empty list, and an application that is registered but shows no window
/// does too.
pub(crate) fn require_known_target(
    registry: &Registry,
    select: impl Fn(&RegistryApp) -> bool,
    query: &str,
    running: impl FnOnce(&str) -> Option<(u32, String)>,
) -> Result<(), AdapterError> {
    if registry.apps.iter().any(select) || running(query).is_some() {
        return Ok(());
    }
    Err(AdapterError::new(
        ErrorCode::AppNotFound,
        format!("No running application matches '{query}'"),
    )
    .with_suggestion("Run 'list-apps' to see running applications, or launch the app first.")
    .with_disposition(DeliverySemantics::not_delivered()))
}

#[cfg(test)]
#[path = "process_state_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "unresponsive_tests.rs"]
mod unresponsive_tests;
