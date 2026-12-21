use super::*;

fn reads(value_available: bool, text_available: bool, secure: bool) -> ElementProperties {
    ElementProperties::from_reads(vec![
        (
            TreeProperty::ValueAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(value_available)),
        ),
        (
            TreeProperty::TextAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(text_available)),
        ),
        (
            TreeProperty::IsPassword,
            PropertyOutcome::Known(PropertyValue::Flag(secure)),
        ),
    ])
}

#[test]
fn document_text_is_read_only_for_a_text_pattern_with_no_value_pattern_and_no_secrecy() {
    for value_available in [false, true] {
        for text_available in [false, true] {
            for secure in [false, true] {
                let expected = !value_available && text_available && !secure;
                assert_eq!(
                    wants_document_text(&reads(value_available, text_available, secure)),
                    expected,
                    "value {value_available} text {text_available} secure {secure}"
                );
            }
        }
    }
}

#[test]
fn a_document_past_the_evidence_bound_is_an_oversize_observation_never_a_prefix() {
    for length in [0, 1, MAX_EVIDENCE_CHARS - 1, MAX_EVIDENCE_CHARS] {
        assert!(matches!(
            document_outcome("a".repeat(length)),
            PropertyOutcome::Known(PropertyValue::Text(_))
        ));
    }
    for length in [MAX_EVIDENCE_CHARS + 1, MAX_EVIDENCE_CHARS * 4] {
        assert_eq!(
            document_outcome("a".repeat(length)),
            PropertyOutcome::Oversize(length)
        );
    }
}

fn text_pattern_control(value: PropertyOutcome) -> ElementProperties {
    ElementProperties::from_reads(vec![
        (TreeProperty::Value, value),
        (
            TreeProperty::ValueAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(false)),
        ),
        (
            TreeProperty::TextAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(true)),
        ),
    ])
}

#[test]
fn an_unread_document_leaves_the_value_unknown_not_absent_and_not_empty() {
    for value in [
        PropertyOutcome::Absent,
        PropertyOutcome::Known(PropertyValue::Text(String::new())),
    ] {
        let mut properties = text_pattern_control(value.clone());
        settle_document_text(&mut properties, None);
        assert_eq!(
            properties.get(TreeProperty::Value),
            PropertyOutcome::Unknown,
            "left behind {value:?}"
        );
    }
}

#[test]
fn a_read_document_is_the_value() {
    let mut properties = text_pattern_control(PropertyOutcome::Absent);
    settle_document_text(&mut properties, Some("the document".into()));
    assert_eq!(
        properties.get(TreeProperty::Value),
        PropertyOutcome::Known(PropertyValue::Text("the document".into()))
    );
}

#[test]
fn a_control_whose_value_does_not_come_from_a_document_keeps_its_outcome() {
    for (value_available, text_available) in [(true, true), (false, false), (true, false)] {
        let mut properties = ElementProperties::from_reads(vec![
            (TreeProperty::Value, PropertyOutcome::Absent),
            (
                TreeProperty::ValueAvailable,
                PropertyOutcome::Known(PropertyValue::Flag(value_available)),
            ),
            (
                TreeProperty::TextAvailable,
                PropertyOutcome::Known(PropertyValue::Flag(text_available)),
            ),
        ]);
        settle_document_text(&mut properties, None);
        assert_eq!(
            properties.get(TreeProperty::Value),
            PropertyOutcome::Absent,
            "value pattern {value_available} text pattern {text_available}"
        );
    }
}

#[test]
fn a_range_control_reads_its_number_when_the_document_cannot_be_read() {
    use crate::tree::properties::element_properties::ResolvedVocabulary;

    let mut properties = ElementProperties::from_reads(vec![
        (TreeProperty::Value, PropertyOutcome::Absent),
        (
            TreeProperty::ValueAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(false)),
        ),
        (
            TreeProperty::TextAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(true)),
        ),
        (
            TreeProperty::RangeValueAvailable,
            PropertyOutcome::Known(PropertyValue::Flag(true)),
        ),
        (
            TreeProperty::RangeValue,
            PropertyOutcome::Known(PropertyValue::Real(7.0)),
        ),
    ]);
    settle_document_text(&mut properties, None);
    assert_eq!(properties.get(TreeProperty::Value), PropertyOutcome::Absent);
    assert_eq!(
        properties
            .locator_evidence(ResolvedVocabulary::unknown())
            .value,
        agent_desktop_core::LocatorField::Known("7".to_string())
    );
}
