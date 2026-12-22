//! Physical keyboard legs for `TypeText` and `PressKey`: focus-fallback
//! policy, keyboard-focus verification, elevation gate, then `SendInput`
//! synthesis. Null-handle `PressKey` synthesizes globally with no element
//! gate.

#[cfg(target_os = "windows")]
use agent_desktop_core::actions::TypingMode;
#[cfg(target_os = "windows")]
use agent_desktop_core::{
    Action, ActionResult, ActionStep, AdapterError, Deadline, InteractionPolicy, KeyCombo,
    StepMechanism,
};
#[cfg(target_os = "windows")]
use agent_desktop_core::{ChainRung, DeliveryOutcome, execute_chain};

#[cfg(target_os = "windows")]
use crate::actions::chain::{offered, poll_until, rung};
#[cfg(target_os = "windows")]
use crate::actions::echo_typing::{self, TypingAttachment, paces_with_echo};
#[cfg(target_os = "windows")]
use crate::actions::edit_replace::{insert_text, native_edit};
#[cfg(target_os = "windows")]
use crate::actions::physical_target::ensure_elevation_allows;
use crate::actions::physical_target::{
    ensure_keyboard_delivery_ready, ensure_keyboard_policy, focus_lost_before_delivery,
    keyboard_focus_ready,
};
#[cfg(target_os = "windows")]
use crate::actions::value_write::{invoke_value_set, value_writable};
use crate::input::keyboard::{preflight_text, synthesize_key, synthesize_text};
use crate::tree::element::UIAElement;
#[cfg(target_os = "windows")]
use std::cell::Cell;

const TYPE_TEXT_LABEL: &str = "SendInput.type_text";
#[cfg(target_os = "windows")]
const SETTLE: std::time::Duration = std::time::Duration::from_millis(600);
#[cfg(target_os = "windows")]
const APPEND_LABEL: &str = "ValuePattern.SetValue.append";
#[cfg(target_os = "windows")]
const INSERT_LABEL: &str = "Win32.EM_REPLACESEL.insert";
#[cfg(target_os = "windows")]
const TYPE_SUGGESTION: &str =
    "Retry after a fresh snapshot, or use set-value on a writable value control.";
const PRESS_KEY_LABEL: &str = "SendInput.press_key";

/// The steps a `type` took and what it reports about echo typing.
#[cfg(target_os = "windows")]
pub(crate) struct TypeTextExecution {
    pub(crate) steps: Vec<ActionStep>,
    pub(crate) typing: TypingAttachment,
}

/// Types `text` by the first route that delivers. Under a headless policy
/// that is an insert into a native edit control or an append through a writable
/// value, in that order, both of which leave the foreground alone;
/// `SendInput` takes the foreground, so the chain withholds it there and refuses with
/// `POLICY_DENIED` only when no background route was offered. Under a headed
/// policy `SendInput` runs alone, paced by echo reads while the field answers
/// them.
#[cfg(target_os = "windows")]
pub(crate) fn type_text_steps(
    element: &UIAElement,
    text: &str,
    policy: InteractionPolicy,
    typing_mode: TypingMode,
    deadline: Deadline,
) -> Result<TypeTextExecution, AdapterError> {
    let background = !policy.allow_focus_steal;
    let edit = native_edit(element);
    let appendable = value_writable(element) && append_target(read_text(element).as_deref());
    let offer = type_routes(background, edit.is_some(), appendable);
    let typing = Cell::new(None);
    let mut insert = || {
        let Some(edit) = &edit else {
            return Ok(DeliveryOutcome::NotDelivered);
        };
        ensure_elevation_allows(element)?;
        let before = read_text(element);
        insert_text(edit, text, deadline)?;
        Ok(DeliveryOutcome::observed(
            before
                .zip(read_text(element))
                .map(|(before, after)| inserted(&before, &after, text)),
        ))
    };
    let mut append = || {
        ensure_elevation_allows(element)?;
        let Some(before) = read_text(element) else {
            return Ok(DeliveryOutcome::NotDelivered);
        };
        if !invoke_value_set(element, &format!("{before}{text}"))? {
            return Ok(DeliveryOutcome::NotDelivered);
        }
        let seen = poll_until(deadline, SETTLE, || {
            read_text(element).is_some_and(|after| inserted(&before, &after, text))
        });
        Ok(DeliveryOutcome::from_delivery(true, seen))
    };
    let mut physical = || {
        preflight_text(text, deadline)?;
        if !ensure_keyboard_delivery_ready(element, deadline)? {
            return Err(focus_lost_before_delivery());
        }
        let verify = |deadline: Deadline| match keyboard_focus_ready(element, deadline)? {
            true => Ok(()),
            false => Err(focus_lost_before_delivery()),
        };
        if !paces_with_echo(typing_mode) {
            type_text_from_gate(text, true, deadline, verify)?;
            return Ok(DeliveryOutcome::from_delivery(true, false));
        }
        match echo_typing::type_paced(element, text, deadline)? {
            Some(report) => {
                echo_typing::refuse_drop_behind_uipi(element, &report)?;
                typing.set(Some(TypingAttachment::Paced(report)));
            }
            _ => {
                type_text_from_gate(text, true, deadline, verify)?;
                typing.set(Some(TypingAttachment::Unobserved(
                    echo_typing::unobserved_report(text)?,
                )));
            }
        }
        Ok(DeliveryOutcome::from_delivery(true, false))
    };
    let steps = execute_chain(
        &mut offered([
            rung(INSERT_LABEL, offer.insert, false, &mut insert),
            rung(APPEND_LABEL, offer.append, false, &mut append),
            synthetic(rung(TYPE_TEXT_LABEL, true, true, &mut physical)),
        ]),
        policy,
        deadline,
        TYPE_SUGGESTION,
    )?;
    let typing = match typing.take() {
        Some(attachment) => attachment,
        None if paces_with_echo(typing_mode) => {
            TypingAttachment::Unobserved(echo_typing::unobserved_report(text)?)
        }
        None => TypingAttachment::Absent,
    };
    Ok(TypeTextExecution { steps, typing })
}

