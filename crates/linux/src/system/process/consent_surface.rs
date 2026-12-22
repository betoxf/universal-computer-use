//! Consent surfaces: the dialogs of a desktop portal backend, which ask the
//! person at the desktop, not the agent, to allow a screenshot, a screen cast
//! or another request. An agent that answered one would grant itself what the
//! person was asked. A backend is known by the name it owns on the session
//! bus, so the check reads bus ownership and pids, never an app or window name.
//! Where the input recipient cannot be proven, delivery refuses while a
//! backend process shows a frame, any frontend or backend request is pending,
//! or consent this tool started is pending. The shell may draw consent without
//! any backend frame. Request ownership and application focus do not identify
//! the request type, so even a long-lived inhibit request blocks unproven input.

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode, Point};
use serde_json::json;

use crate::system::SharedBus;
use crate::system::bus::session_bus::SessionBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::registry::read_registry_query;
use crate::system::registry::registry_app::AppQuery;
use crate::system::x11::control::{keyboard_recipient_proven, pointer_ungrabbed};
use crate::system::x11::stacking::read_client_stack;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{ClientList, DisplayReader, X11Client, X11Read};
use crate::system::{NAME_HAS_NO_OWNER, owner_process_id, within};
use crate::tree::vocabulary::states::{SHOWING, StateBits};
use crate::tree::{AtspiElement, Field, list_children, read_node};

#[path = "consent_requests.rs"]
mod requests;

use requests::{has_own_pending_request, has_pending_request, request_sender};

#[cfg(test)]
use requests::{introspection_child_names, introspection_has_children};

const PORTAL_BACKEND_PREFIX: &str = "org.freedesktop.impl.portal.desktop.";
const PORTAL_FRONTEND: &str = "org.freedesktop.portal.Desktop";
const BUS_DAEMON: &str = "org.freedesktop.DBus";

async fn owned_names(connection: &zbus::Connection) -> Result<Vec<String>, zbus::Error> {
    connection
        .call_method(
            Some(BUS_DAEMON),
            "/org/freedesktop/DBus",
            Some(BUS_DAEMON),
            "ListNames",
            &(),
        )
        .await?
        .body()
        .deserialize()
}

async fn backend_names(connection: &zbus::Connection) -> Result<Vec<String>, zbus::Error> {
    Ok(owned_names(connection)
        .await?
        .into_iter()
        .filter(|name| name.starts_with(PORTAL_BACKEND_PREFIX))
        .collect())
}

async fn backend_owners(connection: &zbus::Connection) -> Result<Vec<(String, u32)>, zbus::Error> {
    let mut owners = Vec::new();
    for name in backend_names(connection).await? {
        match owner_process_id(connection, &name).await {
            Ok(owner) => owners.push((name, owner)),
            Err(zbus::Error::MethodError(error, _, _)) if error.as_str() == NAME_HAS_NO_OWNER => {}
            Err(error) => return Err(error),
        }
    }
    Ok(owners)
}

