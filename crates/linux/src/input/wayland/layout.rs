use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::virtual_keymap::{modifier_of, stroke_for_keysym};
use crate::input::keyboard::keysym_step::KeysymStep;

const PRINTABLE_ASCII: std::ops::RangeInclusive<u32> = 0x20..=0x7e;
const FUNCTION_KEYS: std::ops::RangeInclusive<u32> = 0xfe00..=0xffff;
const FIRST_VENDOR_KEYSYM: u32 = 0x1008_ff00;

/// Whether the compositor's keysym route can produce `keysym` on the session
/// keymap. Measured on a US layout: printable ASCII at either shift level and
/// the function and modifier keys are delivered, while Latin-1 letters, the
/// euro sign and Unicode-form keysyms are accepted by the call and then
/// dropped without an event.
pub(crate) fn reachable(keysym: u32) -> bool {
    PRINTABLE_ASCII.contains(&keysym)
        || FUNCTION_KEYS.contains(&keysym)
        || keysym >= FIRST_VENDOR_KEYSYM
}

pub(crate) fn refuse_unreachable(keys: &[KeysymStep]) -> Result<(), AdapterError> {
    if keys.iter().all(|key| reachable(key.keysym)) {
        return Ok(());
    }
    Err(outside_layout_error())
}

/// The keys the virtual keyboard's embedded map can produce: a modifier is
/// state, any other key needs a stroke on the map. A key outside it is refused
/// before any edge, or the call would send its lead and then fail.
pub(crate) fn refuse_unmapped(keys: &[KeysymStep]) -> Result<(), AdapterError> {
    let mapped = |keysym: u32| modifier_of(keysym).is_some() || stroke_for_keysym(keysym).is_some();
    if keys.iter().all(|key| mapped(key.keysym)) {
        return Ok(());
    }
    Err(outside_layout_error())
}

pub(crate) fn outside_layout_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "A character in the text is outside the layout of the Wayland session keyboard",
    )
    .with_suggestion("Use the semantic set-value on the element instead of typing the text")
    .with_details(json!({
        "physical_delivery_started": false,
        "cause": "character_outside_layout",
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
