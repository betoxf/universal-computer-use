//! UTF-16 `type_text` chunking and Unicode `SendInput` synthesis.
//!
//! The chunk boundary (<=32 UTF-16 units, never splitting a surrogate) is
//! ported from `crates/macos/src/input/keyboard/keyboard_event.rs` verbatim - nothing
//! about `SendInput` forces this size, but it bounds each chunk against the
//! deadline and gives per-chunk delivery accounting. Each chunk becomes one
//! `SendInput` batch of `KEYEVENTF_UNICODE` down/up pairs, one pair per code
//! unit (a surrogate pair is two pairs) - the A4-1 measured per-event
//! contract. A CR LF pair is posted as its CR alone: each Unicode CR or LF
//! is a line break on its own, so posting both would type two. No arm of
//! this module ever places the typed text itself into an error: only chunk
//! counts survive into `details`.

use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use crate::input::keyboard::keyboard_send::{KeyboardInputEvent, Posted, post_keyboard_inputs};

const TEXT_CHUNK_UTF16: usize = 32;
const MAX_TEXT_UTF16: usize = 1_000_000;
const TEXT_CHUNK_BUDGET: Duration = Duration::from_millis(400);
const KEYEVENTF_UNICODE: u32 = 0x0004;
const KEYEVENTF_KEYUP: u32 = 0x0002;

#[cfg(target_os = "windows")]
const _: () = {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse as win32;
    assert!(KEYEVENTF_UNICODE == win32::KEYEVENTF_UNICODE);
    assert!(KEYEVENTF_KEYUP == win32::KEYEVENTF_KEYUP);
};

pub(crate) fn synthesize_text(
    text: &str,
    deadline: Deadline,
    mut verify_target: impl FnMut(Deadline) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    let chunks = text_chunks(text)?;
    let total = chunks.len();
    preflight_budget(total, deadline)?;
    for (delivered_chunks, chunk) in chunks.into_iter().enumerate() {
        ensure_chunk_budget(deadline, total, delivered_chunks)?;
        verify_target(deadline)
            .map_err(|error| with_progress(error, delivered_chunks, total, false))?;
        post_events(&chunk_events(&chunk))
            .map_err(|error| with_progress(error, delivered_chunks, total, true))?;
    }
    Ok(())
}

pub(crate) fn preflight_text(text: &str, deadline: Deadline) -> Result<usize, AdapterError> {
    let chunks = planned_chunks(text)?;
    preflight_budget(chunks, deadline)?;
    Ok(chunks)
}

/// The number of batches a blind `type` posts for `text`, for progress
/// accounting when echo typing hands the delivery back.
pub(crate) fn planned_chunks(text: &str) -> Result<usize, AdapterError> {
    text_chunks(text).map(|chunks| chunks.len())
}

/// Posts `text` as `SendInput` batches, minus the LF of a CR LF pair: each CR
/// or LF is a line break on its own, so posting both would type two.
pub(crate) fn post_chunk(text: &str) -> Result<(), AdapterError> {
    for chunk in text_chunks(text)? {
        post_events(&chunk_events(&chunk))?;
    }
    Ok(())
}

pub(crate) fn ensure_chunk_budget(
    deadline: Deadline,
    total: usize,
    delivered_chunks: usize,
) -> Result<(), AdapterError> {
    deadline
        .ensure_remaining()
        .map_err(|error| with_progress(error, delivered_chunks, total, false))
}

fn preflight_budget(chunks: usize, deadline: Deadline) -> Result<(), AdapterError> {
    let multiplier = u32::try_from(chunks).map_err(|_| text_too_large())?;
    let required = TEXT_CHUNK_BUDGET
        .checked_mul(multiplier)
        .ok_or_else(text_too_large)?;
    let remaining = deadline.remaining();
    if remaining < required {
        return Err(AdapterError::timeout(
            "Text cannot be delivered safely within the remaining deadline",
        )
        .with_details(serde_json::json!({
            "delivered_chunks": 0,
            "total_chunks": chunks,
            "required_ms": required.as_millis(),
            "remaining_ms": remaining.as_millis(),
        }))
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    Ok(())
}

/// Annotates a delivery failure with the chunks sent so far, which decides
/// whether any input reached the target.
pub(crate) fn with_progress(
    error: AdapterError,
    delivered_chunks: usize,
    total: usize,
    started: bool,
) -> AdapterError {
    let disposition = if started || delivered_chunks > 0 {
        DeliverySemantics::delivered_unverified()
    } else {
        DeliverySemantics::not_delivered()
    };
    error
        .with_details(agent_desktop_core::text_chunk_progress(
            delivered_chunks,
            total,
        ))
        .with_disposition(disposition)
}

fn post_events(events: &[KeyboardInputEvent]) -> Result<(), AdapterError> {
    let submitted = u32::try_from(events.len()).unwrap_or(u32::MAX);
    let posted = post_keyboard_inputs(events);
    if posted.accepted == submitted {
        return Ok(());
    }
    Err(short_post_error(posted, submitted))
}

/// A `SendInput` call that took fewer events than it was handed. The return
/// value is not evidence of what landed (A9-3), so the disposition is
/// delivered-unverified and the counts say only what the call reported.
fn short_post_error(posted: Posted, submitted: u32) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "SendInput accepted fewer events than it was given",
    )
    .with_platform_detail(format!(
        "SendInput accepted {} of {} events, last error {}",
        posted.accepted, submitted, posted.last_error
    ))
    .with_details(serde_json::json!({
        "kind": "send_input_incomplete",
        "accepted_events": posted.accepted,
        "submitted_events": submitted,
        "win32_error": posted.last_error,
    }))
    .with_disposition(DeliverySemantics::delivered_unverified())
}

fn chunk_events(chunk: &[u16]) -> Vec<KeyboardInputEvent> {
    let mut events = Vec::with_capacity(chunk.len() * 2);
    for &unit in chunk {
        events.push(KeyboardInputEvent {
            vk: 0,
            scan: unit,
            flags: KEYEVENTF_UNICODE,
        });
        events.push(KeyboardInputEvent {
            vk: 0,
            scan: unit,
            flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
        });
    }
    events
}

fn text_chunks(text: &str) -> Result<Vec<Vec<u16>>, AdapterError> {
    let mut chunks = Vec::new();
    let mut current = Vec::with_capacity(TEXT_CHUNK_UTF16);
    let mut units = 0_usize;
    for character in typed_chars(text) {
        let mut encoded = [0_u16; 2];
        let encoded = character.encode_utf16(&mut encoded);
        units = units
            .checked_add(encoded.len())
            .ok_or_else(text_too_large)?;
        if units > MAX_TEXT_UTF16 {
            return Err(text_too_large());
        }
        if !current.is_empty() && current.len() + encoded.len() > TEXT_CHUNK_UTF16 {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(encoded);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    Ok(chunks)
}

/// The characters posted for `text`: every character except the LF of a
/// CR LF pair.
fn typed_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut previous = None;
    text.chars().filter(move |&character| {
        let skip = character == '\n' && previous == Some('\r');
        previous = Some(character);
        !skip
    })
}

fn text_too_large() -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        "Text input must not exceed 1000000 UTF-16 code units",
    )
}

#[cfg(all(test, target_os = "windows"))]
#[path = "keyboard_text_tests.rs"]
mod tests;
