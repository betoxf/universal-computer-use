use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, NotificationIdentity, NotificationInfo,
};

use super::list::{Entry, matches_app, read_listing};
use super::session::Shell;
use crate::system::shell::light::{Light, same_object};
use crate::tree::AtspiElement;

const POLL_INTERVAL: Duration = Duration::from_millis(100);
#[cfg(not(test))]
pub(crate) const REMOVAL_SETTLE: Duration = Duration::from_millis(6_000);
#[cfg(test)]
pub(crate) const REMOVAL_SETTLE: Duration = Duration::from_millis(400);

/// The entry a mutation aims at: its position, the app scope it was counted
/// in, and the identity the caller expects there.
#[derive(Clone, Copy)]
pub(crate) struct Wanted<'a> {
    pub(crate) index: usize,
    pub(crate) app_filter: Option<&'a str>,
    pub(crate) identity: &'a NotificationIdentity,
}

/// A fresh read of the list with the entry a mutation targets in it.
pub(crate) struct Located {
    pub(crate) all: Vec<Entry>,
    at: usize,
}

impl Located {
    pub(crate) fn entry(&self) -> &Entry {
        &self.all[self.at]
    }
}

/// Reads the list and picks the entry at the index. The index is a position,
/// never the identity: the app filter and the expected identity are checked
/// against what the read found, and a mismatch means the list moved.
pub(crate) fn locate(
    shell: &Shell<'_>,
    wanted: Wanted<'_>,
    deadline: Deadline,
) -> Result<Located, AdapterError> {
    let all = read_listing(shell, deadline)?;
    let at = all
        .iter()
        .position(|entry| entry.info.index == wanted.index)
        .ok_or_else(|| AdapterError::notification_not_found(wanted.index))?;
    let info = &all[at].info;
    let app_ok = wanted.app_filter.is_none_or(|app| matches_app(info, app));
    if !app_ok || !wanted.identity.matches(info) {
        return Err(moved(wanted.index));
    }
    Ok(Located { all, at })
}

pub(crate) fn moved(index: usize) -> AdapterError {
    AdapterError::new(
        ErrorCode::NotificationNotFound,
        format!("Notification at index {index} no longer matches its expected identity"),
    )
    .with_suggestion("Run list-notifications again and retry with the freshly observed index")
    .with_disposition(DeliverySemantics::not_delivered())
}

/// Reads again right before a press and refuses it when the entry at the
/// index is no longer the one the first read found: the same words on the
/// same accessibility object.
pub(crate) fn reconfirm(
    shell: &Shell<'_>,
    wanted: Wanted<'_>,
    first: &Entry,
    deadline: Deadline,
) -> Result<Located, AdapterError> {
    let again = locate(shell, wanted, deadline)?;
    let entry = again.entry();
    if !same_identity(&first.info, &entry.info) || !same_object(&first.node, &entry.node) {
        return Err(moved(wanted.index));
    }
    Ok(again)
}

pub(crate) fn missing_control(what: &str, index: usize) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!("The notification at index {index} shows no {what} to click"),
    )
    .with_suggestion("Run list-notifications and retry with a freshly observed entry")
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn require(
    control: Option<&Light>,
    what: &str,
    index: usize,
) -> Result<Light, AdapterError> {
    control.cloned().ok_or_else(|| missing_control(what, index))
}

/// Whether the object still stands in a reading of the list.
pub(crate) fn holds(list: &[Entry], node: &AtspiElement) -> bool {
    list.iter().any(|entry| same_object(&entry.node, node))
}

fn same_identity(left: &NotificationInfo, right: &NotificationInfo) -> bool {
    left.app_name == right.app_name && left.title == right.title && left.body == right.body
}

/// The entries of `before`, other than the target, that `after` no longer
/// holds: notifications that left while only the target should have.
pub(crate) fn bystanders<'a>(
    before: &'a [Entry],
    after: &[Entry],
    target: &Entry,
) -> Vec<&'a Entry> {
    before
        .iter()
        .filter(|entry| !same_object(&entry.node, &target.node) && !holds(after, &entry.node))
        .collect()
}

/// Re-reads the list until `done` holds or the settle window closes. The window
/// bounds the wait for a change, not the first read: a slow daemon still answers.
pub(crate) fn settle_read(
    shell: &Shell<'_>,
    deadline: Deadline,
    window: Duration,
    done: impl Fn(&[Entry]) -> bool,
) -> Result<Vec<Entry>, AdapterError> {
    let settle = deadline.capped(window);
    let mut current = read_listing(shell, deadline).map_err(unconfirmed_read)?;
    loop {
        if done(&current) || settle.is_expired() {
            return Ok(current);
        }
        std::thread::sleep(settle.remaining_slice(POLL_INTERVAL)?);
        current = match read_listing(shell, settle) {
            Ok(listing) => listing,
            Err(error) if error.code == ErrorCode::Timeout => return Ok(current),
            Err(error) => return Err(unconfirmed_read(error)),
        };
    }
}

/// A press went out and its effect did not show as required.
pub(crate) fn pressed_without_effect(message: impl Into<String>, suggestion: &str) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, message)
        .with_suggestion(suggestion)
        .with_disposition(DeliverySemantics::delivered_unverified())
}

/// The press went out, so a list that cannot be read afterwards leaves the
/// delivery in doubt and never turns it into a bare failure of the read.
pub(crate) fn unconfirmed_read(error: AdapterError) -> AdapterError {
    pressed_without_effect(
        "The click was delivered but the message list could not be read afterwards",
        "Run list-notifications to see what the message list holds now",
    )
    .with_platform_detail(error.message)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
