use std::time::{Duration, Instant};

use agent_desktop_core::{
    AdapterError, DeliverySemantics, DismissAllNotificationsRequest, DismissNotificationRequest,
    ErrorCode, InteractionLease, InteractionPolicy, NotificationInfo,
};

use super::list::{Entry, matches_app, read_listing};
use super::session::{Session, Shell, finish_opened, first_read, require_headed};
use super::target::{
    REMOVAL_SETTLE, Wanted, bystanders, holds, locate, missing_control, pressed_without_effect,
    reconfirm, settle_read,
};
use crate::system::SharedBus;
use crate::system::shell::light::same_object;
use serde_json::json;

#[cfg(not(test))]
const PRESS_SETTLE: Duration = Duration::from_millis(2_500);
#[cfg(test)]
const PRESS_SETTLE: Duration = Duration::from_millis(200);
const MAX_PRESSES: usize = 2;

type Outcome = (Vec<NotificationInfo>, Vec<AdapterError>);

/// How far a dismiss-all got: whether a close click went out, and how long
/// each proven close took, from its first click to the entry leaving.
#[derive(Default)]
struct Progress {
    pressed: bool,
    closed_ms: Vec<u64>,
}

impl Progress {
    /// The answer once the run cannot go on. Before any close click it is the
    /// error itself; after one, the delivery is never unknown: the clicks went
    /// out and the entries not proven gone are counted as still present.
    fn stopped(&self, error: AdapterError, captured: usize) -> AdapterError {
        if !self.pressed {
            return error;
        }
        let dismissed = self.closed_ms.len();
        AdapterError::new(
            ErrorCode::ActionFailed,
            format!(
                "{dismissed} of {captured} notifications were dismissed before the message list stopped answering in time"
            ),
        )
        .with_suggestion(
            "Each call closes the entries its time budget allows; run the same dismiss-all-notifications command again until details.remaining_count is 0",
        )
        .with_details(json!({
            "kind": "dismiss_incomplete",
            "dismissed_count": dismissed,
            "remaining_count": captured - dismissed,
            "closed_ms": self.closed_ms,
            "cause": { "code": error.code, "message": error.message },
        }))
        .with_disposition(DeliverySemantics::delivered_unverified())
    }
}

/// Why an entry was not closed. `unread` marks a list that could not be read
/// after a press, which leaves the delivery in doubt for everything else.
pub(crate) struct Unclosed {
    pub(crate) error: AdapterError,
    pub(crate) unread: bool,
}

fn failed(error: AdapterError) -> Unclosed {
    Unclosed {
        error,
        unread: false,
    }
}

fn after_press(error: AdapterError, pressed: bool) -> AdapterError {
    if pressed {
        error.with_disposition(DeliverySemantics::delivered_unverified())
    } else {
        error
    }
}

