use std::cell::RefCell;
use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, Deadline, ErrorCode, WaitWakeup};
use zbus::message::Type;
use zbus::{Connection, MatchRule};

use crate::system::signal::subscription::Subscription;
use crate::system::{classify, within};

#[cfg(not(test))]
pub(crate) const SETTLE_BUDGET: Duration = Duration::from_millis(3_000);
#[cfg(test)]
pub(crate) const SETTLE_BUDGET: Duration = Duration::from_millis(600);
const QUIET_AFTER_SIGNAL: Duration = Duration::from_millis(150);
const OWNER_READ_MS: u64 = 1_000;
const KEPT: usize = 64;
const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const SHELL_SERVICE: &str = crate::system::shell::identity::SHELL_BUS_NAME;

#[derive(Clone, PartialEq)]
struct Owners {
    daemon: String,
    shell: Option<String>,
}

impl Owners {
    fn includes(&self, sender: &str) -> bool {
        self.daemon == sender || self.shell.as_deref() == Some(sender)
    }
}

/// The `ActionInvoked` signals of the notification daemon's own unique name
/// or of the shell's unique name, held from before a press. A signal of any
/// other sender never reaches the list, and an owner that changed during the
/// listen voids the list.
pub(crate) struct Listening {
    subscription: Subscription,
    connection: Connection,
    owners: Owners,
    seen: RefCell<Vec<u32>>,
}

pub(crate) fn session_connection(deadline: Deadline) -> Result<Connection, AdapterError> {
    within(deadline, async {
        zbus::connection::Builder::session()
            .map_err(|error| classify(&error))?
            .build()
            .await
            .map_err(|error| classify(&error))
    })
}

async fn owner_of(connection: &Connection, service: &str) -> Result<String, zbus::Error> {
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(service,),
        )
        .await?;
    reply.body().deserialize::<String>()
}

async fn owners_of(connection: &Connection) -> Result<Owners, zbus::Error> {
    let daemon = owner_of(connection, SERVICE).await?;
    let shell = match owner_of(connection, SHELL_SERVICE).await {
        Ok(shell) => Some(shell),
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == crate::system::NAME_HAS_NO_OWNER
                || name.as_str() == crate::system::SERVICE_UNKNOWN =>
        {
            None
        }
        Err(error) => return Err(error),
    };
    Ok(Owners { daemon, shell })
}

fn invoked_by(message: &zbus::Message, owners: &Owners) -> Option<u32> {
    let header = message.header();
    if !owners.includes(header.sender()?.as_str()) || header.member()?.as_str() != "ActionInvoked" {
        return None;
    }
    let (id, _key): (u32, String) = message.body().deserialize().ok()?;
    Some(id)
}

impl Listening {
    /// Resolves the daemon's unique name, then subscribes. The owner is read
    /// first so the filter never has to guess the sender.
    pub(crate) fn open(connection: &Connection, deadline: Deadline) -> Result<Self, AdapterError> {
        let fault = |error: zbus::Error| {
            AdapterError::new(
                ErrorCode::Internal,
                "The notification signals could not be subscribed to",
            )
            .with_platform_detail(error.to_string())
        };
        let owners = within(deadline, async {
            owners_of(connection)
                .await
                .map_err(|error| classify(&error))
        })?;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(SERVICE)
            .map_err(fault)?
            .path(PATH)
            .map_err(fault)?
            .member("ActionInvoked")
            .map_err(fault)?
            .build();
        let senders = owners.clone();
        let subscription = Subscription::listen(
            connection,
            rule,
            KEPT,
            Box::new(move |message| invoked_by(message, &senders).is_some()),
            deadline,
        )?;
        Ok(Self {
            subscription,
            connection: connection.clone(),
            owners,
            seen: RefCell::new(Vec::new()),
        })
    }

    /// Forgets every signal held so far: only a signal after the dispatch
    /// can belong to it.
    pub(crate) fn arm(&self) {
        self.subscription.take();
        self.seen.borrow_mut().clear();
    }

    fn drain(&self) -> usize {
        let fresh: Vec<u32> = self
            .subscription
            .take()
            .iter()
            .filter_map(|message| invoked_by(message, &self.owners))
            .collect();
        let count = fresh.len();
        self.seen.borrow_mut().extend(fresh);
        count
    }

    fn owner_unchanged(&self) -> bool {
        Deadline::detached_after(OWNER_READ_MS)
            .and_then(|deadline| {
                within(deadline, async {
                    owners_of(&self.connection)
                        .await
                        .map_err(|error| classify(&error))
                })
            })
            .is_ok_and(|owners| owners == self.owners)
    }

    /// The ids of the signals seen, once nothing more arrived for
    /// `QUIET_AFTER_SIGNAL` after a first one or the budget ended. The budget
    /// bounds the wait; the operation deadline never does.
    pub(crate) fn finish(mut self, budget: Duration) -> Vec<u32> {
        let started = Instant::now();
        self.drain();
        loop {
            let left = budget.saturating_sub(started.elapsed());
            let wait = if self.seen.borrow().is_empty() {
                left
            } else {
                left.min(QUIET_AFTER_SIGNAL)
            };
            let Ok(deadline) = Deadline::detached_after(wait.as_millis() as u64) else {
                break;
            };
            if wait.is_zero() {
                break;
            }
            let waited = Instant::now();
            if self.subscription.wait(deadline).is_err() {
                break;
            }
            let fresh = self.drain();
            if fresh == 0 && waited.elapsed() + Duration::from_millis(5) >= wait {
                break;
            }
        }
        let seen = self.seen.take();
        if self.owner_unchanged() {
            seen
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
#[path = "signal_tests.rs"]
mod tests;
