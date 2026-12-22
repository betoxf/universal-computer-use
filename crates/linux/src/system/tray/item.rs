use super::{TrayTarget, call};
use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use std::collections::HashMap;
use zbus::Connection;
use zbus::zvariant::{OwnedValue, Value};

pub(super) const ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";
const READ_PROPERTIES: &[&str] = &["Title", "Status", "Menu"];
const NO_MENU: &str = "/NO_DBUSMENU";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ItemEvidence {
    pub(super) title: String,
    pub(super) passive: bool,
    pub(super) menu: Option<String>,
    pub(super) methods: Vec<String>,
}

fn text(value: &OwnedValue) -> Option<String> {
    match &**value {
        Value::Str(text) => Some(text.as_str().to_owned()),
        Value::ObjectPath(path) => Some(path.as_str().to_owned()),
        _ => None,
    }
}

fn from_map(map: &HashMap<String, OwnedValue>, methods: Vec<String>) -> ItemEvidence {
    let read = |key: &str| map.get(key).and_then(text);
    ItemEvidence {
        title: read("Title").unwrap_or_default(),
        passive: read("Status").as_deref() == Some("Passive"),
        menu: read("Menu").filter(|path| path.starts_with('/') && path != NO_MENU),
        methods,
    }
}

pub(super) fn read(
    connection: &Connection,
    target: &TrayTarget,
    deadline: Deadline,
) -> Result<ItemEvidence, AdapterError> {
    let props = call::properties(
        connection,
        call::Endpoint {
            destination: &target.owner,
            path: &target.object_path,
            interface: ITEM_INTERFACE,
        },
        READ_PROPERTIES,
        deadline,
    )
    .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?;
    if !matches!(
        props.get("Status").and_then(text).as_deref(),
        Some("Active" | "Passive" | "NeedsAttention")
    ) {
        return Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            "Tray item Status is unavailable or invalid",
        )
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    let methods = item_methods(
        &call::introspect(connection, &target.owner, &target.object_path, deadline)
            .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))?,
    );
    Ok(from_map(&props, methods))
}

const ITEM_SUFFIX: &str = "StatusNotifierItem";

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!("{name}=\"");
    let start = tag.find(&marker)? + marker.len();
    let rest = &tag[start..];
    Some(&rest[..rest.find('"')?])
}

/// The method names an item lists on its status notifier interface, read from
/// introspection XML. Methods of other interfaces are not the item's.
pub(crate) fn item_methods(xml: &str) -> Vec<String> {
    let mut methods = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<interface ") {
        let block = &rest[start..];
        let end = block.find("</interface>").unwrap_or(block.len());
        let body = &block[..end];
        let tag = &body[..body.find('>').unwrap_or(body.len())];
        if attribute(tag, "name").is_some_and(|name| name.ends_with(ITEM_SUFFIX)) {
            let mut scan = body;
            while let Some(at) = scan.find("<method ") {
                scan = &scan[at + "<method ".len()..];
                let tag = &scan[..scan.find('>').unwrap_or(scan.len())];
                if let Some(name) = attribute(tag, "name") {
                    methods.push(name.to_owned());
                }
            }
        }
        rest = &block[end..];
    }
    methods
}

#[cfg(test)]
#[path = "introspect_tests.rs"]
mod introspect_tests;
#[cfg(test)]
#[path = "item_tests.rs"]
mod tests;
