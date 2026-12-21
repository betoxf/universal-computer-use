//! Classifies a field read against the text one chunk should have produced.

use super::chunks::{suffix_from_utf16, utf16_len};
use super::echo_observation::{Baseline, FieldObservation, FieldSnapshot};
use crate::tree::value_matches::normalize_text;

/// What one field read says about the chunk that was just sent. `anchor` is
/// the observed prefix up to the confirmed text, so a later chunk compares
/// against the spelling the field actually stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EchoClass {
    Confirmed {
        anchor: String,
        confirmed_in_chunk_utf16: usize,
        caret_at_anchor: bool,
        selection_known: bool,
    },
    MissingTail {
        anchor: String,
        confirmed_in_chunk_utf16: usize,
        missing_tail: String,
    },
    Pending {
        confirmed_in_chunk_utf16: usize,
    },
    Contradicted {
        confirmed_in_chunk_utf16: usize,
    },
    Unavailable,
}

pub(crate) fn classify(
    baseline: &Baseline,
    expected: &str,
    observation: &FieldObservation,
    final_read: bool,
) -> EchoClass {
    let snapshot = match observation {
        FieldObservation::Unavailable => return EchoClass::Unavailable,
        FieldObservation::Failed => {
            return if final_read {
                EchoClass::Unavailable
            } else {
                EchoClass::Pending {
                    confirmed_in_chunk_utf16: 0,
                }
            };
        }
        FieldObservation::Readable(snapshot) => snapshot,
    };
    if baseline.selection_known && !baseline.collapsed && snapshot.value == baseline.original {
        return classify_unchanged_selection(baseline, expected, snapshot, final_read);
    }
    let Some(middle) = inserted_middle(&snapshot.value, &baseline.prefix, &baseline.suffix) else {
        return EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0,
        };
    };
    if middle == expected
        || (!middle.is_empty()
            && normalize_text(middle).as_ref() == normalize_text(expected).as_ref())
    {
        return confirmed_class(
            baseline,
            format!("{}{}", baseline.prefix, middle),
            utf16_len(expected),
            snapshot,
        );
    }
    if middle.is_empty() {
        return zero_match(baseline, expected, snapshot, final_read);
    }
    let Some((confirmed, missing_tail)) = mapped_prefix(expected, middle) else {
        return EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0,
        };
    };
    if missing_tail.is_empty() {
        return confirmed_class(
            baseline,
            format!("{}{}", baseline.prefix, middle),
            confirmed,
            snapshot,
        );
    }
    if !final_read {
        return EchoClass::Pending {
            confirmed_in_chunk_utf16: confirmed,
        };
    }
    let caret = utf16_len(&baseline.prefix) + utf16_len(middle);
    let caret_at_end = snapshot
        .selection
        .as_ref()
        .is_some_and(|selection| selection.start == selection.end && selection.start == caret);
    if caret_at_end {
        EchoClass::MissingTail {
            anchor: format!("{}{}", baseline.prefix, middle),
            confirmed_in_chunk_utf16: confirmed,
            missing_tail,
        }
    } else {
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: confirmed,
        }
    }
}

fn classify_unchanged_selection(
    baseline: &Baseline,
    expected: &str,
    snapshot: &FieldSnapshot,
    final_read: bool,
) -> EchoClass {
    if let Some(middle) = inserted_middle(&snapshot.value, &baseline.prefix, &baseline.suffix) {
        let same = middle == expected
            || (!middle.is_empty()
                && normalize_text(middle).as_ref() == normalize_text(expected).as_ref());
        let anchor = format!("{}{}", baseline.prefix, middle);
        let anchor_utf16 = utf16_len(&anchor);
        let collapsed_at_end = snapshot.selection.as_ref().is_some_and(|selection| {
            selection.start == selection.end && selection.start == anchor_utf16
        });
        if same && collapsed_at_end {
            return EchoClass::Confirmed {
                anchor,
                confirmed_in_chunk_utf16: utf16_len(expected),
                caret_at_anchor: true,
                selection_known: true,
            };
        }
    }
    if !final_read {
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 0,
        }
    } else {
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0,
        }
    }
}

fn confirmed_class(
    baseline: &Baseline,
    anchor: String,
    confirmed_in_chunk_utf16: usize,
    snapshot: &FieldSnapshot,
) -> EchoClass {
    let anchor_utf16 = utf16_len(&anchor);
    let selection_known = snapshot.selection.is_some();
    let caret_at_anchor = match snapshot.selection.as_ref() {
        Some(selection) => selection.start == selection.end && selection.start == anchor_utf16,
        None => !baseline.selection_known,
    };
    EchoClass::Confirmed {
        anchor,
        confirmed_in_chunk_utf16,
        caret_at_anchor,
        selection_known,
    }
}

fn zero_match(
    baseline: &Baseline,
    expected: &str,
    snapshot: &FieldSnapshot,
    final_read: bool,
) -> EchoClass {
    if !final_read || !baseline.selection_known {
        return EchoClass::Pending {
            confirmed_in_chunk_utf16: 0,
        };
    }
    let untouched = snapshot.value == baseline.original;
    let caret_at_insertion = baseline.collapsed
        && snapshot.selection.as_ref().is_some_and(|selection| {
            selection.start == selection.end && selection.start == utf16_len(&baseline.prefix)
        });
    if untouched && caret_at_insertion {
        return EchoClass::MissingTail {
            anchor: baseline.prefix.clone(),
            confirmed_in_chunk_utf16: 0,
            missing_tail: expected.to_owned(),
        };
    }
    EchoClass::Contradicted {
        confirmed_in_chunk_utf16: 0,
    }
}

fn inserted_middle<'a>(value: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let end = value.len().checked_sub(suffix.len())?;
    if end < prefix.len() || !value.starts_with(prefix) || !value.ends_with(suffix) {
        return None;
    }
    Some(&value[prefix.len()..end])
}

fn mapped_prefix(expected: &str, middle: &str) -> Option<(usize, String)> {
    let normalized_expected = normalize_text(expected);
    let normalized_middle = normalize_text(middle);
    if !normalized_expected
        .as_ref()
        .starts_with(normalized_middle.as_ref())
    {
        return None;
    }
    let target = utf16_len(normalized_middle.as_ref());
    if target == 0 {
        return Some((0, expected.to_owned()));
    }
    let mut raw = 0;
    let mut normalized = 0;
    let mut characters = expected.chars().peekable();
    while let Some(character) = characters.next() {
        let (raw_units, normalized_units) = if character == '\r' {
            if characters.peek() == Some(&'\n') {
                characters.next();
                (2, 1)
            } else {
                (1, 1)
            }
        } else {
            (character.len_utf16(), character.len_utf16())
        };
        raw += raw_units;
        normalized += normalized_units;
        if normalized == target {
            let tail = suffix_from_utf16(expected, raw)?.to_owned();
            return Some((raw, tail));
        }
        if normalized > target {
            return None;
        }
    }
    (normalized == target).then(|| (raw, String::new()))
}

#[cfg(test)]
#[path = "echo_classify_tests.rs"]
mod tests;
