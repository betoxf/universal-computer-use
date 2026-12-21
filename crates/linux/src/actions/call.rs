//! The call shape every semantic action shares: the target an action reads,
//! the chain a semantic rung runs under the headless policy, the verb call and
//! the process identity check before a write. `foreground` reads the front
//! around a headless action and reports what the foreground did.

use std::sync::Arc;

use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::process_instance::same_run;
use agent_desktop_core::{
    Action, ActionResult, AdapterError, ChainRung, Deadline, DeliverySemantics, ErrorCode,
    InteractionPolicy, NativeHandle, ProcessIdentity, execute_chain,
};

use super::write::mutation::{WriteKind, WriteReply};
use super::write::write_call::{Call, invoke};
use crate::system::process::process_facts;
use crate::system::process::process_lookup::Lookup;
use crate::system::{SharedBus, owner_process_id, within};
use crate::tree::AtspiElement;
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::properties::absence::Failure;
use crate::tree::properties::absence::failure;

pub(crate) struct Target<'a> {
    pub(crate) bus: &'a SharedBus,
    pub(crate) caps: &'a Arc<SessionCapabilities>,
    pub(crate) handle: &'a NativeHandle,
    pub(crate) element: &'a AtspiElement,
    pub(crate) deadline: Deadline,
}

impl Target<'_> {
    pub(crate) fn view(&self) -> Result<NodeView, AdapterError> {
        read_node_view(self.bus, self.handle, self.deadline)
    }
}

pub(crate) fn run_semantic_chain(
    action: &Action,
    rungs: &mut [ChainRung<'_>],
    deadline: Deadline,
    suggestion: &'static str,
) -> Result<ActionResult, AdapterError> {
    execute_chain(rungs, InteractionPolicy::headless(), deadline, suggestion)
        .map(|steps| ActionResult::from_execution(action, steps))
}

const ACTION_INTERFACE: &str = "org.a11y.atspi.Action";

pub(crate) fn resolve_verb(names: &[String], verbs: &[&str]) -> Option<i32> {
    verbs
        .iter()
        .filter(|verb| !verb.is_empty())
        .find_map(|verb| {
            names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(verb))
        })
        .and_then(|position| i32::try_from(position).ok())
}

pub(crate) fn do_action(
    target: &Target<'_>,
    names: &[String],
    verbs: &[&str],
) -> Result<WriteReply, AdapterError> {
    match resolve_verb(names, verbs) {
        Some(index) => do_action_at(target, index),
        None => Ok(WriteReply::Absent),
    }
}

pub(crate) fn do_action_at(target: &Target<'_>, index: i32) -> Result<WriteReply, AdapterError> {
    invoke(
        target,
        Call {
            interface: ACTION_INTERFACE,
            method: "DoAction",
            body: &(index,),
            kind: WriteKind::DoAction,
        },
    )
}

fn stale(message: &'static str) -> AdapterError {
    AdapterError::stale_ref_because(message)
}

fn identity_unread() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The process of the target could not be identified, so nothing was written",
    )
    .with_suggestion("Retry the action; the process table could not be read this time.")
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn judge_frame(
    expected: &ProcessIdentity,
    frame_pid: u32,
    live: &Lookup,
) -> Result<(), AdapterError> {
    if frame_pid != expected.pid.get() {
        return Err(stale("The element belongs to a different process"));
    }
    match live {
        Lookup::Gone => Err(stale("The application of the element has exited")),
        Lookup::Unreadable => Err(identity_unread()),
        Lookup::Found(facts) if same_run(&facts.instance, &expected.instance) => Ok(()),
        Lookup::Found(_) => Err(stale("The application of the element was restarted")),
    }
}

pub(crate) fn judge_owner(
    target_pid: u32,
    owner: Result<u32, Option<zbus::Error>>,
) -> Result<(), AdapterError> {
    match owner {
        Ok(pid) if pid == target_pid => Ok(()),
        Ok(_) => Err(stale(
            "The bus name of the element now belongs to another process",
        )),
        Err(None) => Err(stale("The application of the element has left the bus")),
        Err(Some(error)) => match failure(&error) {
            Failure::AppGone => Err(stale("The application of the element has left the bus")),
            Failure::TimedOut => Err(AdapterError::timeout(
                "The bus did not name the owner of the element in time",
            )
            .with_disposition(DeliverySemantics::not_delivered())),
            Failure::Suspect | Failure::Other => Err(identity_unread()),
        },
    }
}

pub(crate) fn verify_process(
    bus: &SharedBus,
    element: &AtspiElement,
    expected: Option<&ProcessIdentity>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let frame_pid = element.frame().map_or(element.pid(), AtspiElement::pid);
    judge_frame(
        expected,
        frame_pid,
        &process_facts::lookup(expected.pid.get()),
    )?;
    let connection = bus.get(deadline)?;
    let owner = within(deadline, async {
        Ok(owner_process_id(connection.inner(), element.bus_name())
            .await
            .map_err(Some))
    })?;
    judge_owner(element.pid(), owner)
}

#[cfg(test)]
#[path = "action_call_tests.rs"]
mod action_call_tests;

#[cfg(test)]
#[path = "process_check_tests.rs"]
mod process_check_tests;

#[cfg(test)]
pub(crate) fn test_caps() -> &'static Arc<SessionCapabilities> {
    static CAPS: std::sync::OnceLock<Arc<SessionCapabilities>> = std::sync::OnceLock::new();
    CAPS.get_or_init(SessionCapabilities::current)
}
