use std::collections::BTreeMap;

use crate::tree::element::child_list::CHILD_LIST_LIMIT;
use agent_desktop_core::AdapterError;
use futures_util::future::{join, join4};
use zbus::export::serde::Serialize;
use zbus::zvariant::{DynamicDeserialize, DynamicType, OwnedValue};
use zbus::{Connection, Message};

use super::absence::Liveness;
use super::absence::gone_error;
use super::cell_place::{GridRead, read_grid_facts};
use super::field::ReadPurpose;
use super::interface_reads::get_interfaces;
use super::interface_reads::{read_actions, read_extents, with_desktop_fallback};
use crate::system::{ACCESSIBLE_INTERFACE, PROPERTIES_INTERFACE};
use crate::tree::element::child_view::{ChildView, child_count_of, read_child_view};
use crate::tree::{AtspiElement, ChildAddress, Field, NodeProperties, NodeTraits, RawNode};

pub(crate) const COMPONENT_INTERFACE: &str = "org.a11y.atspi.Component";
pub(in crate::tree) const NAME: &str = "Name";
const DESCRIPTION: &str = "Description";
pub(in crate::tree) const CHILD_COUNT: &str = "ChildCount";
pub(in crate::tree) const ACCESSIBLE_ID: &str = "AccessibleId";
pub(in crate::tree) const NULL_PATH: &str = "/org/a11y/atspi/null";

pub(in crate::tree) type Reply = Result<Message, zbus::Error>;

pub(in crate::tree) fn deserialize<T>(reply: Reply) -> Result<T, zbus::Error>
where
    T: for<'de> DynamicDeserialize<'de>,
{
    reply?.body().deserialize()
}

pub(crate) async fn call<B>(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
    method: &str,
    body: &B,
) -> Reply
where
    B: Serialize + DynamicType,
{
    connection
        .call_method(
            Some(element.bus_name()),
            element.path(),
            Some(interface),
            method,
            body,
        )
        .await
}

pub(in crate::tree) async fn property(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
    name: &str,
) -> Result<OwnedValue, zbus::Error> {
    deserialize(
        call(
            connection,
            element,
            PROPERTIES_INTERFACE,
            "Get",
            &(interface, name),
        )
        .await,
    )
}

pub(crate) async fn read_name(
    connection: &Connection,
    element: &AtspiElement,
) -> Option<Option<String>> {
    property(connection, element, ACCESSIBLE_INTERFACE, NAME)
        .await
        .ok()
        .map(|value| value.downcast_ref::<&str>().ok().map(str::to_owned))
}

pub(in crate::tree) fn is_null_object(bus: &str, path: &str) -> bool {
    bus.is_empty() || path == NULL_PATH
}

/// A read's outcome as a field. An error that shows the application or the
/// object gone fails the node read; any other failure, including a name from
/// the suspect family on a node that still answers, stays on its field.
pub(in crate::tree) fn field<T>(
    result: Result<T, zbus::Error>,
    liveness: Liveness,
) -> Result<Field<T>, AdapterError> {
    match result {
        Ok(value) => Ok(Field::Present(value)),
        Err(error) if crate::system::is_connection_failure(&error) => {
            Err(crate::system::classify(&error))
        }
        Err(error) => match gone_error(&error, liveness) {
            Some(gone) => Err(gone),
            None => Ok(Field::Failed(error.to_string())),
        },
    }
}

pub(in crate::tree) fn string_value(value: &OwnedValue) -> Field<String> {
    match value.downcast_ref::<&str>() {
        Ok(text) => Field::Present(text.to_owned()),
        Err(error) => Field::Failed(error.to_string()),
    }
}

pub(in crate::tree) fn count_value(value: &OwnedValue) -> Field<i32> {
    match value.downcast_ref::<i32>() {
        Ok(count) => Field::Present(count),
        Err(error) => Field::Failed(error.to_string()),
    }
}

