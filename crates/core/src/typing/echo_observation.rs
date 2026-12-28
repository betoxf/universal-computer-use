//! The field reads echo typing classifies: a value, a UTF-16 selection, and a
//! baseline captured before the first chunk is sent.

use std::ops::Range;

use super::chunks::{prefix_by_utf16, suffix_from_utf16};

/// The field's value and selection as one read returned them, in UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldSnapshot {
    pub value: String,
    pub selection: Option<Range<usize>>,
}

/// One read of the target field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldObservation {
    Readable(FieldSnapshot),
    Unavailable,
    Failed,
}

/// The observed text before the insertion point and after the replaced
/// selection. A field whose selection cannot be read keeps its whole value as
/// the prefix and appends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Baseline {
    pub(crate) original: String,
    pub(crate) prefix: String,
    pub(crate) suffix: String,
    pub(crate) collapsed: bool,
    pub(crate) selection_known: bool,
}

impl Baseline {
    pub(crate) fn capture(observation: &FieldObservation) -> Option<Self> {
        let FieldObservation::Readable(snapshot) = observation else {
            return None;
        };
        let original = snapshot.value.clone();
        match &snapshot.selection {
            Some(selection) if selection.start <= selection.end => {
                let prefix = prefix_by_utf16(&snapshot.value, selection.start)?;
                let suffix = suffix_from_utf16(&snapshot.value, selection.end)?;
                Some(Self {
                    original,
                    prefix: prefix.to_owned(),
                    suffix: suffix.to_owned(),
                    collapsed: selection.start == selection.end,
                    selection_known: true,
                })
            }
            Some(_) => None,
            None if snapshot.value.is_empty() => Some(Self {
                original,
                prefix: String::new(),
                suffix: String::new(),
                collapsed: false,
                selection_known: false,
            }),
            None => Some(Self {
                prefix: original.clone(),
                original,
                suffix: String::new(),
                collapsed: false,
                selection_known: false,
            }),
        }
    }
}

#[cfg(test)]
#[path = "echo_observation_tests.rs"]
mod tests;
