use agent_desktop_core::{AdapterError, Deadline};

mod action;
mod dismiss;
mod list;
mod session;
mod signal;
mod target;

#[cfg(test)]
#[path = "peer_tests.rs"]
mod peer;

#[cfg(test)]
#[path = "stage_tests.rs"]
mod stage;

pub(crate) use action::action;
pub(crate) use dismiss::{dismiss, dismiss_all};
pub(crate) use list::list;

pub(crate) fn check_support(deadline: Deadline) -> Result<(), AdapterError> {
    crate::system::shell::detect::require_daemon(deadline)
}