fn read_property<T>(
    reply: Reply,
    convert: fn(&OwnedValue) -> Field<T>,
    liveness: Liveness,
) -> Result<Field<T>, AdapterError> {
    Ok(match field(deserialize::<OwnedValue>(reply), liveness)? {
        Field::Present(value) => convert(&value),
        Field::Absent => Field::Absent,
        Field::NotRequested => Field::NotRequested,
        Field::Failed(detail) => Field::Failed(detail),
    })
}

pub(in crate::tree) async fn get_one<T>(
    connection: &Connection,
    element: &AtspiElement,
    key: &'static str,
    convert: fn(&OwnedValue) -> Field<T>,
    liveness: Liveness,
) -> Result<Field<T>, AdapterError> {
    let read = field(
        property(connection, element, ACCESSIBLE_INTERFACE, key).await,
        liveness,
    )?;
    Ok(match read {
        Field::Present(value) => convert(&value),
        Field::Absent => Field::Failed(format!("Properties.Get({key}) failed")),
        Field::NotRequested => Field::NotRequested,
        Field::Failed(detail) => Field::Failed(format!("Properties.Get({key}) failed: {detail}")),
    })
}

pub(in crate::tree) fn read_children(
    reply: Reply,
    liveness: Liveness,
) -> Result<Field<Vec<ChildAddress>>, AdapterError> {
    let raw = field(
        deserialize::<Vec<(String, zbus::zvariant::OwnedObjectPath)>>(reply),
        liveness,
    )?;
    Ok(raw.map(|entries| {
        entries
            .into_iter()
            .filter(|(bus, path)| !is_null_object(bus, path.as_str()))
            .map(|(bus, path)| (bus, path.to_string()))
            .collect()
    }))
}

fn selected<T>(reply: Option<Reply>, liveness: Liveness) -> Result<Field<T>, AdapterError>
where
    T: for<'de> DynamicDeserialize<'de>,
{
    match reply {
        Some(reply) => field(deserialize(reply), liveness),
        None => Ok(Field::NotRequested),
    }
}

/// L41-7: individual property reads avoid toolkit crashes in bulk reads.
/// Reads one node. All fixed calls are in flight together; extents and
/// actions follow only when the interface list names them. The node's own
/// `GetRole` outcome, which every live node answers, decides what a failure
/// of any other call means: an error that shows the application or the object
/// gone fails the read; any other failure stays on the field it hit. The
/// second value is `Alive`, or `TimedOut` when the role call did not answer
/// in time, which says nothing about the object.
pub(crate) async fn read_node_for(
    connection: &Connection,
    element: &AtspiElement,
    purpose: ReadPurpose,
) -> Result<(RawNode, Liveness), AdapterError> {
    read_node_limited(connection, element, purpose, CHILD_LIST_LIMIT).await
}

