use std::ops::Range;

use agent_desktop_core::{
    AdapterError, ChainRung, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
    InteractionPolicy, StepMechanism,
};

use super::mutation::{
    WriteKind, WriteReply, effect_not_observed, guarded, judge_effect, scrub, with_value_chars,
};
use super::write_call::{Call, invoke};
use crate::actions::call::Target;
use crate::tree::capabilities::text_selection::{CaretAndSelection, read_caret_and_selection};
use crate::tree::capabilities::text_selection::{LengthUnit, insert_length};
use crate::tree::live_read::live_offscreen::toolkit_of;
use crate::tree::properties::toolkit_trust::insert_length_unit;

pub(crate) const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
pub(crate) const REPLACE_LABEL: &str = "EditableText.SetTextContents";
pub(crate) const REWRITE_LABEL: &str = "EditableText.DeleteText+InsertText";
pub(crate) const INSERT_LABEL: &str = "EditableText.InsertText";

pub(crate) fn writable(read_only: Option<bool>, editable: Option<bool>) -> bool {
    read_only != Some(true) && editable != Some(false)
}

pub(crate) fn read_only_field() -> AdapterError {
    AdapterError::new(ErrorCode::ActionNotSupported, "The field is read-only")
        .with_suggestion(
            "Choose an editable field; the toolkit would accept this write and ignore it",
        )
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn editable_text_ignored(policy: InteractionPolicy, action: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "This toolkit accepts EditableText writes and applies none of them",
    )
    .with_suggestion(if policy.is_headed() && action == "type" {
        "The headed physical route and semantic text writes are unavailable; choose another input-capable target".to_owned()
    } else if policy.is_headed() {
        "Use 'type' in the current headed mode to send real key events; select the existing text first if you intend to replace it".to_owned()
    } else {
        format!(
            "{} For 'type', select the existing text first if you intend to replace it.",
            agent_desktop_core::headed_mode_suggestion("sends synthetic keys and may take the foreground")
        )
    })
    .with_details(serde_json::json!({ "cause": "toolkit_ignores_editable_text" }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn too_long<E>(_: E) -> AdapterError {
    AdapterError::new(ErrorCode::InvalidArgs, "The text is too long to address")
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(super) fn offset(value: usize) -> Result<i32, AdapterError> {
    i32::try_from(value).map_err(too_long)
}

pub(super) fn text_error(error: AdapterError, text: &str, secure: bool) -> AdapterError {
    with_value_chars(scrub(error, text, secure), text.chars().count())
}

pub(crate) fn write_ignored() -> AdapterError {
    effect_not_observed(
        "The field still holds its old text, so the write was not applied",
        "Use physical typing for this field",
    )
}

pub(crate) struct LiveText<'a> {
    pub(crate) target: &'a Target<'a>,
}

impl LiveText<'_> {
    fn send<B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType>(
        &self,
        method: &'static str,
        body: &B,
        kind: WriteKind,
    ) -> Result<WriteReply, AdapterError> {
        self.target.deadline.ensure_remaining()?;
        invoke(
            self.target,
            Call {
                interface: EDITABLE_TEXT,
                method,
                body,
                kind,
            },
        )
    }

    fn set_contents(&self, text: &str) -> Result<WriteReply, AdapterError> {
        self.send("SetTextContents", &(text,), WriteKind::SetTextContents)
    }

    pub(super) fn delete(&self, range: (i32, i32)) -> Result<WriteReply, AdapterError> {
        self.send("DeleteText", &range, WriteKind::DeleteText)
    }

    pub(super) fn insert(&self, at: (i32, i32), text: &str) -> Result<WriteReply, AdapterError> {
        self.send("InsertText", &(at.0, text, at.1), WriteKind::InsertText)
    }

    fn read(&self, secure: bool) -> Option<String> {
        guarded(secure, || {
            let view = self.target.view().ok()?;
            view.value().map(str::to_owned)
        })
    }

    pub(super) fn unit(&self) -> LengthUnit {
        let target = self.target;
        insert_length_unit(&toolkit_of(target.bus, target.element, target.deadline))
    }

    pub(super) fn caret(&self) -> Result<Option<CaretAndSelection>, AdapterError> {
        let target = self.target;
        read_caret_and_selection(target.bus, target.element, target.deadline)
    }
}

pub(crate) fn observe(
    before: Option<&str>,
    after: Option<&str>,
    expected: &str,
) -> Result<DeliveryObservation, AdapterError> {
    judge_effect(
        &expected,
        before.as_ref(),
        after.as_ref(),
        |a, b| a == b,
        write_ignored,
    )
}

pub(super) fn after_delete(cause: Option<AdapterError>) -> AdapterError {
    let uncertain = cause
        .as_ref()
        .is_some_and(|error| error.disposition == DeliverySemantics::uncertain());
    let disposition = if uncertain {
        DeliverySemantics::uncertain()
    } else {
        DeliverySemantics::delivered_unverified()
    };
    let error = AdapterError::new(
        ErrorCode::ActionFailed,
        "The old text was removed but the new text was not confirmed",
    )
    .with_disposition(disposition)
    .with_suggestion("Read the field before you retry: the old text may already be gone");
    match cause {
        Some(cause) => error.with_platform_detail(cause.message),
        None => error,
    }
}

pub(crate) enum Step {
    Landed,
    Stopped(Result<DeliveryOutcome, AdapterError>),
}

pub(crate) fn delete_step(
    reply: Result<WriteReply, AdapterError>,
    text: &str,
    secure: bool,
) -> Step {
    match reply {
        Ok(WriteReply::Done) => Step::Landed,
        Ok(WriteReply::Absent) => Step::Stopped(Ok(DeliveryOutcome::NotDelivered)),
        Err(error) => Step::Stopped(Err(text_error(error, text, secure))),
    }
}

pub(crate) fn insert_step(
    reply: Result<WriteReply, AdapterError>,
    removed: bool,
    text: &str,
    secure: bool,
) -> Step {
    match reply {
        Ok(WriteReply::Done) => Step::Landed,
        Ok(WriteReply::Absent) if removed => Step::Stopped(Err(after_delete(None))),
        Ok(WriteReply::Absent) => Step::Stopped(Ok(DeliveryOutcome::NotDelivered)),
        Err(error) if removed => {
            Step::Stopped(Err(text_error(after_delete(Some(error)), text, secure)))
        }
        Err(error) => Step::Stopped(Err(text_error(error, text, secure))),
    }
}

pub(crate) fn set_verdict(
    reply: Result<WriteReply, AdapterError>,
    before: Option<&str>,
    after: Option<&str>,
    text: &str,
    secure: bool,
) -> Result<DeliveryOutcome, AdapterError> {
    match reply.map_err(|error| text_error(error, text, secure))? {
        WriteReply::Absent => Ok(DeliveryOutcome::NotDelivered),
        WriteReply::Done => Ok(DeliveryOutcome::Delivered(observe(before, after, text)?)),
    }
}

pub(crate) fn replace_rungs<'a>(
    live: &'a LiveText<'a>,
    text: &'a str,
    secure: bool,
) -> Vec<ChainRung<'a>> {
    let set = move || {
        let before = live.read(secure);
        let reply = live.set_contents(text);
        let after = matches!(reply, Ok(WriteReply::Done))
            .then(|| live.read(secure))
            .flatten();
        set_verdict(reply, before.as_deref(), after.as_deref(), text, secure)
    };
    let rewrite = move || rewrite(live, text, secure);
    vec![
        ChainRung {
            label: REPLACE_LABEL,
            effects: &[],
            mechanism: StepMechanism::SemanticApi,
            run: Box::new(set),
        },
        ChainRung {
            label: REWRITE_LABEL,
            effects: &[],
            mechanism: StepMechanism::SemanticApi,
            run: Box::new(rewrite),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RewritePlan {
    pub(crate) delete: Option<(i32, i32)>,
    pub(crate) insert: Option<(i32, i32)>,
}

pub(crate) fn rewrite_plan(
    old: Option<&str>,
    text: &str,
    unit: LengthUnit,
) -> Result<Option<RewritePlan>, AdapterError> {
    let Some(old) = old else {
        return Ok(None);
    };
    let count = old.chars().count();
    let delete = if count > 0 {
        Some((0, offset(count)?))
    } else {
        None
    };
    let insert = if text.is_empty() {
        None
    } else {
        Some((0, insert_length(text, unit).map_err(too_long)?))
    };
    Ok(Some(RewritePlan { delete, insert }))
}

pub(crate) fn emptied_outcome(
    removed: bool,
    before: Option<&str>,
    after: Option<&str>,
) -> Result<DeliveryOutcome, AdapterError> {
    if removed {
        Ok(DeliveryOutcome::Delivered(observe(before, after, "")?))
    } else {
        Ok(DeliveryOutcome::Satisfied)
    }
}

fn rewrite(live: &LiveText<'_>, text: &str, secure: bool) -> Result<DeliveryOutcome, AdapterError> {
    let old = live.read(secure);
    let Some(plan) = rewrite_plan(old.as_deref(), text, live.unit())? else {
        return Ok(DeliveryOutcome::NotDelivered);
    };
    let removed = plan.delete.is_some();
    if let Some(range) = plan.delete
        && let Step::Stopped(done) = delete_step(live.delete(range), text, secure)
    {
        return done;
    }
    let Some(at) = plan.insert else {
        return emptied_outcome(removed, old.as_deref(), live.read(secure).as_deref());
    };
    match insert_step(live.insert(at, text), removed, text, secure) {
        Step::Stopped(done) => done,
        Step::Landed => Ok(DeliveryOutcome::Delivered(observe(
            None,
            live.read(secure).as_deref(),
            text,
        )?)),
    }
}

pub(crate) fn expected_after(before: &str, replaced: Range<usize>, text: &str) -> Option<String> {
    let chars: Vec<char> = before.chars().collect();
    if replaced.start > replaced.end || replaced.end > chars.len() {
        return None;
    }
    let mut spliced: String = chars[..replaced.start].iter().collect();
    spliced.push_str(text);
    spliced.extend(&chars[replaced.end..]);
    Some(spliced)
}

pub(super) fn unreadable_caret() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The caret position could not be read, so the text was not inserted",
    )
    .with_suggestion("Focus the field and retry, or use set-value to replace the whole text")
    .with_disposition(DeliverySemantics::not_delivered())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InsertPlan {
    pub(crate) delete: Option<(i32, i32)>,
    pub(crate) at: (i32, i32),
    pub(crate) expected: Option<String>,
}

pub(crate) fn insert_plan(
    caret: Option<CaretAndSelection>,
    before: Option<&str>,
    text: &str,
    unit: LengthUnit,
) -> Result<InsertPlan, AdapterError> {
    let Some((caret, selections)) = caret else {
        return Err(unreadable_caret());
    };
    let selected = selections.into_iter().find(|range| range.start < range.end);
    let replaced = selected.clone().unwrap_or(caret..caret);
    let delete = match &selected {
        Some(range) => Some((offset(range.start)?, offset(range.end)?)),
        None => None,
    };
    Ok(InsertPlan {
        delete,
        at: (
            offset(replaced.start)?,
            insert_length(text, unit).map_err(too_long)?,
        ),
        expected: before.and_then(|old| expected_after(old, replaced, text)),
    })
}

pub(crate) fn insert_rungs<'a>(
    live: &'a LiveText<'a>,
    text: &'a str,
    secure: bool,
) -> Vec<ChainRung<'a>> {
    vec![ChainRung {
        label: INSERT_LABEL,
        effects: &[],
        mechanism: StepMechanism::SemanticApi,
        run: Box::new(move || insert_at_caret(live, text, secure)),
    }]
}

fn insert_at_caret(
    live: &LiveText<'_>,
    text: &str,
    secure: bool,
) -> Result<DeliveryOutcome, AdapterError> {
    if text.is_empty() {
        return Ok(DeliveryOutcome::Satisfied);
    }
    let caret = live.caret().map_err(|e| text_error(e, text, secure))?;
    let before = live.read(secure);
    let plan = insert_plan(caret, before.as_deref(), text, live.unit())?;
    let removed = plan.delete.is_some();
    if let Some(range) = plan.delete
        && let Step::Stopped(done) = delete_step(live.delete(range), text, secure)
    {
        return done;
    }
    match insert_step(live.insert(plan.at, text), removed, text, secure) {
        Step::Stopped(done) => done,
        Step::Landed => Ok(DeliveryOutcome::Delivered(match &plan.expected {
            Some(expected) => observe(before.as_deref(), live.read(secure).as_deref(), expected)?,
            None => DeliveryObservation::Unread,
        })),
    }
}

#[cfg(test)]
#[path = "text_write_tests.rs"]
mod text_write_tests;
