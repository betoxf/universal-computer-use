//! Modifier chords: press modifiers down, press/release the key, release
//! modifiers - with a release guard that sweeps any key its own bookkeeping
//! still believes is held once the sequence ends, whether it ended cleanly
//! or was interrupted (the modifier-release sweep, A4-2).
//!
//! Unlike `mouse_modifier::ModifierGuard`, which always posts the keys it
//! holds on drop, `KeyReleaseGuard` additionally reads live key state
//! (`GetAsyncKeyState`) before sweeping: a key this guard still lists as
//! held but that the OS no longer reports as down is not re-pressed by a
//! spurious release.

use agent_desktop_core::{AdapterError, Deadline, KeyCombo, Modifier};

use crate::input::keyboard::keyboard_map;
use crate::input::keyboard::keyboard_send::{
    KeyboardInputEvent, key_is_down, post_keyboard_inputs,
};
use crate::input::mouse::sleep_bounded;
use crate::input::release_state::ReleaseState;
use std::time::Duration;

const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEY_SETTLE: Duration = Duration::from_millis(4);
const KEY_RELEASE_SUGGESTION: &str = "Inspect which modifiers may still be held before retrying; the emergency release was posted without an OS acknowledgement";

#[cfg(target_os = "windows")]
const _: () = {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse as win32;
    assert!(VK_SHIFT == win32::VK_SHIFT);
    assert!(VK_CONTROL == win32::VK_CONTROL);
    assert!(VK_MENU == win32::VK_MENU);
    assert!(VK_LWIN == win32::VK_LWIN);
    assert!(VK_RWIN == win32::VK_RWIN);
    assert!(VK_LSHIFT == win32::VK_LSHIFT);
    assert!(VK_RSHIFT == win32::VK_RSHIFT);
    assert!(VK_LCONTROL == win32::VK_LCONTROL);
    assert!(VK_RCONTROL == win32::VK_RCONTROL);
    assert!(VK_LMENU == win32::VK_LMENU);
    assert!(VK_RMENU == win32::VK_RMENU);
    assert!(KEYEVENTF_EXTENDEDKEY == win32::KEYEVENTF_EXTENDEDKEY);
    assert!(KEYEVENTF_KEYUP == win32::KEYEVENTF_KEYUP);
};

pub(crate) fn synthesize_key(combo: &KeyCombo, deadline: Deadline) -> Result<(), AdapterError> {
    deadline.ensure_remaining()?;
    let chord = Chord::plan(combo)?;

    let mut guard = KeyReleaseGuard::new();
    let outcome = press_chord(&mut guard, &chord, deadline);
    outcome.map_err(|error| guard.enrich_error(error))
}

/// What one press sends: the modifiers held around it, and the key between
/// them. A side-modifier name used as the key (`press rctrl`) has no key of
/// its own, so `key_vk` is `None` and the press is the modifiers alone.
struct Chord {
    modifier_vks: Vec<u16>,
    key_vk: Option<u16>,
}

impl Chord {
    fn plan(combo: &KeyCombo) -> Result<Self, AdapterError> {
        match combo.side_modifier_key() {
            Some(side) => Ok(Self {
                modifier_vks: agent_desktop_core::dedup_stable(
                    combo
                        .modifiers
                        .iter()
                        .chain(std::iter::once(&side))
                        .map(modifier_vk),
                ),
                key_vk: None,
            }),
            None => {
                let resolved = keyboard_map::resolve_key(&combo.key)?;
                Ok(Self {
                    modifier_vks: chord_modifiers(combo, resolved),
                    key_vk: Some(resolved.vk),
                })
            }
        }
    }
}

fn press_chord(
    guard: &mut KeyReleaseGuard,
    chord: &Chord,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    for &vk in &chord.modifier_vks {
        deadline.ensure_remaining()?;
        post_keyboard_inputs(&[key_input(vk, false)]);
        guard.note_pressed(vk);
    }
    if let Some(key_vk) = chord.key_vk {
        deadline.ensure_remaining()?;
        post_keyboard_inputs(&[key_input(key_vk, false)]);
        guard.note_pressed(key_vk);
    }

    sleep_bounded(deadline, KEY_SETTLE)?;

    if let Some(key_vk) = chord.key_vk {
        post_keyboard_inputs(&[key_input(key_vk, true)]);
        guard.note_released(key_vk);
    }
    for &vk in chord.modifier_vks.iter().rev() {
        deadline.ensure_remaining()?;
        post_keyboard_inputs(&[key_input(vk, true)]);
        guard.note_released(vk);
    }
    Ok(())
}

