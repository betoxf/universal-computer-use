use crate::system::{ACCESSIBLE_INTERFACE, NAME_HAS_NO_OWNER, SERVICE_UNKNOWN, within};
use agent_desktop_core::{AdapterError, ErrorCode};

use super::node_read::{call, deserialize, property, read_name};

pub(crate) const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
pub(crate) const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
pub(crate) const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";

pub(crate) fn failure_of_name(name: &str) -> Failure {
    match name {
        SERVICE_UNKNOWN | NAME_HAS_NO_OWNER => Failure::AppGone,
        UNKNOWN_OBJECT | UNKNOWN_METHOD | UNKNOWN_INTERFACE => Failure::Suspect,
        _ => Failure::Other,
    }
}

pub(crate) fn failure(error: &zbus::Error) -> Failure {
    match error {
        zbus::Error::MethodError(name, _, _) => failure_of_name(name.as_str()),
        _ if crate::system::is_timed_out(error) => Failure::TimedOut,
        _ => Failure::Other,
    }
}

pub(crate) fn read_failure(failure: Failure, liveness: Liveness) -> ReadFailure {
    match (failure, liveness) {
        (Failure::AppGone, _) | (_, Liveness::AppGone) => ReadFailure::AppGone,
        (_, Liveness::ObjectGone) => ReadFailure::ObjectGone,
        _ => ReadFailure::Failed,
    }
}

pub(crate) fn app_left(error: &zbus::Error) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppNotFound,
        "The application left the accessibility bus",
    )
    .with_platform_detail(error.to_string())
}

pub(crate) fn element_gone(error: &zbus::Error) -> AdapterError {
    AdapterError::new(
        ErrorCode::ElementNotFound,
        "The accessible object no longer exists",
    )
    .with_platform_detail(error.to_string())
}

/// The error that ends a node read when a call shows the object or its
/// application gone, or `None` when the failure stays on its field.
pub(crate) fn gone_error(error: &zbus::Error, liveness: Liveness) -> Option<AdapterError> {
    match read_failure(failure(error), liveness) {
        ReadFailure::AppGone => Some(app_left(error)),
        ReadFailure::ObjectGone => Some(element_gone(error)),
        ReadFailure::Failed => None,
    }
}

/// Whether the node's parent is absent or its readable child list no longer
/// names the node. A
/// parent or child list that cannot be read proves nothing.
pub(crate) fn listing_verdict(
    parent: Option<Option<Vec<(String, String)>>>,
    bus_name: &str,
    path: &str,
) -> bool {
    match parent {
        None | Some(None) => false,
        Some(Some(children)) => !children
            .iter()
            .any(|(name, child)| name == bus_name && child == path),
    }
}

pub(in crate::tree) fn parent_lacks(
    connection: &zbus::Connection,
    element: &crate::tree::AtspiElement,
    deadline: agent_desktop_core::Deadline,
) -> bool {
    let listing = within(deadline, async {
        Ok(parent_listing(connection, element).await)
    });
    listing.is_ok_and(|parent| listing_verdict(parent, element.bus_name(), element.path()))
}

async fn parent_listing(
    connection: &zbus::Connection,
    element: &crate::tree::AtspiElement,
) -> Option<Option<Vec<(String, String)>>> {
    let (name, path) = parent_address(connection, element).await?;
    if path == "/org/a11y/atspi/null" {
        return Some(Some(Vec::new()));
    }
    if name.is_empty() {
        return None;
    }
    let parent = crate::tree::AtspiElement::new(name, path, element.pid());
    Some(
        crate::tree::list_children(connection, &parent)
            .await
            .ok()
            .map(|children| children.into_iter().collect()),
    )
}

pub(crate) async fn parent_address(
    connection: &zbus::Connection,
    element: &crate::tree::AtspiElement,
) -> Option<(String, String)> {
    use zbus::zvariant::{Structure, Value};
    let value = property(connection, element, ACCESSIBLE_INTERFACE, "Parent")
        .await
        .ok()?;
    let structure = Structure::try_from(value).ok()?;
    match structure.fields() {
        [Value::Str(name), Value::ObjectPath(path)] => Some((name.to_string(), path.to_string())),
        _ => None,
    }
}

/// Whether one `Accessible.GetRole` on the element fails in the object-gone
/// family. Every live object of every toolkit answers `GetRole`, so only an
/// error of that family corroborates a death; an answer, a timeout, a lost
/// application and any other error corroborate nothing.
pub(crate) async fn role_shows_gone(
    connection: &zbus::Connection,
    element: &crate::tree::AtspiElement,
) -> bool {
    super::node_read::call(
        connection,
        element,
        crate::system::ACCESSIBLE_INTERFACE,
        "GetRole",
        &(),
    )
    .await
    .is_err_and(|error| error_shows_gone(&error))
}

pub(crate) fn error_shows_gone(error: &zbus::Error) -> bool {
    matches!(failure(error), Failure::Suspect)
}

/// What one failed call says on its own. The names of the suspect family are
/// answered both by destroyed objects and by live ones for interfaces they do
/// not implement (L17-2), so on their own they prove nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    AppGone,
    Suspect,
    TimedOut,
    Other,
}

/// What a failed read of one field means for the read of its node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadFailure {
    AppGone,
    ObjectGone,
    Failed,
}

/// What a node's own `Accessible.GetRole` says about it. The call is
/// implemented by every live node of every toolkit (L17-11), so its failure in
/// the suspect family is the corroboration a destroyed object needs. A
/// destroyed GTK3 or Chromium object keeps answering it for about 16 s
/// (L17-6, L17-8): an answering node is alive to its own reads only, and
/// presence is decided by the parent's child list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Liveness {
    Alive,
    TimedOut,
    ObjectGone,
    AppGone,
}

impl Liveness {
    /// The liveness a `GetRole` outcome shows: `None` when the call answered.
    pub(crate) fn of(role_error: Option<&zbus::Error>) -> Self {
        match role_error.map(failure) {
            None | Some(Failure::Other) => Self::Alive,
            Some(Failure::AppGone) => Self::AppGone,
            Some(Failure::Suspect) => Self::ObjectGone,
            Some(Failure::TimedOut) => Self::TimedOut,
        }
    }
}

/// Whether a node that still answers `GetRole` reads as a destroyed GTK3
/// object the bridge keeps for about 16 s (P5-4): an empty name and a state
/// set with no state at all (P5-19). A live hidden, insensitive and
/// unfocusable button also reads no state but keeps its name, a live nameless
/// container keeps its states, and a read that failed proves nothing.
pub(crate) fn answers_as_destroyed(name: Option<&str>, states: Option<&[u32]>) -> bool {
    name == Some("") && states.is_some_and(|words| words.iter().all(|word| *word == 0))
}

/// Reads the name and state set of `element` and judges them with
/// [`answers_as_destroyed`].
pub(crate) async fn reads_as_destroyed(
    connection: &zbus::Connection,
    element: &crate::tree::AtspiElement,
) -> bool {
    let name = read_name(connection, element);
    let states = call(connection, element, ACCESSIBLE_INTERFACE, "GetState", &());
    let (name, states) = futures_util::future::join(name, states).await;
    let name = name.flatten();
    let states = deserialize::<Vec<u32>>(states).ok();
    answers_as_destroyed(name.as_deref(), states.as_deref())
}

#[cfg(test)]
#[path = "absence_tests.rs"]
mod absence_tests;
