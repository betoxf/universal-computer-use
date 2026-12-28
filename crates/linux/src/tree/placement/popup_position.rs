use agent_desktop_core::{AdapterError, Deadline, NativeHandle};

use crate::tree::atspi_element;
use crate::tree::live_read::live_project::{live_bounds, pointer_rect};
use crate::tree::live_read::{BusReader, read_live};
use crate::tree::observe::node_evidence::NodeEvidence;
use crate::tree::placement::Placement;

/// What a search for the screen position of a popup item found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupPosition {
    Placed,
    /// The popup's window and the item's place in it were read, and no
    /// viewable window answers for the popup: it is closed.
    Unmapped,
    /// Nothing places this popup, or what places it could not be read, so the
    /// lack of a position says nothing about whether it is open.
    Unplaceable,
}

/// Where a popup item sits, from one node read, whether the toolkit reports
/// global positions, and the placement read for it when it does not.
pub(crate) fn position_of(node: &NodeEvidence, global: bool, placed: &Placement) -> PopupPosition {
    if global {
        return if live_bounds(&node.read).is_some() {
            PopupPosition::Placed
        } else {
            PopupPosition::Unplaceable
        };
    }
    let unread = placed.node.is_none() || placed.frame.is_none();
    match pointer_rect(&node.read, placed) {
        Some(_) => PopupPosition::Placed,
        None if placed.wayland_unplaced || unread => PopupPosition::Unplaceable,
        None => PopupPosition::Unmapped,
    }
}

/// Looks once for the screen position of a popup item.
pub(crate) fn popup_position_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<PopupPosition, AdapterError> {
    let node = read_live(reader, handle)?;
    let element = atspi_element(handle)?;
    let global = reader.global_position(element, deadline);
    let placed = if global {
        Placement::default()
    } else {
        reader.placement(element, deadline)
    };
    Ok(position_of(&node, global, &placed))
}

#[cfg(test)]
#[path = "popup_position_tests.rs"]
mod tests;
