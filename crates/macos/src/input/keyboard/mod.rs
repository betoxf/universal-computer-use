pub(crate) mod held_keys;
pub(crate) mod key_plan;
#[cfg(target_os = "macos")]
pub(super) mod keyboard_event;
pub(crate) mod keyboard_layout;
pub(crate) mod keyboard_map;

use agent_desktop_core::{AdapterError, Deadline, KeyCombo};

#[cfg(target_os = "macos")]
pub(crate) fn synthesize_key(
    combo: &KeyCombo,
    target_pid: Option<i32>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    tracing::debug!(target_pid, "keyboard: synthesize atomic key press");
    let steps = key_plan::plan_steps(combo)?;
    keyboard_event::post_key(&steps, target_pid, deadline)
}

#[cfg(target_os = "macos")]
pub(crate) fn synthesize_text(
    text: &str,
    target_pid: i32,
    deadline: Deadline,
    verify_target: impl FnMut(Deadline) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    tracing::debug!(
        characters = text.chars().count(),
        target_pid,
        "keyboard: synthesize Unicode text"
    );
    crate::input::keyboard::keyboard_event::post_text(text, target_pid, deadline, verify_target)
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_text(text: &str, deadline: Deadline) -> Result<(), AdapterError> {
    crate::input::keyboard::keyboard_event::preflight_text(text, deadline)
}

#[cfg(target_os = "macos")]
pub(crate) fn text_chunks(text: &str) -> Result<Vec<Vec<u16>>, AdapterError> {
    crate::input::keyboard::keyboard_event::text_chunks(text)
}

#[cfg(target_os = "macos")]
pub(crate) fn post_unicode_chunk(
    chunk: &[u16],
    target_pid: i32,
    deadline: Deadline,
    delivery: &mut crate::actions::DeliveryTracker,
) -> Result<(), AdapterError> {
    crate::input::keyboard::keyboard_event::post_unicode_chunk(
        chunk, target_pid, deadline, delivery,
    )
}
