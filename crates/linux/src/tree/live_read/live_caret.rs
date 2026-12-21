//! The typing caret of a text node on screen. An X11 toolkit that reports
//! global positions places it in screen coordinates; any other session has none.
use agent_desktop_core::{AdapterError, Deadline, NativeHandle, Rect};

use super::live_offscreen::global_position;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::tree::atspi_element;
use crate::tree::capabilities::text_selection::read_caret;

/// The screen rectangle of the insertion point of the text node `handle`
/// names. `None` when the node places no caret or nothing places its window.
pub(crate) fn get_insertion_caret(
    bus: &SharedBus,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<Rect>, AdapterError> {
    let connection = bus.get(deadline)?.inner().clone();
    let element = atspi_element(handle)?;
    let caret = match SessionCapabilities::current().desktop() {
        DesktopTransport::Wayland(_) => None,
        DesktopTransport::X11Native(_) if global_position(bus, element, deadline) => {
            read_caret(&connection, element, deadline)?
        }
        DesktopTransport::X11Native(_) | DesktopTransport::BusOnly(_) => None,
    };
    Ok(caret.map(Rect::from))
}
