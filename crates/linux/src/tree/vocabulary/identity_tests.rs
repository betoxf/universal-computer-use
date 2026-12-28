use agent_desktop_core::{ElementIdentifier, IdentifierKind};

use super::{identifier_evidence, may_take_id_attribute};
use crate::tree::Field;
use crate::tree::test_support::helpers::attributes;

fn id(value: &str) -> Field<String> {
    Field::Present(value.to_owned())
}

fn native(value: &str) -> ElementIdentifier {
    ElementIdentifier {
        kind: IdentifierKind::AxIdentifier,
        value: value.to_owned(),
    }
}

fn dom(value: &str) -> ElementIdentifier {
    ElementIdentifier {
        kind: IdentifierKind::AxDomIdentifier,
        value: value.to_owned(),
    }
}

#[test]
fn a_dotted_qt_id_is_kept_whole() {
    let evidence = identifier_evidence(
        &id("QApplication.mainWin.centralPane.nameEdit"),
        &attributes(&[]),
        false,
        false,
    );
    assert_eq!(
        evidence.identifiers(),
        [native("QApplication.mainWin.centralPane.nameEdit")]
    );
    assert!(evidence.is_complete());
}

#[test]
fn a_qt_id_ending_in_a_class_name_is_kept_whole() {
    let value = "QApplication.MainWindow#1.DiagnosticsView.QLineEdit";
    let evidence = identifier_evidence(&id(value), &attributes(&[]), false, true);
    assert_eq!(evidence.identifiers(), [native(value)]);
    assert!(evidence.is_complete());
}

#[test]
fn twins_whose_class_tail_ids_differ_carry_different_identifiers() {
    let first = identifier_evidence(
        &id("QApplication.A.QLineEdit"),
        &attributes(&[]),
        false,
        true,
    );
    let second = identifier_evidence(
        &id("QApplication.B.QLineEdit"),
        &attributes(&[]),
        false,
        true,
    );
    assert_ne!(first.identifiers(), second.identifiers());
}

#[test]
fn twins_with_the_same_class_tail_id_carry_equal_identifiers() {
    let first = identifier_evidence(
        &id("QApplication.A.QLineEdit"),
        &attributes(&[]),
        false,
        true,
    );
    let second = identifier_evidence(
        &id("QApplication.A.QLineEdit"),
        &attributes(&[]),
        false,
        true,
    );
    assert_eq!(first.identifiers(), second.identifiers());
}

#[test]
fn a_dom_id_counts_only_inside_a_web_document() {
    let attrs = attributes(&[("id", "showOnStartup"), ("tag", "div")]);
    let inside = identifier_evidence(&id(""), &attrs, true, true);
    assert_eq!(inside.identifiers(), [dom("showOnStartup")]);
    let outside = identifier_evidence(&id(""), &attrs, false, true);
    assert_eq!(outside.identifiers(), [native("showOnStartup")]);
    assert!(outside.is_complete());
}

#[test]
fn a_toolkit_that_reports_no_view_ids_ignores_the_id_attribute() {
    let attrs = attributes(&[("id", "view_1026")]);
    let other = identifier_evidence(&id(""), &attrs, false, false);
    assert!(other.identifiers().is_empty());
    assert!(other.is_complete());
    let reporting = identifier_evidence(&id(""), &attrs, false, true);
    assert_eq!(reporting.identifiers(), [native("view_1026")]);
}

#[test]
fn only_a_node_with_no_accessible_id_and_an_id_attribute_may_take_it() {
    let attrs = attributes(&[("id", "view_1")]);
    assert!(may_take_id_attribute(&id(""), &attrs, false));
    assert!(may_take_id_attribute(&Field::Absent, &attrs, false));
    assert!(!may_take_id_attribute(&id("QApplication.x"), &attrs, false));
    assert!(!may_take_id_attribute(&id(""), &attrs, true));
    assert!(!may_take_id_attribute(&id(""), &attributes(&[]), false));
}

#[test]
fn a_view_id_attribute_separates_twins_that_have_no_accessible_id() {
    let first = identifier_evidence(&id(""), &attributes(&[("id", "view_1026")]), false, true);
    let second = identifier_evidence(
        &Field::Absent,
        &attributes(&[("id", "view_1027")]),
        false,
        true,
    );
    assert_eq!(first.identifiers(), [native("view_1026")]);
    assert_ne!(first.identifiers(), second.identifiers());
}

#[test]
fn an_accessible_id_wins_over_the_id_attribute_outside_a_web_document() {
    let attrs = attributes(&[("id", "view_7")]);
    let evidence = identifier_evidence(&id("QApplication.chat"), &attrs, false, true);
    assert_eq!(evidence.identifiers(), [native("QApplication.chat")]);
}

#[test]
fn a_node_with_no_id_attribute_stays_without_an_identifier() {
    let evidence = identifier_evidence(
        &id(""),
        &attributes(&[("class", "PageActionView")]),
        false,
        true,
    );
    assert!(evidence.identifiers().is_empty());
    assert!(evidence.is_complete());
}

#[test]
fn the_dom_id_is_preferred_and_the_native_id_is_kept() {
    let attrs = attributes(&[("id", "chat")]);
    let evidence = identifier_evidence(&id("QApplication.chat"), &attrs, true, true);
    assert_eq!(
        evidence.identifiers(),
        [dom("chat"), native("QApplication.chat")]
    );
    assert_eq!(evidence.preferred_identifier(), Some(&dom("chat")));
}

#[test]
fn a_blank_id_is_absent_and_a_failed_read_is_unknown() {
    let blank = identifier_evidence(&id(""), &attributes(&[]), true, true);
    assert!(blank.identifiers().is_empty());
    assert!(blank.is_complete());
    let absent = identifier_evidence(&Field::Absent, &attributes(&[]), true, true);
    assert!(absent.is_complete());
    let failed = identifier_evidence(
        &Field::Failed("gone".to_owned()),
        &attributes(&[]),
        true,
        true,
    );
    assert!(failed.identifiers().is_empty());
    assert!(!failed.is_complete());
    let attrs_failed = identifier_evidence(&id(""), &Field::Failed("gone".to_owned()), true, true);
    assert!(!attrs_failed.is_complete());
    let outside = identifier_evidence(&id(""), &Field::Failed("gone".to_owned()), false, true);
    assert!(!outside.is_complete());
}
