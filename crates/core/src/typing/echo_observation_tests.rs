use super::*;
use std::ops::Range;

fn readable(value: &str, selection: Option<Range<usize>>) -> FieldObservation {
    FieldObservation::Readable(FieldSnapshot {
        value: value.to_owned(),
        selection,
    })
}

#[test]
fn a_mid_field_caret_keeps_the_text_on_both_sides() {
    let baseline = Baseline::capture(&readable("hello world", Some(5..5))).expect("baseline");

    assert_eq!(baseline.prefix, "hello");
    assert_eq!(baseline.suffix, " world");
    assert!(baseline.collapsed);
    assert!(baseline.selection_known);
}

#[test]
fn a_selection_keeps_the_text_around_it() {
    let baseline = Baseline::capture(&readable("hello world", Some(6..11))).expect("baseline");

    assert_eq!(baseline.prefix, "hello ");
    assert_eq!(baseline.suffix, "");
    assert!(!baseline.collapsed);
    assert!(baseline.selection_known);
}

#[test]
fn a_value_only_field_keeps_its_value_as_the_prefix() {
    let baseline = Baseline::capture(&readable("hello", None)).expect("baseline");

    assert_eq!(baseline.prefix, "hello");
    assert_eq!(baseline.suffix, "");
    assert!(!baseline.selection_known);
}

#[test]
fn unreadable_and_failed_fields_have_no_baseline() {
    assert_eq!(Baseline::capture(&FieldObservation::Unavailable), None);
    assert_eq!(Baseline::capture(&FieldObservation::Failed), None);
}