fn unread(error: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The session bus did not say whether the target window is a consent dialog, so nothing was sent",
    )
    .with_platform_detail(error.to_string())
    .with_suggestion("Retry once the session bus answers")
    .with_details(json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn refusal(pid: u32, backend: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "The target window is a consent dialog of a desktop portal. The person at the desktop answers it, so no input was sent to it",
    )
    .with_suggestion(
        "Ask the user to answer the dialog; no flag lets agent-desktop answer it. Reading the dialog stays allowed",
    )
    .with_details(json!({
        "kind": "consent_surface",
        "pid": pid,
        "bus_name": backend,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn unproven_refusal(backend: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "The target window cannot be proven not to be a consent dialog, and a desktop portal may be showing one. The person at the desktop answers consent dialogs, so no input was sent",
    )
    .with_suggestion(
        "Ask the user to answer any open portal dialog, then retry. No flag lets agent-desktop answer it. Reading the dialog stays allowed",
    )
    .with_details(json!({
        "kind": "consent_surface",
        "bus_name": backend,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The session bus and its portal backend owners, read before the focus the
/// keyboard decision rests on.
struct Consent {
    connection: zbus::Connection,
    owners: Vec<(String, u32)>,
}

impl Consent {
    fn read(deadline: Deadline) -> Result<Self, AdapterError> {
        let connection = SessionBus::get(deadline).map_err(unread)?;
        let owners = within(deadline, async {
            backend_owners(&connection).await.map_err(unread)
        })?;
        Ok(Self { connection, owners })
    }

    fn refuse_pid(&self, pid: u32) -> Result<(), AdapterError> {
        match self.owners.iter().find(|(_, owner)| *owner == pid) {
            Some((name, _)) => Err(refusal(pid, name)),
            None => Ok(()),
        }
    }

    /// Refuses an unproven recipient while a consent dialog may be up: a
    /// backend shows a frame or holds a pending request, or a foreign request
    /// is waiting. The focus that tells a foreign request apart is read here,
    /// after every bus read the answer rests on.
    fn refuse_may_show(&self, deadline: Deadline) -> Result<(), AdapterError> {
        if crate::system::permissions::grant_token::token_dir()
            .as_deref()
            .is_some_and(|dir| {
                crate::system::permissions::consent_record::pending_alive(
                    dir,
                    crate::system::permissions::consent_record::now_ms(),
                )
            })
        {
            return Err(unproven_refusal(PORTAL_FRONTEND));
        }
        if let Some(own) = self.connection.unique_name() {
            let sender = request_sender(own);
            let own_pending = within(deadline, async {
                has_own_pending_request(&self.connection, PORTAL_FRONTEND, &sender)
                    .await
                    .map_err(unread)
            })?;
            if own_pending {
                return Err(unproven_refusal(PORTAL_FRONTEND));
            }
        }
        let any_frontend = within(deadline, async {
            has_pending_request(&self.connection, PORTAL_FRONTEND)
                .await
                .map_err(unread)
        })?;
        if any_frontend {
            return Err(unproven_refusal(PORTAL_FRONTEND));
        }
        for (name, pid) in &self.owners {
            let shown = match shows_frame(*pid, deadline).map_err(|error| unread(error.message))? {
                Some(true) => true,
                Some(false) | None => within(deadline, async {
                    has_pending_request(&self.connection, name)
                        .await
                        .map_err(unread)
                })?,
            };
            if shown {
                return Err(unproven_refusal(name));
            }
        }
        Ok(())
    }
}

/// Refuses input to a window of `pid` when that process owns a portal
/// backend name on the session bus. A bus that cannot be read refuses too:
/// it cannot prove the window is not a consent dialog.
pub(crate) fn refuse_consent_surface(pid: u32, deadline: Deadline) -> Result<(), AdapterError> {
    Consent::read(deadline)?.refuse_pid(pid)
}

/// Whether any frame is SHOWING from the frame states: `Some(true)` for a
/// showing frame, `Some(false)` when every state was read and none is showing,
/// `None` when a state was absent or unreadable.
fn any_frame_showing<'a>(frames: impl IntoIterator<Item = &'a Field<Vec<u32>>>) -> Option<bool> {
    let mut unknown = false;
    for states in frames {
        match states {
            Field::Present(words) if StateBits::new(words).has(SHOWING) => return Some(true),
            Field::Present(_) => {}
            Field::Absent | Field::NotRequested | Field::Failed(_) => unknown = true,
        }
    }
    if unknown { None } else { Some(false) }
}

/// Whether process `pid` shows a frame on the accessibility bus: `Some(true)`
/// when a frame of its application is SHOWING, `Some(false)` when every frame
/// state was read and none is showing, `None` when it is not there or a frame
/// state was unreadable.
fn shows_frame(pid: u32, deadline: Deadline) -> Result<Option<bool>, AdapterError> {
    let bus = SharedBus::default();
    let query = AppQuery {
        pid: Some(pid),
        select: &|_| true,
        enrich: false,
    };
    let Some(app) = read_registry_query(&bus, &query, deadline)?
        .apps
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let connection = bus.get(deadline)?;
    let states = within(deadline, async {
        let mut states = Vec::new();
        for (bus_name, path) in list_children(connection.inner(), &app.root).await? {
            let frame =
                read_node(connection.inner(), &AtspiElement::new(bus_name, path, pid)).await?;
            states.push(frame.traits.states);
        }
        Ok(states)
    })?;
    Ok(any_frame_showing(states.iter()))
}

fn client_list(caps: &SessionCapabilities, deadline: Deadline) -> Option<ClientList> {
    if caps.wayland_desktop()
        || crate::system::x11::control::xwayland_probe(caps, deadline) != Some(false)
    {
        return None;
    }
    match DisplayReader::new(caps).clients_within(deadline) {
        X11Read::Ready(list) => Some(list),
        _ => None,
    }
}

fn frame_holds(client: &X11Client, point: &Point) -> bool {
    let Some(bounds) = client.bounds else {
        return false;
    };
    let frame = client.extents.unwrap_or_default();
    let left = f64::from(bounds.x) - f64::from(frame.left);
    let top = f64::from(bounds.y) - f64::from(frame.top);
    let right = f64::from(bounds.x + bounds.width) + f64::from(frame.right);
    let bottom = f64::from(bounds.y + bounds.height) + f64::from(frame.bottom);
    (left..right).contains(&point.x) && (top..bottom).contains(&point.y)
}

/// The topmost shown client whose frame holds `point`, top first in `stack`.
fn topmost_at<'a>(list: &'a ClientList, stack: &[u32], point: &Point) -> Option<&'a X11Client> {
    stack
        .iter()
        .rev()
        .filter_map(|id| list.clients.iter().find(|client| client.id == *id))
        .find(|client| !client.hidden && frame_holds(client, point))
}

/// Who owns the focused window, as far as the desktop can say.
enum Focus {
    Owner(u32),
    Unproven,
}

fn focus_of(caps: &SessionCapabilities, deadline: Deadline) -> Focus {
    let Some(list) = client_list(caps, deadline) else {
        return Focus::Unproven;
    };
    let Some(active) = list.active else {
        return Focus::Unproven;
    };
    match list
        .clients
        .iter()
        .find(|client| client.id == active)
        .and_then(|client| client.pid)
    {
        Some(pid) if keyboard_recipient_proven(caps, active, deadline) => Focus::Owner(pid),
        _ => Focus::Unproven,
    }
}

/// Who a point lands on: a client with a known owner, a client whose owner
/// is unknown, or no client at all.
enum Placement {
    Owner(u32),
    Unowned,
    Empty,
}

fn placement_at(list: &ClientList, stack: &[u32], point: &Point) -> Placement {
    match topmost_at(list, stack, point) {
        Some(client) => client.pid.map_or(Placement::Unowned, Placement::Owner),
        None => Placement::Empty,
    }
}

/// Refuses keys for the focused window. The session bus and every portal
/// backend owner are read first and the native focus sample after them, so a
/// focus change cannot slip behind a bus round trip; an unproven owner refuses
/// while a consent dialog may be up.
pub(crate) fn refuse_focused_consent_surface(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let consent = Consent::read(deadline)?;
    match focus_of(caps, deadline) {
        Focus::Owner(pid) => consent.refuse_pid(pid),
        Focus::Unproven => consent.refuse_may_show(deadline),
    }
}

/// The X11 client list and stacking order when they prove which window is
/// under a point: every listed client is stacked and the pointer is free.
fn proven_stack(caps: &SessionCapabilities, deadline: Deadline) -> Option<(ClientList, Vec<u32>)> {
    let list = client_list(caps, deadline)?;
    if !pointer_ungrabbed(caps, deadline) {
        return None;
    }
    let stack = read_client_stack(caps, deadline)?;
    let complete = stack.len() == list.clients.len()
        && list.clients.iter().all(|client| stack.contains(&client.id));
    complete.then_some((list, stack))
}

/// Refuses pointer input at any of `points`, each quantized to its landing pixel.
/// Portal-backend windows refuse; empty points pass; unowned or unproven points
/// refuse while a consent dialog may show.
pub(crate) fn refuse_consent_surface_at(
    caps: &SessionCapabilities,
    points: &[&Point],
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Some((list, stack)) = proven_stack(caps, deadline) else {
        return Consent::read(deadline)?.refuse_may_show(deadline);
    };
    deadline.ensure_remaining()?;
    points
        .iter()
        .map(|point| (*point).clone().pixel())
        .try_for_each(|point| match placement_at(&list, &stack, &point) {
            Placement::Owner(pid) => refuse_consent_surface(pid, deadline),
            Placement::Unowned => Consent::read(deadline)?.refuse_may_show(deadline),
            Placement::Empty => Ok(()),
        })
}

#[cfg(test)]
#[path = "consent_surface_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "consent_surface_x11_tests.rs"]
mod x11_tests;

#[cfg(test)]
#[path = "consent_surface_wiring_tests.rs"]
mod wiring_tests;

#[cfg(test)]
#[path = "consent_surface_pending_tests.rs"]
mod pending_tests;

#[cfg(test)]
#[path = "consent_surface_pixel_tests.rs"]
mod pixel_tests;
