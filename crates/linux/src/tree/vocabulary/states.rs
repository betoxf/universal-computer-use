use super::role_numbers::{
    PASSWORD_TEXT, PUSH_BUTTON, PUSH_BUTTON_MENU, TOGGLE_BUTTON, carries_checked,
};
use crate::tree::Field;
use agent_desktop_core::LocatorField;
use agent_desktop_core::tree::state;

const UNGATED: [(u32, &str); 9] = [
    (FOCUSED, state::FOCUSED),
    (SELECTED, state::SELECTED),
    (EXPANDED, state::EXPANDED),
    (REQUIRED, state::REQUIRED),
    (READ_ONLY, state::READONLY),
    (MODAL, state::MODAL),
    (BUSY, state::BUSY),
    (MULTISELECTABLE, state::MULTISELECTABLE),
    (HAS_POPUP, state::HASPOPUP),
];

fn can_be_pressed(role: u32) -> bool {
    matches!(role, PUSH_BUTTON | PUSH_BUTTON_MENU)
}

/// Resolves the canonical state tokens from the state bit words and the role
/// number. Every token is a positive claim from a bit that is set, except
/// `collapsed`, which is an expandable node without `EXPANDED`; the one
/// negative, `disabled`, needs a successful state read with neither `ENABLED`
/// nor `SENSITIVE` set, because GTK4 never sets `ENABLED`, and never for a
/// read-only node, because Chromium leaves both bits unset on a read-only
/// input that is enabled. The result is
/// unknown when the state read or the role read failed, since the role
/// decides `secure` and which toggle bits count.
pub(crate) fn resolve_states(
    role: &Field<u32>,
    words: &Field<Vec<u32>>,
) -> LocatorField<Vec<String>> {
    let (Some(role), Some(words)) = (role.present(), words.present()) else {
        return LocatorField::Unknown;
    };
    let bits = StateBits::new(words);
    let mut tokens = Vec::new();
    if bits.is_disabled() {
        tokens.push(state::DISABLED);
    }
    if *role == PASSWORD_TEXT {
        tokens.push(state::SECURE);
    }
    for (bit, token) in UNGATED {
        if bits.has(bit) {
            tokens.push(token);
        }
    }
    if bits.has(EXPANDABLE) && !bits.has(EXPANDED) {
        tokens.push(state::COLLAPSED);
    }
    if bits.has(INVALID_ENTRY) {
        tokens.push(state::INVALID);
    }
    if carries_checked(*role) || bits.has(CHECKABLE) || bits.has(CHECKED) {
        let on = bits.has(CHECKED) || (*role == TOGGLE_BUTTON && bits.has(PRESSED));
        if on {
            tokens.push(state::CHECKED);
        }
        if bits.has(INDETERMINATE) {
            tokens.push(state::INDETERMINATE);
        }
    }
    if can_be_pressed(*role) && bits.has(PRESSED) {
        tokens.push(state::PRESSED);
    }
    LocatorField::Known(tokens.into_iter().map(str::to_owned).collect())
}

pub(crate) const ACTIVE: u32 = 1;
pub(crate) const BUSY: u32 = 3;
pub(crate) const CHECKED: u32 = 4;
pub(crate) const EDITABLE: u32 = 7;
pub(crate) const ENABLED: u32 = 8;
pub(crate) const EXPANDABLE: u32 = 9;
pub(crate) const EXPANDED: u32 = 10;
pub(crate) const FOCUSABLE: u32 = 11;
pub(crate) const FOCUSED: u32 = 12;
pub(crate) const ICONIFIED: u32 = 15;
pub(crate) const MODAL: u32 = 16;
pub(crate) const MULTISELECTABLE: u32 = 18;
pub(crate) const PRESSED: u32 = 20;
pub(crate) const SELECTED: u32 = 23;
pub(crate) const SELECTABLE: u32 = 22;
pub(crate) const SENSITIVE: u32 = 24;
pub(crate) const SHOWING: u32 = 25;
pub(crate) const TRANSIENT: u32 = 28;
pub(crate) const HORIZONTAL: u32 = 14;
pub(crate) const VERTICAL: u32 = 29;
pub(crate) const VISIBLE: u32 = 30;
pub(crate) const INDETERMINATE: u32 = 32;
pub(crate) const REQUIRED: u32 = 33;
pub(crate) const INVALID_ENTRY: u32 = 36;
pub(crate) const HAS_POPUP: u32 = 42;
pub(crate) const CHECKABLE: u32 = 41;
pub(crate) const READ_ONLY: u32 = 43;

/// The AT-SPI state set as the bus delivers it: bit `n` is bit `n % 32` of
/// word `n / 32`, the low word first.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StateBits<'a>(&'a [u32]);

impl Field<Vec<u32>> {
    pub(crate) fn state_bits(&self) -> Option<StateBits<'_>> {
        self.present().map(|words| StateBits::new(words))
    }
}

impl<'a> StateBits<'a> {
    pub(crate) fn new(words: &'a [u32]) -> Self {
        Self(words)
    }

    pub(crate) fn has(&self, bit: u32) -> bool {
        self.0
            .get((bit / 32) as usize)
            .is_some_and(|word| word & (1 << (bit % 32)) != 0)
    }

    pub(crate) fn is_disabled(&self) -> bool {
        !self.has(ENABLED) && !self.has(SENSITIVE) && !self.has(READ_ONLY)
    }
}

#[cfg(test)]
#[path = "states_tests.rs"]
mod states_tests;
