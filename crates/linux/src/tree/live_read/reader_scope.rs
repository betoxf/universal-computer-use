use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, NativeHandle};

use super::BusReader;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::{ReadPurpose, atspi_element};

pub(crate) fn with_reader<'a, T>(
    (bus, caps): (&'a SharedBus, Option<&'a Arc<SessionCapabilities>>),
    handle: &NativeHandle,
    deadline: Deadline,
    purpose: ReadPurpose,
    project: impl FnOnce(&mut BusReader<'_>, &NativeHandle) -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    atspi_element(handle)?;
    let connection = bus.get(deadline)?.inner().clone();
    let mut reader = BusReader {
        bus,
        caps,
        connection: &connection,
        deadline,
        purpose,
    };
    project(&mut reader, handle)
}
