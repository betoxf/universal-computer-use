use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, InteractionLease, InteractionPolicy, MouseButton, Point,
    WindowInfo,
};
use serde_json::{Value, json};

use super::signal::{Listening, session_connection};
use crate::input::physical::target_pointer::click_shell;
use crate::system::SharedBus;
use crate::system::shell::container::{Landmark, is_container_unproven, locate_anchor};
use crate::system::shell::identity::find_root;
use crate::system::shell::kinds::Anchor;
use crate::system::shell::kinds::ShellKind;
use crate::system::shell::light::LiveNodes;
use crate::system::shell::open::{Opened, close, is_showing, open};
use crate::system::shell::search::{Walk, walk};
use crate::tree::AtspiElement;

const CLEANUP_MS: u64 = 2_000;
const CLOSED_POLL: Duration = Duration::from_millis(50);
const OPEN_BY_HAND: &str = "Open the message list by hand, with the clock in the top bar, and retry: a list that is already showing is used as it is. Shell pointer input needs an X11 session";

type Open<'a> = Box<
    dyn Fn(InteractionPolicy, &InteractionLease) -> Result<(WindowInfo, Opened), AdapterError> + 'a,
>;
type Close<'a> = Box<dyn Fn(&InteractionLease) -> Result<(), AdapterError> + 'a>;
type Click<'a> = Box<
    dyn Fn(&AtspiElement, InteractionPolicy, &InteractionLease) -> Result<Point, AdapterError> + 'a,
>;
type Check<'a, T> = Box<dyn Fn(Deadline) -> Result<T, AdapterError> + 'a>;

/// Every effect the notification code has on the shell. Reading the tree,
/// the daemon check and the signal subscription run on the bus; opening and
/// closing the list and clicking are pointer input, which only a real
/// display can take, so a test supplies those four.
pub(crate) struct Shell<'a> {
    pub(crate) daemon: Check<'a, ()>,
    pub(crate) read: Check<'a, Walk>,
    pub(crate) listen: Check<'a, Listening>,
    pub(crate) showing: Check<'a, bool>,
    pub(crate) open: Open<'a>,
    pub(crate) close: Close<'a>,
    pub(crate) click: Click<'a>,
}

