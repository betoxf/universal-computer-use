use super::call;
use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use zbus::zvariant::OwnedValue;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const REGISTERED: &str = "RegisteredStatusNotifierItems";

/// The registration strings the watcher lists, as it lists them.
pub(crate) fn registered_items(deadline: Deadline) -> Result<Vec<String>, AdapterError> {
    let connection = call::session(deadline)?;
    require_owner(call::unique_owner(&connection, WATCHER, deadline)?)?;
    let reply = call::call(
        &connection,
        call::Endpoint {
            destination: WATCHER,
            path: WATCHER_PATH,
            interface: "org.freedesktop.DBus.Properties",
        },
        "Get",
        &(WATCHER, REGISTERED),
        deadline,
    )?;
    let value: OwnedValue = reply
        .body()
        .deserialize()
        .map_err(|error| call::fault(&error))?;
    Vec::<String>::try_from(value).map_err(|error| {
        AdapterError::internal("The tray watcher's item list could not be read")
            .with_platform_detail(error.to_string())
    })
}

pub(crate) fn require(deadline: Deadline) -> Result<(), AdapterError> {
    let connection = call::session(deadline)?;
    require_owner(call::unique_owner(&connection, WATCHER, deadline)?)
}

fn require_owner(owner: Option<String>) -> Result<(), AdapterError> {
    owner.map(|_| ()).ok_or_else(watcher_absent)
}

fn watcher_absent() -> AdapterError {
    AdapterError::new(
        ErrorCode::PlatformNotSupported,
        "No system tray watcher is running in this session",
    )
    .with_suggestion("Start a tray backend providing org.kde.StatusNotifierWatcher in this session")
    .with_details(serde_json::json!({ "watcher": "absent" }))
    .with_disposition(DeliverySemantics::not_delivered())
}

const DEFAULT_PATH: &str = "/StatusNotifierItem";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registration {
    pub(crate) bus_name: String,
    pub(crate) object_path: String,
}

fn valid_bus_name(name: &str) -> bool {
    let shaped = name.starts_with(':') || name.contains('.');
    shaped
        && name.len() <= 255
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ':'))
}

fn valid_object_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && (path == "/" || !path.ends_with('/'))
        && path
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '/'))
}

fn registration(name: &str, path: &str) -> Option<Registration> {
    (valid_bus_name(name) && valid_object_path(path)).then(|| Registration {
        bus_name: name.to_owned(),
        object_path: path.to_owned(),
    })
}

pub(crate) fn parse(text: &str) -> Option<Registration> {
    let text = text.trim();
    if let Some((name, path)) = text.split_once('@') {
        return registration(name, path);
    }
    match text.find('/') {
        Some(0) => None,
        Some(split) => registration(&text[..split], &text[split..]),
        None => registration(text, DEFAULT_PATH),
    }
}

pub(crate) fn parse_all(listed: &[String]) -> Vec<Registration> {
    let mut seen: Vec<Registration> = Vec::new();
    for text in listed {
        let Some(parsed) = parse(text) else { continue };
        let duplicate = seen.iter().any(|known| {
            known.bus_name == parsed.bus_name && known.object_path == parsed.object_path
        });
        if !duplicate {
            seen.push(parsed);
        }
    }
    seen
}

#[cfg(test)]
#[path = "registration_tests.rs"]
mod registration_tests;
#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;