/// Reads one node like `read_node_for`, listing its children only when it
/// reports no more than `child_limit` of them. A larger container presents
/// the part of its children that `read_child_view` names, one object at a
/// time, so no read ever asks the application for every child of a very
/// large container.
pub(crate) async fn read_node_limited(
    connection: &Connection,
    element: &AtspiElement,
    purpose: ReadPurpose,
    child_limit: usize,
) -> Result<(RawNode, Liveness), AdapterError> {
    let accessible = |method: &'static str, needed| async move {
        if needed {
            Some(call(connection, element, ACCESSIBLE_INTERFACE, method, &()).await)
        } else {
            None
        }
    };
    let (first, second) = join(
        join4(
            async {
                if purpose.identity() {
                    Some(
                        join4(
                            call(
                                connection,
                                element,
                                PROPERTIES_INTERFACE,
                                "Get",
                                &(ACCESSIBLE_INTERFACE, NAME),
                            ),
                            call(
                                connection,
                                element,
                                PROPERTIES_INTERFACE,
                                "Get",
                                &(ACCESSIBLE_INTERFACE, DESCRIPTION),
                            ),
                            call(
                                connection,
                                element,
                                PROPERTIES_INTERFACE,
                                "Get",
                                &(ACCESSIBLE_INTERFACE, CHILD_COUNT),
                            ),
                            call(
                                connection,
                                element,
                                PROPERTIES_INTERFACE,
                                "Get",
                                &(ACCESSIBLE_INTERFACE, ACCESSIBLE_ID),
                            ),
                        )
                        .await,
                    )
                } else {
                    None
                }
            },
            accessible("GetRole", true),
            accessible("GetRoleName", purpose.vocabulary()),
            accessible("GetState", purpose != ReadPurpose::Shape),
        ),
        join(
            async {
                if matches!(
                    purpose,
                    ReadPurpose::Structure | ReadPurpose::Shape | ReadPurpose::Gate
                ) {
                    None
                } else {
                    Some(get_interfaces(connection, element).await)
                }
            },
            accessible("GetAttributes", purpose.vocabulary()),
        ),
    )
    .await;
    let (properties, role, role_name, state) = first;
    let (interfaces, attributes) = second;
    let role = role.map(deserialize::<u32>);
    let liveness = Liveness::of(role.as_ref().and_then(|read| read.as_ref().err()));
    let mut properties = match properties {
        Some((name, description, child_count, accessible_id)) => NodeProperties {
            name: read_property(name, string_value, liveness)?,
            description: read_property(description, string_value, liveness)?,
            child_count: read_property(child_count, count_value, liveness)?,
            accessible_id: read_property(accessible_id, string_value, liveness)?,
            grid: GridRead::default(),
        },
        None => {
            let mut properties = NodeProperties::not_requested();
            if matches!(purpose, ReadPurpose::Frame | ReadPurpose::Structure) {
                properties.name =
                    get_one(connection, element, NAME, string_value, liveness).await?;
            }
            properties
        }
    };
    let interfaces = match interfaces {
        Some(read) => field(read, liveness)?,
        None => Field::NotRequested,
    };
    let (extents, actions, view, facts) = join4(
        async {
            if purpose.bounds() {
                let screen = read_extents(connection, element, &interfaces, liveness).await?;
                Ok::<_, AdapterError>(if purpose == ReadPurpose::Frame {
                    with_desktop_fallback(connection, element, screen).await
                } else {
                    screen
                })
            } else {
                Ok(Field::NotRequested)
            }
        },
        async {
            if purpose.actions() {
                read_actions(connection, element, &interfaces, liveness).await
            } else {
                Ok(Field::NotRequested)
            }
        },
        async {
            if purpose.children() {
                let count = child_count_of(connection, element, &properties, liveness).await?;
                read_child_view(
                    connection,
                    element,
                    &count,
                    &interfaces,
                    child_limit,
                    liveness,
                )
                .await
            } else {
                Ok(ChildView::not_requested())
            }
        },
        async {
            if purpose.identity() {
                read_grid_facts(
                    connection,
                    element,
                    &interfaces,
                    properties.name.is_blank(),
                    liveness,
                )
                .await
            } else {
                Ok(GridRead::default())
            }
        },
    )
    .await;
    let view = view?;
    properties.grid = GridRead {
        slots: view.slots,
        ..facts?
    };
    let node = RawNode {
        element: element.clone(),
        properties,
        traits: NodeTraits {
            role: role.map_or_else(
                || Ok(Field::Failed("role not read".to_owned())),
                |read| field(read, liveness),
            )?,
            role_name: selected(role_name, liveness)?,
            states: selected(state, liveness)?,
            interfaces,
        },
        attributes: selected::<BTreeMap<String, String>>(attributes, liveness)?,
        extents: extents?,
        actions: actions?,
        children: view.children,
    };
    Ok((node, liveness))
}

pub(crate) async fn read_node(
    connection: &Connection,
    element: &AtspiElement,
) -> Result<RawNode, AdapterError> {
    read_node_for(connection, element, ReadPurpose::Snapshot)
        .await
        .map(|(node, _)| node)
}

#[cfg(test)]
#[path = "node_read_tests.rs"]
mod tests;
