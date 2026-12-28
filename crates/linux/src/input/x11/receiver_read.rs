use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

/// Where the X input focus sits against the client a window-scoped burst is
/// meant for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receiver {
    InTarget,
    Elsewhere,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiverRead {
    pub(crate) active: Option<u32>,
    pub(crate) receiver: Receiver,
}

impl ReceiverRead {
    pub(crate) fn holds(&self, client: u32) -> bool {
        self.active == Some(client) && self.receiver == Receiver::InTarget
    }
}

pub(crate) fn window_focus_refusal(named: serde_json::Value) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The named window does not hold keyboard focus, so no key was sent",
    )
    .with_details(json!({
        "check": "window_active",
        "cause": "exact_window_focus_unconfirmed",
        "physical_delivery_started": false,
    }))
    .with_details(named)
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn refused_before(client: u32, read: &ReceiverRead) -> AdapterError {
    window_focus_refusal(json!({
        "client": client,
        "active_client": read.active,
    }))
}

pub(crate) fn changed_after(client: u32, read: &ReceiverRead) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The keyboard focus left the named window while the keys were sent",
    )
    .with_details(json!({
        "cause": "receiver_changed",
        "client": client,
        "active_client": read.active,
        "physical_delivery_started": true,
    }))
    .with_disposition(DeliverySemantics::uncertain())
}
