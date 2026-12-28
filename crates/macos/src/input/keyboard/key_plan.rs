use agent_desktop_core::{AdapterError, KeyCombo, Modifier};
use core_graphics::event::CGEventFlags;

const DEVICE_LEFT_CTRL: u64 = 0x0000_0001;
const DEVICE_LEFT_SHIFT: u64 = 0x0000_0002;
const DEVICE_RIGHT_SHIFT: u64 = 0x0000_0004;
const DEVICE_LEFT_CMD: u64 = 0x0000_0008;
const DEVICE_RIGHT_CMD: u64 = 0x0000_0010;
const DEVICE_LEFT_ALT: u64 = 0x0000_0020;
const DEVICE_RIGHT_ALT: u64 = 0x0000_0040;
const DEVICE_RIGHT_CTRL: u64 = 0x0000_2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyStep {
    pub(crate) key_code: u16,
    pub(crate) down_flags: CGEventFlags,
    pub(crate) up_flags: CGEventFlags,
}

pub(crate) fn side_key(modifier: &Modifier) -> Option<(u16, CGEventFlags)> {
    let (key_code, flag, device) = match modifier {
        Modifier::LeftMeta => (55, CGEventFlags::CGEventFlagCommand, DEVICE_LEFT_CMD),
        Modifier::RightMeta => (54, CGEventFlags::CGEventFlagCommand, DEVICE_RIGHT_CMD),
        Modifier::LeftAlt => (58, CGEventFlags::CGEventFlagAlternate, DEVICE_LEFT_ALT),
        Modifier::RightAlt => (61, CGEventFlags::CGEventFlagAlternate, DEVICE_RIGHT_ALT),
        Modifier::LeftCtrl => (59, CGEventFlags::CGEventFlagControl, DEVICE_LEFT_CTRL),
        Modifier::RightCtrl => (62, CGEventFlags::CGEventFlagControl, DEVICE_RIGHT_CTRL),
        Modifier::LeftShift => (56, CGEventFlags::CGEventFlagShift, DEVICE_LEFT_SHIFT),
        Modifier::RightShift => (60, CGEventFlags::CGEventFlagShift, DEVICE_RIGHT_SHIFT),
        Modifier::Meta | Modifier::Ctrl | Modifier::Alt | Modifier::Shift => return None,
    };
    Some((key_code, flag | CGEventFlags::from_bits_retain(device)))
}

/// Refuses unsent a combo whose key has no code, without building the steps.
pub(crate) fn validate(combo: &KeyCombo) -> Result<(), AdapterError> {
    if combo.side_modifier_key().is_none() {
        crate::input::keyboard::keyboard_map::key_code(combo)?;
    }
    Ok(())
}

/// Orders the physical keys of a combo. Side-specific modifiers go down as
/// real keys, in the order the combo lists them, each carrying the flags of every key already held
/// so apps that read the device bits see the true state. Side-neutral modifiers
/// only set flags. The final key is a normal key, or the last side-specific
/// modifier when the combo holds modifiers only.
pub(crate) fn plan_steps(combo: &KeyCombo) -> Result<Vec<KeyStep>, AdapterError> {
    let key_modifier = combo.side_modifier_key();
    let neutral: Vec<Modifier> = combo
        .modifiers
        .iter()
        .filter(|modifier| !modifier.is_side_specific())
        .cloned()
        .collect();
    let base = crate::input::mouse::event_flags(&neutral);
    let mut held = base;
    let mut steps: Vec<KeyStep> = Vec::new();
    for modifier in combo.modifiers.iter().chain(key_modifier.iter()) {
        let Some((key_code, flags)) = side_key(modifier) else {
            continue;
        };
        if steps.iter().any(|step| step.key_code == key_code) {
            continue;
        }
        steps.push(KeyStep {
            key_code,
            down_flags: held | flags,
            up_flags: held,
        });
        held |= flags;
    }
    if key_modifier.is_none() {
        steps.push(KeyStep {
            key_code: crate::input::keyboard::keyboard_map::key_code(combo)?,
            down_flags: held,
            up_flags: held,
        });
    }
    Ok(steps)
}

#[cfg(test)]
#[path = "key_plan_tests.rs"]
mod tests;
