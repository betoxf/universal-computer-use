use agent_desktop_core::{AdapterError, Deadline};
use zbus::Connection;

use crate::system::{SharedBus, within};
use crate::tree::{AtspiElement, COMPONENT_INTERFACE, Extents};

pub(crate) const WINDOW_COORDINATES: u32 = 1;

/// One `GetExtents` in window coordinates. Unavailable or malformed geometry
/// is unknown; a lost connection ends the read.
pub(crate) async fn read_window_extents_async(
    connection: &Connection,
    element: &AtspiElement,
) -> Result<Option<Extents>, AdapterError> {
    read_extents_async(connection, element, WINDOW_COORDINATES).await
}

pub(crate) async fn read_extents_async(
    connection: &Connection,
    element: &AtspiElement,
    coordinates: u32,
) -> Result<Option<Extents>, AdapterError> {
    match crate::tree::properties::interface_reads::supports(
        connection,
        element,
        COMPONENT_INTERFACE,
    )
    .await
    {
        Ok(true) => {}
        Err(error) if crate::system::is_connection_failure(&error) => {
            return Err(crate::system::classify(&error));
        }
        _ => return Ok(None),
    }
    read_component_extents_async(connection, element, coordinates).await
}

/// One `GetExtents` on an element already known to advertise `Component`.
pub(crate) async fn read_component_extents_async(
    connection: &Connection,
    element: &AtspiElement,
    coordinates: u32,
) -> Result<Option<Extents>, AdapterError> {
    match crate::tree::properties::interface_reads::get_extents(connection, element, coordinates)
        .await
    {
        Ok(extents) => Ok(Some(extents)),
        Err(error) if crate::system::is_connection_failure(&error) => {
            Err(crate::system::classify(&error))
        }
        Err(_) => Ok(None),
    }
}

/// An element's rectangle in window coordinates, or `None` when it cannot be
/// read inside the deadline.
pub(crate) fn read_window_extents(
    bus: &SharedBus,
    element: &AtspiElement,
    deadline: Deadline,
) -> Option<Extents> {
    let connection = bus.get(deadline).ok()?;
    within(
        deadline,
        read_window_extents_async(connection.inner(), element),
    )
    .ok()
    .flatten()
}
