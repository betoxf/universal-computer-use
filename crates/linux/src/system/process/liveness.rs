use super::identity::Identity;
use super::proc_stat::ProcStat;
use super::process_instance::{ProcessInstance, contradicts_run, same_run};
use super::{proc_stat, process_facts};
use crate::system::process::proc_state::ProcState;

/// Whether a process is running, stopped, or no longer there. A zombie and a
/// recycled process id are `Gone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Liveness {
    Alive,
    Stopped,
    Gone,
}

/// The verdict from one stat read. A missing entry, a zombie and a dead
/// process are `Gone`; so is a process whose token contradicts the expected
/// one, because it is not the one the caller meant. A token that proves
/// nothing, such as two unknown boot ids with one start time, reads the state. `kill(pid, 0)` is no substitute: it
/// succeeds on a zombie.
pub(in crate::system) fn verdict(stat: Option<ProcStat>, expected: &str) -> Liveness {
    let now = stat
        .as_ref()
        .map(|stat| process_facts::instance_token(stat.start_time));
    verdict_against(stat, now.as_deref().unwrap_or_default(), expected)
}

fn verdict_against(stat: Option<ProcStat>, now: &str, expected: &str) -> Liveness {
    let Some(stat) = stat else {
        return Liveness::Gone;
    };
    match stat.state {
        ProcState::Zombie | ProcState::Dead => Liveness::Gone,
        _ if contradicts_run(now, expected) => Liveness::Gone,
        ProcState::Stopped => Liveness::Stopped,
        _ => Liveness::Alive,
    }
}

/// As [`verdict`] but keeping a replaced process apart from one that left,
/// for the caller that must not signal the first.
pub(in crate::system) fn identity_of(
    stat: Result<Option<ProcStat>, ()>,
    expected: &str,
) -> Identity {
    let now = match &stat {
        Ok(Some(stat)) => process_facts::instance_token(stat.start_time),
        _ => String::new(),
    };
    identity_against(stat, &now, expected)
}

pub(in crate::system) fn identity_against(
    stat: Result<Option<ProcStat>, ()>,
    now: &str,
    expected: &str,
) -> Identity {
    match stat {
        Err(()) => Identity::Unreadable,
        Ok(None) => Identity::Gone,
        Ok(Some(stat)) if matches!(stat.state, ProcState::Zombie | ProcState::Dead) => {
            Identity::Gone
        }
        Ok(Some(_)) => {
            if contradicts_run(now, expected) {
                Identity::Replaced
            } else if same_run(now, expected) {
                Identity::Same
            } else {
                Identity::Unreadable
            }
        }
    }
}

/// The identity of the process id right now.
pub(crate) fn identity(pid: u32, instance: &str) -> Identity {
    identity_of(read_for_instance(pid, instance), instance)
}

/// Whether the process the caller saw is running, stopped, or gone.
pub(crate) fn liveness(pid: u32, instance: &str) -> Liveness {
    liveness_of(read_for_instance(pid, instance), instance)
}

fn read_for_instance(pid: u32, instance: &str) -> Result<Option<ProcStat>, ()> {
    if ProcessInstance::parse(instance).is_some() {
        proc_stat::read_local_stat(pid)
    } else {
        proc_stat::read_stat(pid)
    }
}

/// As [`liveness`] over one stat read. A stat that cannot be read says the
/// process is still there: only evidence of an exit may end a wait or a close.
pub(in crate::system) fn liveness_of(
    stat: Result<Option<ProcStat>, ()>,
    expected: &str,
) -> Liveness {
    match stat {
        Ok(stat) => verdict(stat, expected),
        Err(()) => Liveness::Alive,
    }
}

#[cfg(test)]
#[path = "liveness_tests.rs"]
mod tests;
