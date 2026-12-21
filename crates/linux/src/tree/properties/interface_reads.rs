use super::absence::Liveness;
use super::node_read::{COMPONENT_INTERFACE, Reply, call, deserialize, field};
use crate::system::bus::bus_slice::within_slice;
use crate::system::{ACCESSIBLE_INTERFACE, PROPERTIES_INTERFACE};
use crate::tree::placement::extents::aimable;
use crate::tree::{AtspiElement, Extents, Field};
use agent_desktop_core::AdapterError;
use futures_util::stream::{self, StreamExt};
use std::future::Future;
use std::time::Duration;
use zbus::Connection;
use zbus::export::serde::Serialize;
use zbus::zvariant::{DynamicType, OwnedValue};

const ACTION_INTERFACE: &str = "org.a11y.atspi.Action";
const ACTION_NAMES_IN_FLIGHT: usize = 4;
const ACTION_SLICE: Duration = Duration::from_millis(300);
const MAX_INDEXED_ACTIONS: i32 = 1024;
const GET_ACTIONS_UNANSWERED: &str = "GetActions did not answer in time";
pub(in crate::tree) const SCREEN_COORDINATES: u32 = 0;
const PARENT_COORDINATES: u32 = 2;

/// `None` when the interface is advertised and its reads should go ahead.
/// When the interface list itself could not be read, nothing is known about
/// the interface, so the dependent field keeps that unknown as a failure and
/// not an absence. A list the read never asked for leaves the field
/// unrequested.
pub(in crate::tree) fn skipped_without<T>(
    interfaces: &Field<Vec<String>>,
    name: &str,
) -> Option<Field<T>> {
    match interfaces {
        Field::Present(list) if list.iter().any(|entry| entry == name) => None,
        Field::Present(_) | Field::Absent => Some(Field::Absent),
        Field::NotRequested => Some(Field::NotRequested),
        Field::Failed(detail) => Some(Field::Failed(format!(
            "interface list unavailable, {name} not checked: {detail}"
        ))),
    }
}

pub(in crate::tree) async fn read_extents(
    connection: &Connection,
    element: &AtspiElement,
    interfaces: &Field<Vec<String>>,
    liveness: Liveness,
) -> Result<Field<Extents>, AdapterError> {
    if let Some(skipped) = skipped_without(interfaces, COMPONENT_INTERFACE) {
        return Ok(skipped);
    }
    fetch_extents(connection, element, liveness).await
}

/// The one decoder of a `Component.GetExtents` reply.
pub(in crate::tree) async fn get_extents(
    connection: &Connection,
    element: &AtspiElement,
    coordinates: u32,
) -> Result<Extents, zbus::Error> {
    let reply = call(
        connection,
        element,
        COMPONENT_INTERFACE,
        "GetExtents",
        &(coordinates,),
    )
    .await;
    deserialize::<(i32, i32, i32, i32)>(reply).map(|(x, y, width, height)| Extents {
        x,
        y,
        width,
        height,
    })
}