/// Closes one entry and proves it by its effect: the entry's own object must
/// leave the list, and no other, and another entry leaving ends the attempt as
/// a failure. The header's buttons are pressed last one first; a button that
/// only expands the entry leaves its object standing, so the next one is
/// pressed. The entry still standing after every press is a failure, never a
/// success.
pub(crate) fn close_entry(
    shell: &Shell<'_>,
    entry: &Entry,
    before: &[Entry],
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<Vec<Entry>, Unclosed> {
    let candidates: Vec<_> = entry.close_candidates().take(MAX_PRESSES).collect();
    if candidates.is_empty() {
        return Err(failed(missing_control("close button", entry.info.index)));
    }
    let mut pressed = false;
    for (position, control) in candidates.iter().enumerate() {
        (shell.click)(&control.element, policy, lease)
            .map_err(|error| failed(after_press(error, pressed)))?;
        pressed = true;
        let last = position + 1 == candidates.len();
        let window = if last { REMOVAL_SETTLE } else { PRESS_SETTLE };
        let after = settle_read(shell, lease.deadline(), window, |now| {
            !holds(now, &entry.node)
        })
        .map_err(|error| Unclosed {
            error: after_press(error, pressed),
            unread: true,
        })?;
        if !bystanders(before, &after, entry).is_empty() {
            return Err(failed(pressed_without_effect(
                "A notification other than the target left the message list during the dismissal",
                "Run list-notifications to see what the message list holds now",
            )));
        }
        if !holds(&after, &entry.node) {
            return Ok(after);
        }
    }
    Err(failed(pressed_without_effect(
        "The close control of the notification was pressed but the notification is still in the message list",
        "Run list-notifications and retry if the entry is still there",
    )))
}

pub(crate) fn dismiss(
    bus: &SharedBus,
    request: DismissNotificationRequest<'_>,
    lease: &InteractionLease,
) -> Result<NotificationInfo, AdapterError> {
    dismiss_in(&Shell::live(bus), request, lease)
}

/// Removes exactly the entry at the index through its own header control and
/// proves it by re-reading the list: the entry's object left, and no other
/// entry's did. The closed list is read first, so a missing or changed entry
/// is refused without opening anything.
pub(crate) fn dismiss_in(
    shell: &Shell<'_>,
    request: DismissNotificationRequest<'_>,
    lease: &InteractionLease,
) -> Result<NotificationInfo, AdapterError> {
    require_headed(request.policy)?;
    let wanted = Wanted {
        index: request.index,
        app_filter: request.app_filter,
        identity: request.identity,
    };
    let (first, opened) = first_read(shell, request.policy, Some(lease), lease.deadline(), |at| {
        locate(shell, wanted, at)
    })?;
    let session = match opened {
        Some(session) => session,
        None => Session::open(shell, request.policy, lease)?,
    };
    let result = reconfirm(shell, wanted, first.entry(), lease.deadline()).and_then(|ready| {
        close_entry(shell, ready.entry(), &ready.all, request.policy, lease)
            .map(|_| ready.entry().info.clone())
            .map_err(|unclosed| unclosed.error)
    });
    session.finish(result)
}

pub(crate) fn dismiss_all(
    bus: &SharedBus,
    request: DismissAllNotificationsRequest<'_>,
    lease: &InteractionLease,
) -> Result<Outcome, AdapterError> {
    dismiss_all_in(&Shell::live(bus), request, lease)
}

/// Clears the list, or only the entries of one app, one entry at a time: each
/// entry is closed through its own header control and only counts as
/// dismissed when its own object has left the list. No button that acts on
/// the whole list is pressed, because none can be told apart by anything but
/// its place. The closed list is read first: an empty list, or an app filter
/// that matches nothing, needs no press and no open.
pub(crate) fn dismiss_all_in(
    shell: &Shell<'_>,
    request: DismissAllNotificationsRequest<'_>,
    lease: &InteractionLease,
) -> Result<Outcome, AdapterError> {
    require_headed(request.policy)?;
    let (listing, opened) =
        first_read(shell, request.policy, Some(lease), lease.deadline(), |at| {
            read_listing(shell, at)
        })?;
    let captured: Vec<Entry> = listing
        .into_iter()
        .filter(|entry| {
            request
                .app_filter
                .is_none_or(|app| matches_app(&entry.info, app))
        })
        .collect();
    if captured.is_empty() {
        return finish_opened(opened, Ok((Vec::new(), Vec::new())));
    }
    let session = match opened {
        Some(session) => session,
        None => Session::open(shell, request.policy, lease)?,
    };
    let result = close_each(shell, &captured, request.policy, lease);
    session.finish(result)
}

fn close_each(
    shell: &Shell<'_>,
    captured: &[Entry],
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<Outcome, AdapterError> {
    let mut failures: Vec<(usize, AdapterError)> = Vec::new();
    let mut progress = Progress::default();
    let total = captured.len();
    for target in captured {
        let before = read_listing(shell, lease.deadline())
            .map_err(|error| progress.stopped(error, total))?;
        let Some(entry) = before
            .iter()
            .find(|entry| same_object(&entry.node, &target.node))
        else {
            continue;
        };
        let started = Instant::now();
        match close_entry(shell, entry, &before, policy, lease) {
            Ok(_) => {
                progress.pressed = true;
                progress
                    .closed_ms
                    .push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            }
            Err(unclosed) => {
                progress.pressed |=
                    unclosed.error.disposition != DeliverySemantics::not_delivered();
                if unclosed.unread {
                    return Err(progress.stopped(unclosed.error, total));
                }
                failures.push((target.info.index, unclosed.error));
            }
        }
    }
    let after =
        read_listing(shell, lease.deadline()).map_err(|error| progress.stopped(error, total))?;
    let (gone, left): (Vec<&Entry>, Vec<&Entry>) = captured
        .iter()
        .partition(|entry| !holds(&after, &entry.node));
    for entry in left {
        let recorded = failures.iter().any(|(index, _)| *index == entry.info.index);
        if !recorded {
            let error = AdapterError::new(
                ErrorCode::ActionFailed,
                "notification from the captured set is still present",
            )
            .with_disposition(DeliverySemantics::delivered_unverified());
            failures.push((entry.info.index, error));
        }
    }
    Ok((
        gone.into_iter().map(|entry| entry.info.clone()).collect(),
        failures
            .into_iter()
            .map(|(index, mut error)| {
                error.message = format!("#{index}: {}", error.message);
                error
            })
            .collect(),
    ))
}

#[cfg(test)]
#[path = "dismiss_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "dismiss_all_tests.rs"]
mod all_tests;

#[cfg(test)]
#[path = "close_tests.rs"]
mod close_tests;
