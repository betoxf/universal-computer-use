use super::held_keys::{HeldKeys, KeySink};
use super::key_plan::KeyStep;
use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use std::time::Duration;

const KEY_SETTLE: Duration = Duration::from_millis(4);
const TEXT_CHUNK_BUDGET: Duration = Duration::from_millis(400);
const MAX_TEXT_UTF16: usize = 1_000_000;
const TEXT_CHUNK_UTF16: usize = 32;

pub(crate) fn post_key(
    steps: &[KeyStep],
    target_pid: Option<i32>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let mut delivery = crate::actions::DeliveryTracker::default();
    ensure_budget(deadline, 1, delivery)?;
    let events = event_source()
        .and_then(|source| key_events(&source, steps))
        .map_err(|error| delivery.annotate(error))?;
    post_pairs(events, target_pid, deadline, &mut delivery, 1)
}

fn key_events(
    source: &CGEventSource,
    steps: &[KeyStep],
) -> Result<Vec<(CGEvent, CGEvent)>, AdapterError> {
    steps
        .iter()
        .map(|step| {
            Ok((
                create_key_event(source, step.key_code, true, step.down_flags)?,
                create_key_event(source, step.key_code, false, step.up_flags)?,
            ))
        })
        .collect()
}

pub(crate) fn post_text(
    text: &str,
    target_pid: i32,
    deadline: Deadline,
    mut verify_target: impl FnMut(Deadline) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    preflight_text(text, deadline)?;
    let chunks = text_chunks(text)?;
    let total = chunks.len();
    let mut delivery = crate::actions::DeliveryTracker::default();
    for chunk in chunks {
        ensure_budget(deadline, total, delivery)?;
        verify_target(deadline).map_err(|error| {
            delivery.annotate(error.with_details(agent_desktop_core::text_chunk_progress(
                delivery.delivered_units(),
                total,
            )))
        })?;
        let source = event_source().map_err(|error| delivery.annotate(error))?;
        let events = unicode_key_pair(&source, &chunk).map_err(|error| delivery.annotate(error))?;
        post_pairs(
            vec![events],
            Some(target_pid),
            deadline,
            &mut delivery,
            total,
        )?;
    }
    Ok(())
}

pub(crate) fn preflight_text(text: &str, deadline: Deadline) -> Result<(), AdapterError> {
    let chunks = planned_chunk_count(text)?;
    let multiplier = u32::try_from(chunks)
        .map_err(|_| AdapterError::new(ErrorCode::InvalidArgs, "Text payload is too large"))?;
    let required = TEXT_CHUNK_BUDGET
        .checked_mul(multiplier)
        .ok_or_else(|| AdapterError::new(ErrorCode::InvalidArgs, "Text payload is too large"))?;
    let remaining = deadline.remaining();
    if remaining < required {
        return Err(crate::actions::DeliveryTracker::default().annotate(
            AdapterError::timeout("Text cannot be delivered safely within the remaining deadline")
                .with_details(serde_json::json!({
                    "delivered_chunks": 0,
                    "total_chunks": chunks,
                    "required_ms": required.as_millis(),
                    "remaining_ms": remaining.as_millis(),
                })),
        ));
    }
    Ok(())
}

pub(super) fn post_unicode_chunk(
    chunk: &[u16],
    target_pid: i32,
    deadline: Deadline,
    delivery: &mut crate::actions::DeliveryTracker,
) -> Result<(), AdapterError> {
    if deadline.is_expired() {
        return Err(delivery.annotate(deadline.timeout_error()));
    }
    let source = event_source().map_err(|error| delivery.annotate(error))?;
    let (down, up) = unicode_key_pair(&source, chunk).map_err(|error| delivery.annotate(error))?;
    let mut held = HeldKeys::new(CgEventSink {
        target_pid: Some(target_pid),
    });
    held.press(&down, up)
        .map_err(|error| delivery.annotate(error))?;
    delivery.mark_delivered();
    held.release_all().map_err(|error| delivery.annotate(error))
}

fn post_pairs(
    events: Vec<(CGEvent, CGEvent)>,
    target_pid: Option<i32>,
    deadline: Deadline,
    delivery: &mut crate::actions::DeliveryTracker,
    total: usize,
) -> Result<(), AdapterError> {
    let mut held = HeldKeys::new(CgEventSink { target_pid });
    for (down, up) in events {
        ensure_budget(deadline, total, *delivery)?;
        held.press(&down, up)
            .map_err(|error| delivery.annotate(error))?;
        delivery.mark_delivered();
    }
    sleep_bounded(deadline, KEY_SETTLE, *delivery, total)?;
    held.release_all()
        .map_err(|error| delivery.annotate(error))?;
    ensure_budget(deadline, total, *delivery)
}

struct CgEventSink {
    target_pid: Option<i32>,
}

impl KeySink for CgEventSink {
    type Event = CGEvent;

    fn post(&mut self, event: &CGEvent) -> Result<(), AdapterError> {
        post(event, self.target_pid);
        Ok(())
    }

    fn settle(&mut self) {
        std::thread::sleep(KEY_SETTLE);
    }
}

fn unicode_key_pair(
    source: &CGEventSource,
    chunk: &[u16],
) -> Result<(CGEvent, CGEvent), AdapterError> {
    let down = create_key_event(source, 0, true, CGEventFlags::empty())?;
    down.set_string_from_utf16_unchecked(chunk);
    let up = create_key_event(source, 0, false, CGEventFlags::empty())?;
    Ok((down, up))
}

