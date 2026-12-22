use super::*;

#[test]
fn secure_fields_are_refused_before_any_value_read() {
    assert!(!readable_role(Some("AXSecureTextField".into()), None));
    assert!(!readable_role(
        Some("AXTextField".into()),
        Some("AXSecureTextField".into())
    ));
}

#[test]
fn unknown_or_missing_roles_are_refused() {
    assert!(!readable_role(None, None));
    assert!(!readable_role(Some("AXButton".into()), None));
}

#[test]
fn text_roles_are_readable() {
    assert!(readable_role(Some("AXTextField".into()), None));
    assert!(readable_role(Some("AXTextArea".into()), None));
    assert!(readable_role(Some("AXComboBox".into()), None));
}
