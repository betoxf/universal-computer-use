use agent_desktop_core::{KeyCombo, Modifier};

use super::keyboard::key_names::{keysym_for_key, modifier_keysym};

const FIRST_VIRTUAL_TERMINAL_KEYSYM: u32 = 0xffbe;
const LAST_VIRTUAL_TERMINAL_KEYSYM: u32 = 0xffc9;
const LOWERCASE_OFFSET: u32 = 0x20;

pub(crate) fn is_blocked(combo: &KeyCombo) -> bool {
    let Some(key) = blocked_key(combo).map(fold_case) else {
        return false;
    };
    let held = |needed: &[Modifier]| {
        needed.iter().all(|needed| {
            combo
                .modifiers
                .iter()
                .any(|modifier| modifier.generic() == *needed)
        })
    };
    match key {
        0xffc1 | 0xff09 | 0xffbf if held(&[Modifier::Alt]) => true,
        0x6c | 0x64 | 0xff09 if held(&[Modifier::Meta]) => true,
        0x74 | 0xff08 | 0xffff | 0x6c if held(&[Modifier::Ctrl, Modifier::Alt]) => true,
        key if held(&[Modifier::Ctrl, Modifier::Alt])
            && (FIRST_VIRTUAL_TERMINAL_KEYSYM..=LAST_VIRTUAL_TERMINAL_KEYSYM).contains(&key) =>
        {
            true
        }
        0xffeb => true,
        _ => false,
    }
}

/// A side-specific modifier name used as the key is blocked as its generic
/// keysym, so `press lcmd` is refused exactly as `press super` is.
fn blocked_key(combo: &KeyCombo) -> Option<u32> {
    match combo.side_modifier_key() {
        Some(side) => Some(modifier_keysym(&side.generic())),
        None => keysym_for_key(&combo.key).ok(),
    }
}

fn fold_case(keysym: u32) -> u32 {
    if (0x41..=0x5a).contains(&keysym) {
        keysym + LOWERCASE_OFFSET
    } else {
        keysym
    }
}

#[cfg(test)]
#[path = "blocked_combo_tests.rs"]
mod tests;