fn create_key_event(
    source: &CGEventSource,
    key_code: u16,
    down: bool,
    flags: CGEventFlags,
) -> Result<CGEvent, AdapterError> {
    let event = CGEvent::new_keyboard_event(source.clone(), key_code, down)
        .map_err(|()| AdapterError::internal("CGEvent::new_keyboard_event failed"))?;
    event.set_flags(flags);
    Ok(event)
}

fn event_source() -> Result<CGEventSource, AdapterError> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| AdapterError::internal("Failed to create keyboard CGEventSource"))
}

fn post(event: &CGEvent, target_pid: Option<i32>) {
    if let Some(pid) = target_pid {
        event.post_to_pid(pid);
    } else {
        event.post(CGEventTapLocation::HID);
    }
}

fn sleep_bounded(
    deadline: Deadline,
    duration: Duration,
    delivery: crate::actions::DeliveryTracker,
    total: usize,
) -> Result<(), AdapterError> {
    let pause = deadline
        .remaining_slice(duration)
        .map_err(|error| delivery.annotate(error))?;
    std::thread::sleep(pause);
    if pause < duration {
        ensure_budget(deadline, total, delivery)
    } else {
        Ok(())
    }
}

fn ensure_budget(
    deadline: Deadline,
    total: usize,
    delivery: crate::actions::DeliveryTracker,
) -> Result<(), AdapterError> {
    if !deadline.is_expired() {
        return Ok(());
    }
    Err(
        delivery.annotate(deadline.timeout_error().with_details(serde_json::json!({
            "delivered_chunks": delivery.delivered_units(),
            "total_chunks": total,
        }))),
    )
}

pub(super) fn text_chunks(text: &str) -> Result<Vec<Vec<u16>>, AdapterError> {
    let _ = planned_chunk_count(text)?;
    let mut chunks = Vec::new();
    let mut current = Vec::with_capacity(TEXT_CHUNK_UTF16);
    for character in text.chars() {
        let mut encoded = [0_u16; 2];
        let encoded = character.encode_utf16(&mut encoded);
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

fn planned_chunk_count(text: &str) -> Result<usize, AdapterError> {
    let mut units = 0_usize;
    let mut chunks = 0_usize;
    let mut current = 0_usize;
    for character in text.chars() {
        let encoded = character.len_utf16();
        units = units.checked_add(encoded).ok_or_else(text_too_large)?;
        if units > MAX_TEXT_UTF16 {
            return Err(text_too_large());
        }
        if current > 0 && current + encoded > TEXT_CHUNK_UTF16 {
            chunks += 1;
            current = 0;
        }
        current += encoded;
    }
    Ok(chunks + usize::from(current > 0))
}

fn text_too_large() -> AdapterError {
    AdapterError::new(
        ErrorCode::InvalidArgs,
        "Text input must not exceed 1000000 UTF-16 code units",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::keyboard::key_plan::{plan_steps, side_key};
    use agent_desktop_core::{KeyCombo, Modifier};

    #[test]
    fn side_modifier_events_are_flags_changed_with_device_bits() {
        let source = event_source().unwrap();
        let combo = KeyCombo {
            key: "rcmd".into(),
            modifiers: vec![Modifier::LeftMeta],
        };
        let events = key_events(&source, &plan_steps(&combo).unwrap()).unwrap();
        let shape = |event: &CGEvent| {
            (
                event.get_integer_value_field(
                    core_graphics::event::EventField::KEYBOARD_EVENT_KEYCODE,
                ),
                event.get_type() as u32,
                event.get_flags().bits(),
            )
        };
        let shapes: Vec<_> = events
            .iter()
            .map(|(down, up)| (shape(down), shape(up)))
            .collect();
        let (left, left_flags) = side_key(&Modifier::LeftMeta).unwrap();
        assert_eq!(left, 55);
        assert_eq!(left_flags.bits(), 0x10_0008);
        assert_eq!(
            shapes,
            [
                ((55, 12, 0x10_0008), (55, 12, 0)),
                ((54, 12, 0x10_0018), (54, 12, 0x10_0008)),
            ]
        );
    }

    #[test]
    fn text_chunks_preserve_unicode_without_splitting_surrogates() {
        let text = format!("{}😀tail", "a".repeat(TEXT_CHUNK_UTF16 - 1));
        let chunks = text_chunks(&text).unwrap();
        let roundtrip = String::from_utf16(&chunks.concat()).unwrap();

        assert_eq!(roundtrip, text);
        assert!(chunks.iter().all(|chunk| chunk.len() <= TEXT_CHUNK_UTF16));
    }

    #[test]
    fn text_budget_rejects_unbounded_payloads() {
        let text = "x".repeat(MAX_TEXT_UTF16 + 1);
        let error = text_chunks(&text).expect_err("oversized text must fail before CGEvent");

        assert_eq!(error.code, ErrorCode::InvalidArgs);
    }

    #[test]
    fn impossible_delivery_deadline_fails_before_input() {
        let deadline = Deadline::after(1).unwrap();
        let error = preflight_text("payload", deadline).expect_err("deadline must reject plan");

        assert_eq!(error.code, ErrorCode::Timeout);
        assert_eq!(
            error.disposition,
            agent_desktop_core::DeliverySemantics::not_delivered()
        );
    }
}
