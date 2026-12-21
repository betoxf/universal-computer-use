//! The key of a keysym on the keymap the EIS keyboard device offers. A keysym
//! is only sent as the evdev code that keymap gives it, so no layout is
//! guessed.

use super::virtual_keymap::{KeyTable, ModifierMask, Stroke};

const LEVEL3_SHIFT: u32 = 0xfe03;
const MODIFIER_NAMES: [(u32, &str); 9] = [
    (0xffe1, "Shift_L"),
    (0xffe2, "Shift_R"),
    (0xffe3, "Control_L"),
    (0xffe4, "Control_R"),
    (0xffe9, "Alt_L"),
    (0xffea, "Alt_R"),
    (0xffeb, "Super_L"),
    (0xffec, "Super_R"),
    (LEVEL3_SHIFT, "ISO_Level3_Shift"),
];
const INSERT: u32 = 0xff63;
const FIRST_FUNCTION: u32 = 0xffbe;
const FUNCTION_KEYS: u32 = 12;

fn extra_name(keysym: u32) -> Option<String> {
    if let Some((_, name)) = MODIFIER_NAMES.iter().find(|(known, _)| *known == keysym) {
        return Some((*name).to_owned());
    }
    if keysym == INSERT {
        return Some("Insert".to_owned());
    }
    let number = keysym.checked_sub(FIRST_FUNCTION)? + 1;
    (number <= FUNCTION_KEYS).then(|| format!("F{number}"))
}

/// The evdev key and shift level that give `keysym` on the device keymap.
pub(crate) fn stroke_of(table: &KeyTable, keysym: u32) -> Option<Stroke> {
    match extra_name(keysym) {
        Some(name) => table.stroke_for_named(&name, keysym),
        None => table.stroke_for_keysym(keysym),
    }
}

pub(crate) fn is_shift_level(stroke: &Stroke) -> bool {
    stroke.modifiers.0 & ModifierMask::SHIFT.0 != 0
}

pub(crate) fn is_altgr_level(stroke: &Stroke) -> bool {
    stroke.modifiers.0 & ModifierMask::ALTGR.0 != 0
}

pub(crate) fn shift_code(table: &KeyTable) -> Option<u32> {
    stroke_of(table, MODIFIER_NAMES[0].0).map(|stroke| stroke.code)
}

pub(crate) fn altgr_code(table: &KeyTable) -> Option<u32> {
    stroke_of(table, LEVEL3_SHIFT).map(|stroke| stroke.code)
}
