//! The field reads echo-paced typing classifies: a value or document read plus
//! the caret, bounded so a large document never costs a whole-document read per
//! chunk.

use agent_desktop_core::Deadline;
use agent_desktop_core::typing::{FieldObservation, FieldSnapshot};
use std::ops::Range;
use uiautomation::patterns::{UITextPattern, UIValuePattern};
use uiautomation::types::TextPatternRangeEndpoint;

use crate::tree::element::UIAElement;
use crate::tree::properties::ElementProperties;
use crate::tree::properties::property_ids::TreeProperty;
use crate::tree::properties::read_one;

/// The largest field, in UTF-16 code units, that echo typing accepts before it
/// sends anything. Later reads add the request's own length to this bound, so a
/// field that grows as it is typed keeps echoing.
pub(crate) const MAX_ECHO_FIELD_UTF16: usize = 16_384;

fn read_cap(limit: usize) -> i32 {
    i32::try_from(limit.saturating_add(1)).unwrap_or(i32::MAX)
}

fn within_limit(text: &str, limit: usize) -> bool {
    text.encode_utf16().count() <= limit
}

/// Removes the single paragraph mark a RichEdit appends to its value, so a real
/// trailing line break survives.
fn strip_rich_edit_mark(value: String, rich_edit: bool) -> String {
    match value.strip_suffix('\r') {
        Some(content) if rich_edit => content.to_owned(),
        _ => value,
    }
}

enum EchoSource {
    Value {
        value: UIValuePattern,
        text: Option<UITextPattern>,
    },
    Text(UITextPattern),
}

/// One prepared echo read of a text field: the patterns that answer it and
/// whether the control appends a paragraph mark.
pub(crate) struct EchoProbe {
    source: EchoSource,
    rich_edit: bool,
}

impl EchoProbe {
    /// Prepares an echo read, or answers `None` when the field is secure or
    /// publishes no readable pattern. Never reads a secure field's value.
    pub(crate) fn prepare(element: &UIAElement, deadline: Deadline) -> Option<Self> {
        deadline.ensure_remaining().ok()?;
        if element.0.is_password().unwrap_or(true) {
            return None;
        }
        let text = element.0.get_pattern::<UITextPattern>().ok();
        let rich_edit = ElementProperties::from_reads(vec![(
            TreeProperty::ClassName,
            read_one(element, TreeProperty::ClassName),
        )])
        .is_rich_edit();
        match element.0.get_pattern::<UIValuePattern>() {
            Ok(value) => Some(Self {
                source: EchoSource::Value { value, text },
                rich_edit,
            }),
            Err(_) => text.map(|pattern| Self {
                source: EchoSource::Text(pattern),
                rich_edit,
            }),
        }
    }

    /// Reads the field once, without probing a pattern again: a secure,
    /// unreadable or oversize field never answers as text that did not land.
    pub(crate) fn observe(&mut self, deadline: Deadline, limit: usize) -> FieldObservation {
        if deadline.ensure_remaining().is_err() {
            return FieldObservation::Failed;
        }
        match &self.source {
            EchoSource::Value { value, text } => match value.get_value() {
                Ok(value) => {
                    let value = strip_rich_edit_mark(value, self.rich_edit);
                    if !within_limit(&value, limit) {
                        return FieldObservation::Unavailable;
                    }
                    let selection = text
                        .as_ref()
                        .and_then(|pattern| caret(pattern, &value, deadline, limit));
                    FieldObservation::Readable(FieldSnapshot { value, selection })
                }
                Err(_) => FieldObservation::Failed,
            },
            EchoSource::Text(pattern) => {
                let value = match pattern
                    .get_document_range()
                    .and_then(|range| range.get_text(read_cap(limit)))
                {
                    Ok(text) => strip_rich_edit_mark(text, self.rich_edit),
                    Err(_) => return FieldObservation::Failed,
                };
                if !within_limit(&value, limit) {
                    return FieldObservation::Unavailable;
                }
                let selection = caret(pattern, &value, deadline, limit);
                FieldObservation::Readable(FieldSnapshot { value, selection })
            }
        }
    }
}

/// Validates and computes a UTF-16 selection range bounded by `limit` and
/// within `value`'s UTF-16 length.
fn selection_range(
    before: &str,
    selected: &str,
    value: &str,
    limit: usize,
) -> Option<Range<usize>> {
    if !within_limit(before, limit) || !within_limit(selected, limit) {
        return None;
    }
    let start = before.encode_utf16().count();
    let end = start.checked_add(selected.encode_utf16().count())?;
    (end <= value.encode_utf16().count()).then_some(start..end)
}

/// The selection as UTF-16 offsets, derived from the prefix's own length
/// because a provider's range endpoints are not character counts.
fn caret(
    pattern: &UITextPattern,
    value: &str,
    deadline: Deadline,
    limit: usize,
) -> Option<Range<usize>> {
    if value.is_empty() {
        return Some(0..0);
    }
    deadline.ensure_remaining().ok()?;
    let mut selections = pattern.get_selection().ok()?;
    if selections.len() != 1 {
        return None;
    }
    let selection = selections.pop()?;
    let prefix = pattern.get_document_range().ok()?;
    prefix
        .move_endpoint_by_range(
            TextPatternRangeEndpoint::End,
            &selection,
            TextPatternRangeEndpoint::Start,
        )
        .ok()?;
    let before = prefix.get_text(read_cap(limit)).ok()?;
    let selected = selection.get_text(read_cap(limit)).ok()?;
    selection_range(&before, &selected, value, limit)
}

#[cfg(test)]
#[path = "echo_text_tests.rs"]
mod tests;
