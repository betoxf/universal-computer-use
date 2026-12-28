//! The text of a control that exposes `TextPattern` and no `ValuePattern`.
//!
//! A rich-text body, a document pane, or a code editor carries its content in
//! the pattern's document range. The live read of one element takes it as the
//! element's value, so `get` returns what a person reads. A walk never does:
//! a page-sized document in every node would cost a cross-process read for
//! each text control it visits.
//!
//! A document that could not be read - the pattern call failed, or the
//! deadline left no budget for it - settles the value unread rather than
//! leaving the property read's `Absent` in place, so `get` reports that the
//! text was not observed instead of answering null for text the control holds.

use agent_desktop_core::{AdapterError, Deadline};

use super::element::UIAElement;
use super::properties::ElementProperties;
use super::properties::property_ids::TreeProperty;
use super::properties::property_outcome::{MAX_EVIDENCE_CHARS, PropertyOutcome, PropertyValue};

const DOCUMENT_READ_CHARS: usize = 65_536;

pub(crate) fn wants_document_text(properties: &ElementProperties) -> bool {
    properties.is_true(TreeProperty::TextAvailable)
        && !properties.is_true(TreeProperty::ValueAvailable)
        && !properties.is_secure()
}

pub(crate) fn document_outcome(text: String) -> PropertyOutcome {
    let length = text.chars().count();
    if length > MAX_EVIDENCE_CHARS {
        PropertyOutcome::Oversize(length)
    } else {
        PropertyOutcome::Known(PropertyValue::Text(text))
    }
}

/// Settles a control's `Value` from its document read.
///
/// `document` is the text the read returned, or `None` when it failed or was
/// never attempted because the deadline had gone. Only a `TextPattern` control
/// settles its value this way, and a failed read is `Unknown` rather than the
/// `Absent` or empty `Known` the property read left: `Absent` says the provider
/// implements no such property, which is true of `ValuePattern` here and false
/// of the value, and it satisfies the live read's completeness gate, so `get`
/// would answer null for text the control holds. A control whose value another
/// source already settles - a range control's `RangeValue` - keeps its outcome.
pub(crate) fn settle_document_text(properties: &mut ElementProperties, document: Option<String>) {
    if !wants_document_text(properties) {
        return;
    }
    match document {
        Some(text) => properties.set(TreeProperty::Value, document_outcome(text)),
        None if properties.gated_range_text().is_none() => {
            properties.set(TreeProperty::Value, PropertyOutcome::Unknown);
        }
        None => {}
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn read_live_with_document_text(
    element: &UIAElement,
    deadline: Deadline,
) -> (ElementProperties, Vec<AdapterError>) {
    let (mut properties, errors) = super::properties::read_live_bounded(element, deadline);
    if wants_document_text(&properties) {
        settle_document_text(&mut properties, document_text(element, deadline));
    }
    (properties, errors)
}

#[cfg(target_os = "windows")]
fn document_text(element: &UIAElement, deadline: Deadline) -> Option<String> {
    use uiautomation::patterns::UITextPattern;

    if deadline.is_expired() {
        return None;
    }
    element
        .0
        .get_pattern::<UITextPattern>()
        .and_then(|pattern| pattern.get_document_range())
        .and_then(|range| range.get_text(DOCUMENT_READ_CHARS as i32))
        .ok()
}

#[cfg(test)]
#[path = "document_text_tests.rs"]
mod tests;
