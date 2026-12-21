//! The physical leg of an action that reaches no semantic route: global
//! press, keys, a click or a wheel scroll, or the refusal that sends nothing.

use agent_desktop_core::{
    Action, AdapterError, DeliverySemantics, Direction, ErrorCode, MouseButton,
};
use serde_json::json;

pub(crate) enum Leg {
    GlobalPress,
    Keys,
    Click(MouseButton, u32),
    Scroll(Direction, u32),
}

pub(crate) fn leg_of(action: &Action, has_element: bool) -> Result<Leg, AdapterError> {
    match (action, has_element) {
        (Action::PressKey(_), false) => Ok(Leg::GlobalPress),
        (Action::KeyDown(_) | Action::KeyUp(_) | Action::Hover | Action::Drag(_), _) => {
            Err(adapter_level_rejection(action.name()))
        }
        (_, false) => Err(missing_element(action.name())),
        (Action::TypeText(_) | Action::PressKey(_), true) => Ok(Leg::Keys),
        (Action::Click, true) => Ok(Leg::Click(MouseButton::Left, 1)),
        (Action::DoubleClick, true) => Ok(Leg::Click(MouseButton::Left, 2)),
        (Action::TripleClick, true) => Ok(Leg::Click(MouseButton::Left, 3)),
        (Action::RightClick, true) => Ok(Leg::Click(MouseButton::Right, 1)),
        (Action::Scroll(direction, amount), true) => Ok(Leg::Scroll(direction.clone(), *amount)),
        (other, true) => Err(unsupported_action(other.name())),
    }
}

fn adapter_level_rejection(label: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("{label} requires adapter-level handling, not element action"),
    )
    .with_suggestion(
        "Use the top-level command (e.g. 'hover', 'drag', 'press') instead of targeting an element.",
    )
    .with_details(json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn unsupported_action(label: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("{label} has no physical delivery on Linux"),
    )
    .with_details(json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn missing_element(label: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        format!("{label} needs a target element for physical delivery"),
    )
    .with_details(json!({ "physical_delivery_started": false }))
    .with_disposition(DeliverySemantics::not_delivered())
}