/// The caller's modifiers, plus any the active layout needs to produce this
/// character. A layout modifier the caller already holds in either side
/// (`lshift` covers the layout's Shift) is not pressed a second time.
fn chord_modifiers(combo: &KeyCombo, resolved: keyboard_map::ResolvedKey) -> Vec<u16> {
    let mut vks = agent_desktop_core::dedup_stable(combo.modifiers.iter().map(modifier_vk));
    for vk in resolved.layout_modifier_vks() {
        let held_in_family = combo
            .modifiers
            .iter()
            .any(|modifier| modifier_vk(&modifier.generic()) == vk);
        if !held_in_family && !vks.contains(&vk) {
            vks.push(vk);
        }
    }
    vks
}

pub(crate) fn modifier_vk(modifier: &Modifier) -> u16 {
    match modifier {
        Modifier::Meta | Modifier::LeftMeta => VK_LWIN,
        Modifier::RightMeta => VK_RWIN,
        Modifier::Ctrl => VK_CONTROL,
        Modifier::LeftCtrl => VK_LCONTROL,
        Modifier::RightCtrl => VK_RCONTROL,
        Modifier::Alt => VK_MENU,
        Modifier::LeftAlt => VK_LMENU,
        Modifier::RightAlt => VK_RMENU,
        Modifier::Shift => VK_SHIFT,
        Modifier::LeftShift => VK_LSHIFT,
        Modifier::RightShift => VK_RSHIFT,
    }
}

/// The keys of the extended block: the navigation cluster, Insert, Delete,
/// the numpad divide and NumLock, plus the right-hand Ctrl, Alt and the two
/// Win keys, which the keyboard sends with the E0 prefix. Without
/// `KEYEVENTF_EXTENDEDKEY` the system reads the event as the numpad twin of
/// the key, and with NumLock on that twin drops a held Shift.
pub(crate) fn is_extended_key(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 | 0x2D | 0x2E | 0x6F | 0x90 | VK_LWIN | VK_RWIN | VK_RCONTROL | VK_RMENU
    )
}

pub(crate) fn key_input(vk: u16, key_up: bool) -> KeyboardInputEvent {
    let extended = if is_extended_key(vk) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    let release = if key_up { KEYEVENTF_KEYUP } else { 0 };
    KeyboardInputEvent {
        vk,
        scan: 0,
        flags: extended | release,
    }
}

/// Tracks which virtual keys this chord believes it has pressed and not yet
/// released. `Drop` sweeps whatever remains, gated per key on a live
/// `GetAsyncKeyState` read so an already-released key already, or a key
/// another actor released, is never re-pressed by a stale sweep.
pub(crate) struct KeyReleaseGuard {
    held: Vec<u16>,
    state: ReleaseState,
}

impl KeyReleaseGuard {
    pub(crate) fn new() -> Self {
        Self {
            held: Vec::new(),
            state: ReleaseState::default(),
        }
    }

    pub(crate) fn note_pressed(&mut self, vk: u16) {
        self.held.push(vk);
        self.state.arm();
        self.state.mark_delivered();
    }

    pub(crate) fn note_released(&mut self, vk: u16) {
        self.held.retain(|&held_vk| held_vk != vk);
        if self.held.is_empty() {
            self.state.disarm();
        }
        self.state.mark_delivered();
    }

    pub(crate) fn enrich_error(&self, error: AdapterError) -> AdapterError {
        self.state.enrich_error(error, KEY_RELEASE_SUGGESTION)
    }
}

impl Drop for KeyReleaseGuard {
    fn drop(&mut self) {
        for vk in self.held.iter().rev().copied() {
            if key_is_down(vk) {
                post_keyboard_inputs(&[key_input(vk, true)]);
            }
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
#[path = "keyboard_event_tests.rs"]
mod tests;