impl<'a> Shell<'a> {
    pub(crate) fn live(bus: &'a SharedBus) -> Self {
        Self {
            daemon: Box::new(crate::system::shell::detect::require_daemon),
            read: Box::new(move |deadline| {
                let root = find_root(bus, deadline)?;
                let located = locate_anchor(
                    bus,
                    &root,
                    Anchor::Landmark(Landmark::MessageList),
                    deadline,
                )?;
                let nodes = LiveNodes::new(bus.get(deadline)?.inner().clone(), deadline);
                walk(&nodes, &located.container.element, deadline, &|_| false)
            }),
            listen: Box::new(|deadline| Listening::open(&session_connection(deadline)?, deadline)),
            showing: Box::new(move |deadline| is_showing(bus, ShellKind::MessageList, deadline)),
            open: Box::new(move |policy, lease| open(bus, ShellKind::MessageList, policy, lease)),
            close: Box::new(move |lease| close(bus, ShellKind::MessageList, lease)),
            click: Box::new(move |node, policy, lease| {
                click_shell(bus, node, MouseButton::Left, policy, lease)
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restore {
    Adopted,
    Closed,
    Unverified,
}

/// The first read a command makes of the message list. The shell exposes the
/// list only while it shows: a read that finds no list while the list reads
/// closed opens it when the request is headed and holds a lease, and returns
/// the session that opened it for the caller to finish; without both it is the
/// `message_list_closed` refusal. Any other answer is the read's own.
pub(crate) fn first_read<'a, T>(
    shell: &'a Shell<'a>,
    policy: InteractionPolicy,
    lease: Option<&'a InteractionLease>,
    deadline: Deadline,
    read: impl Fn(Deadline) -> Result<T, AdapterError>,
) -> Result<(T, Option<Session<'a>>), AdapterError> {
    let error = match read(deadline) {
        Ok(value) => return Ok((value, None)),
        Err(error) => error,
    };
    if !is_container_unproven(&error) || !(shell.showing)(deadline).is_ok_and(|shows| !shows) {
        return Err(error);
    }
    let Some(lease) = lease.filter(|_| policy.is_headed()) else {
        return Err(list_closed().with_platform_detail(error.message));
    };
    let session = Session::open(shell, policy, lease)?;
    match read(lease.deadline()) {
        Ok(value) => Ok((value, Some(session))),
        Err(error) => session.finish(Err(error)),
    }
}

/// Ends the session `first_read` opened, if it opened one.
pub(crate) fn finish_opened<T>(
    opened: Option<Session<'_>>,
    result: Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    match opened {
        Some(session) => session.finish(result),
        None => result,
    }
}

fn list_closed() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "The notification list is only readable while it is open",
    )
    .with_suggestion(format!(
        "{} Opening it first with `--headed open-system-surface --surface action-center` also works, only if the user explicitly asked for headed mode.",
        agent_desktop_core::headed_mode_suggestion(
            "opens the message list for the read and closes it again"
        )
    ))
    .with_details(json!({ "kind": "message_list_closed" }))
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

pub(crate) fn require_headed(policy: InteractionPolicy) -> Result<(), AdapterError> {
    if policy.is_headed() {
        return Ok(());
    }
    Err(AdapterError::policy_denied_for_policy(
        "Changing notifications moves the pointer on the shell and needs headed mode",
        policy,
    )
    .with_suggestion(agent_desktop_core::headed_mode_suggestion(
        "moves the pointer to click in the message list",
    )))
}

/// The message list for one mutation. A list that was showing on entry is
/// adopted and left showing; a list this session opened is closed on the way
/// out, and the close is checked by reading `SHOWING` back.
pub(crate) struct Session<'a> {
    shell: &'a Shell<'a>,
    lease: &'a InteractionLease,
    opened: bool,
}

impl<'a> Session<'a> {
    pub(crate) fn open(
        shell: &'a Shell<'a>,
        policy: InteractionPolicy,
        lease: &'a InteractionLease,
    ) -> Result<Self, AdapterError> {
        (shell.daemon)(lease.deadline())?;
        match (shell.open)(policy, lease) {
            Ok((_, opened)) => Ok(Self {
                shell,
                lease,
                opened: opened == Opened::Opened,
            }),
            Err(error) => {
                let by_call = error
                    .details
                    .as_ref()
                    .and_then(|details| details.get("surface_opened_by_call"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let restore = restore(shell, lease, by_call);
                Err(with_restore(error.with_suggestion(OPEN_BY_HAND), restore))
            }
        }
    }

    pub(crate) fn finish<T>(self, result: Result<T, AdapterError>) -> Result<T, AdapterError> {
        let restore = restore(self.shell, self.lease, self.opened);
        match (result, restore) {
            (Ok(value), Restore::Adopted | Restore::Closed) => Ok(value),
            (Ok(_), Restore::Unverified) => Err(with_restore(
                AdapterError::new(
                    ErrorCode::ActionFailed,
                    "The call finished but the message list it opened could not be closed",
                )
                .with_suggestion(
                    "Close the message list by hand with Escape or a click on the date menu",
                ),
                restore,
            )),
            (Err(error), restore) => Err(with_restore(error, restore)),
        }
    }
}

/// Closes a list this session opened. The close runs on a deadline of its
/// own: the lease deadline is spent when the command waited out its whole
/// budget, and a close that shared it would leave the list open. The shell's
/// showing state can lag the click, so it is read until it reads closed.
fn restore(shell: &Shell<'_>, lease: &InteractionLease, opened: bool) -> Restore {
    if !opened {
        return Restore::Adopted;
    }
    let closed = Deadline::detached_after(CLEANUP_MS)
        .and_then(|deadline| (shell.close)(&lease.with_deadline(deadline)))
        .is_ok();
    let Ok(deadline) = Deadline::detached_after(CLEANUP_MS) else {
        return Restore::Unverified;
    };
    if !closed {
        return Restore::Unverified;
    }
    loop {
        match (shell.showing)(deadline) {
            Ok(false) => return Restore::Closed,
            Ok(true) if !deadline.is_expired() => std::thread::sleep(CLOSED_POLL),
            _ => return Restore::Unverified,
        }
    }
}

fn with_restore(mut error: AdapterError, restore: Restore) -> AdapterError {
    let mut details = match error.details.take() {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    let name = match restore {
        Restore::Adopted => "adopted",
        Restore::Closed => "closed",
        Restore::Unverified => "unverified",
    };
    details.insert("list_restore".to_owned(), json!(name));
    error.with_details(Value::Object(details))
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_lease_tests.rs"]
mod lease_tests;

#[cfg(test)]
#[path = "first_read_tests.rs"]
mod first_read_tests;
