use std::time::{Duration, Instant};

use agent_desktop_core::{
    ActionResult, AdapterError, DeliverySemantics, ErrorCode, InteractionLease,
    NotificationActionRequest,
};
use serde_json::json;

use super::list::{Entry, read_listing};
use super::session::{Session, Shell, finish_opened, first_read, require_headed};
use super::signal::SETTLE_BUDGET;
use super::target::{
    Located, REMOVAL_SETTLE, Wanted, bystanders, holds, locate, pressed_without_effect, reconfirm,
    require, settle_read,
};
use crate::system::SharedBus;
use crate::system::shell::light::Light;

const EXPAND_POLL: Duration = Duration::from_millis(100);

pub(crate) fn action(
    bus: &SharedBus,
    request: NotificationActionRequest<'_>,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    action_in(&Shell::live(bus), request, lease)
}

/// Presses the named action button of the entry at the index, expanding the
/// entry first when its buttons are not laid out. The press counts when the
/// entry's own object left the list and no other entry did. A press that
/// leaves the entry in place is a failure that says it was delivered, and the
/// application's own effect is never claimed. The list is read first, so a
/// missing entry or an action it does not offer is refused without a press; a
/// closed list is opened for that read and closed again.
pub(crate) fn action_in(
    shell: &Shell<'_>,
    request: NotificationActionRequest<'_>,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    require_headed(request.policy)?;
    let wanted = Wanted {
        index: request.index,
        app_filter: None,
        identity: request.identity,
    };
    let (first, opened) = first_read(shell, request.policy, Some(lease), lease.deadline(), |at| {
        locate(shell, wanted, at)
    })?;
    if let Err(refusal) = offered(first.entry(), request.action_name) {
        return finish_opened(opened, Err(refusal));
    }
    let session = match opened {
        Some(session) => session,
        None => Session::open(shell, request.policy, lease)?,
    };
    let result = press(shell, (&request, wanted), first.entry(), lease);
    session
        .finish(result)
        .map(crate::input::held_sweep::with_release_details)
}

fn press(
    shell: &Shell<'_>,
    (request, wanted): (&NotificationActionRequest<'_>, Wanted<'_>),
    first: &Entry,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let (deadline, name, index) = (lease.deadline(), request.action_name, request.index);
    let mut ready = reconfirm(shell, wanted, first, deadline)?;
    if !laid_out(ready.entry(), name) {
        let expand = require(ready.entry().expand(), "expand button", index)?;
        (shell.click)(&expand.element, request.policy, lease)?;
        ready = expanded(shell, wanted, first, name, lease)?;
    }
    let button = require(button_named(ready.entry(), name), "action button", index)?;
    let listening = (shell.listen)(deadline).ok();
    if let Some(listening) = &listening {
        listening.arm();
    }
    (shell.click)(&button.element, request.policy, lease)?;
    let pressed = Instant::now();
    let after = settle_read(shell, deadline, REMOVAL_SETTLE, |now| {
        !holds(now, &first.node)
    })?;
    let seen = listening
        .map(|listening| listening.finish(SETTLE_BUDGET.saturating_sub(pressed.elapsed())))
        .unwrap_or_default();
    if !bystanders(&ready.all, &after, first).is_empty() {
        return Err(pressed_without_effect(
            "A notification other than the target left the message list during the action",
            "Run list-notifications to see what the message list holds now",
        ));
    }
    match evidence(&seen, !holds(&after, &first.node)) {
        Some(proof) => {
            Ok(ActionResult::delivered_unverified(name).with_details(json!({ "evidence": proof })))
        }
        None => Err(pressed_without_effect(
            format!(
                "The '{name}' button was pressed but the notification stayed in the message list"
            ),
            "Run list-notifications; a notification that stays may keep its actions",
        )),
    }
}

fn expanded(
    shell: &Shell<'_>,
    wanted: Wanted<'_>,
    first: &Entry,
    name: &str,
    lease: &InteractionLease,
) -> Result<Located, AdapterError> {
    loop {
        let ready = reconfirm(shell, wanted, first, lease.deadline())
            .map_err(|error| explain_missing(shell, error, first, name, lease))?;
        if laid_out(ready.entry(), name) {
            return Ok(ready);
        }
        if lease.deadline().is_expired() {
            return Err(pressed_without_effect(
                format!("The entry was expanded but the '{name}' button never appeared"),
                "Run list-notifications and retry",
            ));
        }
        std::thread::sleep(EXPAND_POLL);
    }
}

/// A reconfirm that finds the entry missing after the expand press is told
/// apart by its object: when the object is gone the press removed the entry,
/// and any other mismatch keeps its own error.
fn explain_missing(
    shell: &Shell<'_>,
    error: AdapterError,
    first: &Entry,
    name: &str,
    lease: &InteractionLease,
) -> AdapterError {
    let gone = error.code == ErrorCode::NotificationNotFound
        && read_listing(shell, lease.deadline()).is_ok_and(|listing| !holds(&listing, &first.node));
    if !gone {
        return error;
    }
    pressed_without_effect(
        format!(
            "The control pressed to reach the '{name}' button removed the notification instead"
        ),
        "Run list-notifications; the shell's header controls are not in the expected order",
    )
}

/// What proves an action took effect: the entry's own object having left the
/// list. One notification id in the `ActionInvoked` signals then names the
/// action. No id ties a signal to an entry that stays, so a stayed entry
/// proves nothing.
fn evidence(invoked: &[u32], target_gone: bool) -> Option<&'static str> {
    let mut ids = invoked.to_vec();
    ids.sort_unstable();
    ids.dedup();
    match (target_gone, ids.len()) {
        (false, _) => None,
        (true, 1) => Some("action_invoked"),
        (true, _) => Some("entry_removed"),
    }
}

fn button_named<'a>(entry: &'a Entry, name: &str) -> Option<&'a Light> {
    let wanted = name.to_lowercase();
    entry
        .actions
        .iter()
        .find(|button| button.name.to_lowercase() == wanted)
}

fn laid_out(entry: &Entry, name: &str) -> bool {
    button_named(entry, name).is_some_and(|button| button.placed().is_some())
}

fn offered(entry: &Entry, name: &str) -> Result<(), AdapterError> {
    if button_named(entry, name).is_some() {
        return Ok(());
    }
    let available: Vec<&str> = entry
        .actions
        .iter()
        .map(|button| button.name.as_str())
        .collect();
    Err(AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!(
            "Action '{name}' is not offered by the notification at index {}",
            entry.info.index
        ),
    )
    .with_suggestion("Run list-notifications and use one of the entry's reported actions")
    .with_details(json!({ "available_actions": available }))
    .with_disposition(DeliverySemantics::not_delivered()))
}

#[cfg(test)]
#[path = "action_tests.rs"]
mod tests;
