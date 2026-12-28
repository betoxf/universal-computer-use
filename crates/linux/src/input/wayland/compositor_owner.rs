//! Proof that the owner of the compositor input service is the compositor of
//! this session. Any process of the user can claim a name on the session bus,
//! and the owner of the input service receives every key typed through it, so
//! the owner is trusted only when the session proves it serves the display.

use agent_desktop_core::{AdapterError, Deadline};
use serde_json::json;

use super::desktop_error::semantic_action_refusal;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::protected::is_display_owner;

/// Refuses unless `owner`, the process that owns `service`, is proven to serve
/// the display of this session: the peer the kernel attests on the display
/// socket, the listener that socket's table names in its own namespace, or on
/// X11 the window manager. An owner the session cannot prove refuses too,
/// because an input service that is not the compositor receives every key
/// typed through it.
pub(super) fn require_compositor(
    service: &str,
    owner: u32,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let caps = SessionCapabilities::current();
    if is_display_owner(&caps, owner, deadline).unwrap_or(false) {
        return Ok(());
    }
    Err(semantic_action_refusal(format!(
        "The owner of {service} is not the compositor that serves this session, so no key was sent to it"
    ))
    .with_details(json!({
        "cause": "input_service_not_compositor",
        "backend": service,
        "owner_pid": owner,
        "physical_delivery_started": false,
    })))
}

#[cfg(test)]
#[path = "compositor_owner_tests.rs"]
mod tests;
