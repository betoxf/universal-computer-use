use super::*;
use std::ops::Range;

fn baseline(original: &str, prefix: &str, suffix: &str, collapsed: bool) -> Baseline {
    Baseline {
        original: original.to_owned(),
        prefix: prefix.to_owned(),
        suffix: suffix.to_owned(),
        collapsed,
        selection_known: true,
    }
}

fn readable(value: &str, selection: Option<Range<usize>>) -> FieldObservation {
    FieldObservation::Readable(FieldSnapshot {
        value: value.to_owned(),
        selection,
    })
}

#[test]
fn a_full_chunk_at_its_position_is_confirmed() {
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "hi",
            &readable("hi", Some(2..2)),
            false
        ),
        EchoClass::Confirmed {
            anchor: "hi".into(),
            confirmed_in_chunk_utf16: 2,
            caret_at_anchor: true,
            selection_known: true,
        }
    );
}

#[test]
fn a_field_that_stores_crlf_confirms_with_its_observed_anchor() {
    assert_eq!(
        classify(
            &baseline("a\r\nb", "", "", true),
            "a\nb",
            &readable("a\r\nb", Some(4..4)),
            false
        ),
        EchoClass::Confirmed {
            anchor: "a\r\nb".into(),
            confirmed_in_chunk_utf16: 3,
            caret_at_anchor: true,
            selection_known: true,
        }
    );
}

#[test]
fn a_second_chunk_compares_against_the_observed_anchor() {
    assert_eq!(
        classify(
            &baseline("a\r\n", "a\r\n", "", true),
            "b\nc",
            &readable("a\r\nb\r\nc", Some(7..7)),
            false
        ),
        EchoClass::Confirmed {
            anchor: "a\r\nb\r\nc".into(),
            confirmed_in_chunk_utf16: 3,
            caret_at_anchor: true,
            selection_known: true,
        }
    );
}

#[test]
fn a_partial_crlf_prefix_maps_to_the_request_units() {
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "a\nb",
            &readable("a\r\n", Some(3..3)),
            true
        ),
        EchoClass::MissingTail {
            anchor: "a\r\n".into(),
            confirmed_in_chunk_utf16: 2,
            missing_tail: "b".into(),
        }
    );
}

#[test]
fn a_short_prefix_is_a_missing_tail_only_at_the_deadline() {
    let observation = readable("hel", Some(3..3));
    let baseline = baseline("", "", "", true);

    assert_eq!(
        classify(&baseline, "hello", &observation, false),
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 3
        }
    );
    assert_eq!(
        classify(&baseline, "hello", &observation, true),
        EchoClass::MissingTail {
            anchor: "hel".into(),
            confirmed_in_chunk_utf16: 3,
            missing_tail: "lo".into(),
        }
    );
}

#[test]
fn a_short_prefix_with_the_caret_elsewhere_is_contradicted() {
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "hello",
            &readable("hel", Some(1..1)),
            true
        ),
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 3
        }
    );
}

#[test]
fn a_rewrite_is_contradicted() {
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "teh",
            &readable("the", Some(3..3)),
            false
        ),
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0
        }
    );
}

#[test]
fn a_zero_match_at_the_caret_is_the_only_zero_match_retry() {
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "abc",
            &readable("", Some(0..0)),
            true
        ),
        EchoClass::MissingTail {
            anchor: "".into(),
            confirmed_in_chunk_utf16: 0,
            missing_tail: "abc".into(),
        }
    );
    assert_eq!(
        classify(
            &baseline("", "", "", true),
            "abc",
            &readable("", None),
            true
        ),
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0
        }
    );
}

#[test]
fn an_unchanged_non_empty_selection_is_contradicted() {
    assert_eq!(
        classify(
            &baseline("abc", "", "", false),
            "abc",
            &readable("abc", Some(0..3)),
            true
        ),
        EchoClass::Contradicted {
            confirmed_in_chunk_utf16: 0
        }
    );
}

#[test]
fn a_value_only_partial_stays_pending() {
    let mut baseline = baseline("hel", "hel", "", false);
    baseline.selection_known = false;

    assert_eq!(
        classify(&baseline, "lo", &readable("hel", None), true),
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 0
        }
    );
}

#[test]
fn unavailable_and_failed_reads_are_classified() {
    let baseline = baseline("", "", "", true);
    assert_eq!(
        classify(&baseline, "hi", &FieldObservation::Unavailable, false),
        EchoClass::Unavailable
    );
    assert_eq!(
        classify(&baseline, "hi", &FieldObservation::Failed, false),
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 0
        }
    );
    assert_eq!(
        classify(&baseline, "hi", &FieldObservation::Failed, true),
        EchoClass::Unavailable
    );
}

#[test]
fn selection_replacement_waits_while_unchanged_and_confirms_identical_collapsed_replacement() {
    let base = baseline("abc", "", "", false);
    assert_eq!(
        classify(&base, "abc", &readable("abc", Some(0..3)), false),
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 0
        }
    );
    assert_eq!(
        classify(&base, "abc", &readable("abc", Some(3..3)), false),
        EchoClass::Confirmed {
            anchor: "abc".into(),
            confirmed_in_chunk_utf16: 3,
            caret_at_anchor: true,
            selection_known: true,
        }
    );
}

#[test]
fn dropped_lf_after_existing_lone_cr_never_falsely_confirms() {
    let base = baseline("x\r", "x\r", "", true);
    assert_eq!(
        classify(&base, "\n", &readable("x\r", Some(2..2)), false),
        EchoClass::Pending {
            confirmed_in_chunk_utf16: 0
        }
    );
    assert_eq!(
        classify(&base, "\n", &readable("x\r", Some(2..2)), true),
        EchoClass::MissingTail {
            anchor: "x\r".into(),
            confirmed_in_chunk_utf16: 0,
            missing_tail: "\n".into(),
        }
    );
}
