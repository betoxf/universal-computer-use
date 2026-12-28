//! Which managed X client owns the popup an accessible element belongs to.

use std::sync::Arc;

use agent_desktop_core::Deadline;

use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::window::surface_share::read_surface_shared;
use crate::system::x11::popup_owner::{PopupOwner, owner_of};
use crate::tree::AtspiElement;

/// The managed client that owns the popup `element` belongs to: the unique X
/// client of its menu owner's or combo box's window, when it has one.
pub(crate) fn popup_owner(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    element: &AtspiElement,
    deadline: Deadline,
) -> PopupOwner {
    element
        .menu_owner()
        .or_else(|| element.ancestry().combo_owner())
        .and_then(|owner| {
            read_surface_shared(bus, caps, &owner, deadline)
                .ok()
                .flatten()
        })
        .and_then(|(_, state)| {
            Some(owner_of(
                state.unique_client()?,
                &state.clients,
                element.pid(),
            ))
        })
        .unwrap_or(PopupOwner::Unknown)
}
