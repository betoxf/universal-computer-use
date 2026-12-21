use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, NativeHandle};
use serde_json::json;

use super::live_judge::bounds_projection;
use super::live_project::pointer_rect;
use crate::input::wayland::desktop_error::semantic_action_refusal;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::atspi_element;
use crate::tree::live_read::reader_scope::with_reader;
use crate::tree::live_read::{BusReader, read_live};
use crate::tree::observe::node_evidence::NodeEvidence;
use crate::tree::placement::Placement;
use crate::tree::placement::transform::{Transform, Uncalibrated};
use crate::tree::properties::field::ReadPurpose;
use crate::tree::resolve::resolve_errors::window_tied;
use agent_desktop_core::Rect;

/// The refusal for a target whose window shares its title with a twin that
/// nothing tells apart, or whose scale and place could not be proved, read
/// from one node and the pointer placement. A node with a pointer rectangle
/// proves nothing. A measured window whose X11 client could not be read has
/// no origin to aim from. A native Wayland surface that reports no placement
/// at all has no position to prove either, and says so before the caller
/// spends its budget waiting for bounds that never arrive.
pub(crate) fn refusal_of(node: &NodeEvidence, placed: &Placement) -> Option<AdapterError> {
    if pointer_rect(&node.read, placed).is_some() {
        return None;
    }
    if placed.tie.is_some() {
        return Some(window_tied());
    }
    match placed.transform {
        Some(Transform::Uncalibrated(reason)) => Some(display_mapping(reason)),
        Some(Transform::Calibrated(_)) if placed.x11.is_none() && placed.popup_origin.is_none() => {
            Some(display_mapping(Uncalibrated::NoNativeEvidence))
        }
        Some(Transform::Calibrated(_)) => None,
        None if placed.wayland_unplaced => Some(display_mapping(Uncalibrated::NoNativeEvidence)),
        None => None,
    }
}

pub(crate) fn pointer_refusal_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<AdapterError>, AdapterError> {
    let node = read_live(reader, handle)?;
    let element = atspi_element(handle)?;
    if reader.global_position(element, deadline) {
        return Ok(None);
    }
    let placed = reader.pointer_placement(element, deadline);
    Ok(refusal_of(&node, &placed))
}

/// The refusal for a pointer aimed at a window whose scale or origin on the
/// display could not be proved. Nothing is sent.
pub(crate) fn display_mapping(reason: Uncalibrated) -> AdapterError {
    semantic_action_refusal(
        "The window's scale and place on the display could not be proven, so no pointer position can be proven for it",
    )
    .with_details(json!({
        "reason": "display_mapping",
        "cause": reason.as_str(),
        "physical_delivery_started": false,
    }))
}

/// The refusal for a pointer aimed through a ref at a native Wayland surface:
/// its accessibility extents are surface-local unless the frame is mapped to a
/// display window and calibrated, so no position on the layout can be proved
/// for it. Nothing is sent.
pub(crate) fn native_surface_refusal(placed: &Placement) -> Option<AdapterError> {
    if placed.x11.is_some() {
        return None;
    }
    let reason = match placed.transform {
        Some(Transform::Calibrated(_)) => return None,
        Some(Transform::Uncalibrated(reason)) => reason,
        None => Uncalibrated::NoNativeEvidence,
    };
    Some(display_mapping(reason).with_suggestion(
        "Use the semantic action on the element, click a screen point with 'mouse-click --xy', or run the app in a private session or container where the display mapping is measured",
    ))
}

/// [`pointer_refusal_via`] on the bus. A read that fails proves nothing, so it
/// answers no refusal and leaves the failure to the read that needs it.
pub(crate) fn pointer_position_refusal(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Option<AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Bounds,
        |reader, handle| pointer_refusal_via(reader, handle, deadline),
    )
    .ok()
    .flatten()
}

pub(crate) fn bounds_via(
    reader: &mut BusReader<'_>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<Rect>, AdapterError> {
    let node = read_live(reader, handle)?;
    let element = atspi_element(handle)?;
    let global = reader.global_position(element, deadline);
    let placed = if global {
        reader.transform_placement(element, deadline)
    } else {
        reader.pointer_placement(element, deadline)
    };
    Ok(bounds_projection(&node.read, &placed, global))
}

pub(crate) fn get_element_bounds(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    deadline: Deadline,
) -> Result<Option<Rect>, AdapterError> {
    with_reader(
        (bus, Some(caps)),
        handle,
        deadline,
        ReadPurpose::Bounds,
        |reader, handle| bounds_via(reader, handle, deadline),
    )
}
