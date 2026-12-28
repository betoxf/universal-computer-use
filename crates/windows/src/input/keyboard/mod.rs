//! The keyboard-synthesis primitives: modifier chords (`keyboard_event`) and
//! chunked UTF-16 text (`keyboard_text`). The atomic `press`/`type` composers
//! that call `synthesize_key`/`synthesize_text` under a focus verify belong to
//! the `execute_action` physical legs wired in `actions/physical_keyboard`.

use agent_desktop_core::{AdapterError, Deadline, KeyCombo};

/// The chord primitive: press modifiers, press/release the key, release
/// modifiers, under a release guard. It carries no policy and no focus
/// check by design - `actions/physical_keyboard` composes it with the
/// policy gate and the focus verify - so the primitive stays usable by any
/// caller that has already established those.
pub(crate) fn synthesize_key(combo: &KeyCombo, deadline: Deadline) -> Result<(), AdapterError> {
    crate::input::keyboard::keyboard_event::synthesize_key(combo, deadline)
}

/// The chunked UTF-16 `type_text` primitive, kept policy-free the same way
/// `synthesize_key` is. The physical `type` leg supplies the per-chunk
/// verifier that re-checks focus between chunks.
pub(crate) fn synthesize_text(
    text: &str,
    deadline: Deadline,
    verify_target: impl FnMut(Deadline) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    crate::input::keyboard::keyboard_text::synthesize_text(text, deadline, verify_target)
}

/// Deadline preflight for `synthesize_text`, callable independently so a
/// composing leg can reject before establishing focus.
pub(crate) fn preflight_text(text: &str, deadline: Deadline) -> Result<(), AdapterError> {
    crate::input::keyboard::keyboard_text::preflight_text(text, deadline).map(|_| ())
}

pub(super) mod keyboard_event;
pub(super) mod keyboard_map;
pub(super) mod keyboard_send;
pub(super) mod keyboard_text;

pub(crate) use keyboard_text::{planned_chunks, post_chunk, with_progress};