/// Which background rungs a `type` offers. Both leave the foreground alone,
/// so they are offered only when the policy withholds `SendInput`: a native
/// edit takes the insert, and a writable value without a native edit takes
/// the append, which needs no keystroke.
#[cfg(target_os = "windows")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TypeRoutes {
    pub(crate) insert: bool,
    pub(crate) append: bool,
}

#[cfg(target_os = "windows")]
pub(crate) fn type_routes(background: bool, native_edit: bool, writable_value: bool) -> TypeRoutes {
    TypeRoutes {
        insert: background && native_edit,
        append: background && !native_edit && writable_value,
    }
}

/// Whether a value read allows an append. Core predicts typed text as a splice
/// at the selection, which is the whole value only for an empty field, and it
/// cannot judge a value that was not read, so only a readable empty value is
/// offered the append.
#[cfg(target_os = "windows")]
pub(crate) fn append_target(value: Option<&str>) -> bool {
    value.is_some_and(str::is_empty)
}

/// The value of `element`, or `None` when it is secure or has no `ValuePattern`.
#[cfg(target_os = "windows")]
fn read_text(element: &UIAElement) -> Option<String> {
    if element.0.is_password().unwrap_or(true) {
        return None;
    }
    element
        .0
        .get_pattern::<uiautomation::patterns::UIValuePattern>()
        .and_then(|pattern| pattern.get_value())
        .ok()
}

/// Whether `after` shows `text` inserted into `before`, ignoring the carriage
/// returns a native edit adds to line breaks.
#[cfg(target_os = "windows")]
pub(crate) fn inserted(before: &str, after: &str, text: &str) -> bool {
    let plain = |value: &str| value.replace('\r', "");
    let typed = plain(text);
    plain(after) != plain(before) && plain(after).contains(typed.trim_end_matches('\n'))
}

#[cfg(target_os = "windows")]
fn synthetic(rung: Option<ChainRung<'_>>) -> Option<ChainRung<'_>> {
    rung.map(|rung| ChainRung {
        mechanism: StepMechanism::PhysicalSynthetic,
        ..rung
    })
}

pub(crate) fn press_key_element_steps(
    element: &UIAElement,
    combo: &KeyCombo,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Vec<ActionStep>, AdapterError> {
    ensure_keyboard_policy(policy)?;
    deadline.ensure_remaining()?;
    let focus_ready = ensure_keyboard_delivery_ready(element, deadline)?;
    press_key_from_gate(combo, focus_ready, deadline).map(|step| vec![step])
}

pub(crate) fn press_key_global(
    combo: &KeyCombo,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    deadline.ensure_remaining()?;
    synthesize_key(combo, deadline)?;
    Ok(ActionResult::from_execution(
        &Action::PressKey(combo.clone()),
        vec![physical_step(PRESS_KEY_LABEL)],
    ))
}

/// The shipped `type` leg past the focus gate, with the per-chunk verifier
/// injected so a test drives the same code the adapter runs. The verifier
/// is a parameter rather than a fixed closure because it is the only part
/// a caller can legitimately vary; the focus gate below it is not optional,
/// and a test-only copy of this function would leave it unguarded.
pub(crate) fn type_text_from_gate(
    text: &str,
    focus_ready: bool,
    deadline: Deadline,
    verify_target: impl FnMut(Deadline) -> Result<(), AdapterError>,
) -> Result<ActionStep, AdapterError> {
    if !focus_ready {
        return Err(focus_lost_before_delivery());
    }
    synthesize_text(text, deadline, verify_target)?;
    Ok(physical_step(TYPE_TEXT_LABEL))
}

pub(crate) fn press_key_from_gate(
    combo: &KeyCombo,
    focus_ready: bool,
    deadline: Deadline,
) -> Result<ActionStep, AdapterError> {
    if !focus_ready {
        return Err(focus_lost_before_delivery());
    }
    synthesize_key(combo, deadline)?;
    Ok(physical_step(PRESS_KEY_LABEL))
}

fn physical_step(label: &'static str) -> ActionStep {
    ActionStep::succeeded(label)
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(false)
}

#[cfg(all(test, target_os = "windows"))]
#[path = "physical_keyboard_tests.rs"]
mod tests;