/// The screen extents of an element already known to have the `Component`
/// interface.
pub(in crate::tree) async fn fetch_extents(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<Field<Extents>, AdapterError> {
    field(
        get_extents(connection, element, SCREEN_COORDINATES).await,
        liveness,
    )
}

/// Whether a rectangle is the negative size a toolkit answers when it has no
/// screen extents to give.
fn unreadable(rect: Extents) -> bool {
    rect.width < 0 || rect.height < 0
}

async fn parent_extents(connection: &Connection, frame: &AtspiElement) -> Option<Extents> {
    get_extents(connection, frame, PARENT_COORDINATES)
        .await
        .ok()
        .filter(|rect| aimable(*rect))
}

/// The rectangle of a top-level frame in parent coordinates, which for a frame
/// with no parent are the desktop's, when its screen extents are unreadable.
pub(in crate::tree) async fn desktop_extents(
    connection: &Connection,
    frame: &AtspiElement,
) -> Option<Extents> {
    let screen = get_extents(connection, frame, SCREEN_COORDINATES)
        .await
        .ok()?;
    if unreadable(screen) {
        parent_extents(connection, frame).await
    } else {
        None
    }
}

/// A frame's screen extents, or its desktop extents when the screen read
/// is unreadable.
pub(in crate::tree) async fn with_desktop_fallback(
    connection: &Connection,
    frame: &AtspiElement,
    screen: Field<Extents>,
) -> Field<Extents> {
    match screen {
        Field::Present(rect) if unreadable(rect) => parent_extents(connection, frame)
            .await
            .map_or(Field::Present(rect), Field::Present),
        other => other,
    }
}

async fn bounded_call<B>(
    connection: &Connection,
    element: &AtspiElement,
    method: (&str, &str),
    body: &B,
) -> Option<Reply>
where
    B: Serialize + DynamicType,
{
    within_slice(
        ACTION_SLICE,
        call(connection, element, method.0, method.1, body),
    )
    .await
}

async fn action_name(
    connection: &Connection,
    element: &AtspiElement,
    index: i32,
    listed: String,
) -> Result<Field<String>, AdapterError> {
    let reply = bounded_call(
        connection,
        element,
        (ACTION_INTERFACE, "GetName"),
        &(index,),
    )
    .await;
    match reply.map(deserialize::<String>) {
        Some(Ok(name)) if !name.is_empty() => Ok(Field::Present(name)),
        Some(Err(error)) if crate::system::is_connection_failure(&error) => {
            Err(crate::system::classify(&error))
        }
        _ => Ok(Field::Present(listed)),
    }
}

/// Reads names with at most `limit` calls in flight and stops at the first
/// outcome that is not a name. Calls still queued are never issued and the ones
/// in flight are dropped, so a failing index costs one slice and not the whole
/// sequence.
async fn bounded_names<F>(
    limit: usize,
    reads: impl IntoIterator<Item = F>,
) -> Result<Field<Vec<String>>, AdapterError>
where
    F: Future<Output = Result<Field<String>, AdapterError>>,
{
    let mut reads = stream::iter(reads).buffered(limit);
    let mut names = Vec::new();
    while let Some(read) = reads.next().await {
        match read? {
            Field::Present(name) => names.push(name),
            Field::Absent => return Ok(Field::Absent),
            Field::NotRequested => return Ok(Field::NotRequested),
            Field::Failed(detail) => return Ok(Field::Failed(detail)),
        }
    }
    Ok(Field::Present(names))
}

async fn read_listed_actions(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<Field<Vec<(String, String, String)>>, AdapterError> {
    let reply = bounded_call(connection, element, (ACTION_INTERFACE, "GetActions"), &()).await;
    match reply {
        Some(reply) => field(deserialize(reply), liveness),
        None => Ok(Field::Failed(GET_ACTIONS_UNANSWERED.to_owned())),
    }
}

async fn indexed_name(
    connection: &Connection,
    element: &AtspiElement,
    index: i32,
    liveness: Liveness,
) -> Result<Field<String>, AdapterError> {
    let reply = bounded_call(
        connection,
        element,
        (ACTION_INTERFACE, "GetName"),
        &(index,),
    )
    .await;
    match reply {
        Some(reply) => field(deserialize::<String>(reply), liveness),
        None => Ok(Field::Failed("GetName did not answer in time".to_owned())),
    }
}

/// Reads the action names by index for a node whose `GetActions` failed: the
/// count from the `NActions` property, then `GetName(i)` for each index. No
/// listed name exists to fall back on, so any unanswered read fails the field,
/// and that read stops the remaining indices before they are issued.
async fn read_indexed_actions(
    connection: &Connection,
    element: &AtspiElement,
    liveness: Liveness,
) -> Result<Field<Vec<String>>, AdapterError> {
    let reply = bounded_call(
        connection,
        element,
        (PROPERTIES_INTERFACE, "Get"),
        &(ACTION_INTERFACE, "NActions"),
    )
    .await;
    let Some(reply) = reply else {
        return Ok(Field::Failed("NActions did not answer in time".to_owned()));
    };
    let count = match field(deserialize::<OwnedValue>(reply), liveness)? {
        Field::Present(value) => match value.downcast_ref::<i32>() {
            Ok(count) if (0..=MAX_INDEXED_ACTIONS).contains(&count) => count,
            Ok(count) => {
                return Ok(Field::Failed(format!(
                    "Action.NActions out of range: {count}"
                )));
            }
            Err(error) => return Ok(Field::Failed(error.to_string())),
        },
        Field::Absent => return Ok(Field::Absent),
        Field::NotRequested => return Ok(Field::NotRequested),
        Field::Failed(detail) => return Ok(Field::Failed(detail)),
    };
    bounded_names(
        ACTION_NAMES_IN_FLIGHT,
        (0..count).map(|index| indexed_name(connection, element, index, liveness)),
    )
    .await
}

/// `GetName(i)` is the only call that returns the machine name on every
/// toolkit: `GetActions` returns empty names on Chromium and junk on Gecko.
/// `GetActions` supplies the count and the fallback for an index whose
/// `GetName` method is refused. Every call has its own slice, and the first
/// read that is not a name ends the sequence, so a node that leaves one
/// unanswered fails a field and never the walk. When `GetActions` itself fails
/// or does not answer, the count and names are read by index from `NActions`;
/// if that fails too the field keeps the `GetActions` failure. Connection loss
/// ends the read.
pub(in crate::tree) async fn read_actions(
    connection: &Connection,
    element: &AtspiElement,
    interfaces: &Field<Vec<String>>,
    liveness: Liveness,
) -> Result<Field<Vec<String>>, AdapterError> {
    if let Some(skipped) = skipped_without(interfaces, ACTION_INTERFACE) {
        return Ok(skipped);
    }
    Ok(
        match read_listed_actions(connection, element, liveness).await? {
            Field::Present(entries) => {
                bounded_names(
                    ACTION_NAMES_IN_FLIGHT,
                    entries
                        .into_iter()
                        .enumerate()
                        .map(|(index, (name, _, _))| {
                            action_name(connection, element, index as i32, name)
                        }),
                )
                .await?
            }
            Field::Absent => Field::Absent,
            Field::NotRequested => Field::NotRequested,
            Field::Failed(detail) => {
                match read_indexed_actions(connection, element, liveness).await? {
                    Field::Failed(_) => Field::Failed(detail),
                    indexed => indexed,
                }
            }
        },
    )
}

/// The one decoder of an `Accessible.GetInterfaces` reply.
pub(in crate::tree) async fn get_interfaces(
    connection: &Connection,
    element: &AtspiElement,
) -> Result<Vec<String>, zbus::Error> {
    deserialize::<Vec<String>>(
        call(
            connection,
            element,
            ACCESSIBLE_INTERFACE,
            "GetInterfaces",
            &(),
        )
        .await,
    )
}

/// Optional interfaces must be advertised before any of their methods or
/// properties are queried: unsupported calls can crash Qt's AT-SPI bridge.
pub(crate) async fn supports(
    connection: &Connection,
    element: &AtspiElement,
    interface: &str,
) -> Result<bool, zbus::Error> {
    let interfaces = get_interfaces(connection, element).await?;
    Ok(interfaces.iter().any(|name| name == interface))
}

impl Field<Vec<String>> {
    pub(crate) fn lists(&self, name: &str) -> bool {
        self.present()
            .is_some_and(|names| names.iter().any(|entry| entry == name))
    }
}

#[cfg(test)]
#[path = "interface_reads_tests.rs"]
mod interface_reads_tests;

#[cfg(test)]
#[path = "interface_support_tests.rs"]
mod interface_support_tests;
