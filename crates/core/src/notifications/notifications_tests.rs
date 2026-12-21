use super::verify_notification_identity;
use crate::{ErrorCode, NotificationFilter, NotificationIdentity, NotificationInfo};

#[test]
fn default_filter_is_unfiltered() {
    let filter = NotificationFilter::default();
    assert!(filter.app.is_none());
    assert!(filter.text.is_none());
    assert!(filter.limit.is_none());
}

#[test]
fn default_identity_is_empty_and_matches_everything() {
    let identity = NotificationIdentity::default();
    assert!(identity.is_empty());
    assert!(identity.matches(&sample_info("Messages", "Hi")));
    assert!(identity.matches(&sample_info("Slack", "New")));
}

#[test]
fn empty_string_fields_do_not_form_an_identity() {
    let identity = NotificationIdentity {
        expected_app: Some(String::new()),
        expected_title: None,
    };
    assert!(identity.is_empty());
}

#[test]
fn present_identity_fields_must_match() {
    let app_only = NotificationIdentity {
        expected_app: Some("Messages".into()),
        expected_title: None,
    };
    assert!(app_only.matches(&sample_info("Messages", "anything")));
    assert!(!app_only.matches(&sample_info("Slack", "anything")));

    let title_only = NotificationIdentity {
        expected_app: None,
        expected_title: Some("Meeting".into()),
    };
    assert!(title_only.matches(&sample_info("Calendar", "Meeting")));
    assert!(!title_only.matches(&sample_info("Calendar", "Reminder")));

    let both = NotificationIdentity {
        expected_app: Some("Calendar".into()),
        expected_title: Some("Meeting".into()),
    };
    assert!(both.matches(&sample_info("Calendar", "Meeting")));
    assert!(!both.matches(&sample_info("Calendar", "Other")));
    assert!(!both.matches(&sample_info("Other", "Meeting")));
}

#[test]
fn absent_identity_accepts_any_entry() {
    let entry = indexed_info(3, "Calendar", "Meeting");
    assert!(verify_notification_identity(3, None, &entry).is_ok());
    assert!(
        verify_notification_identity(3, Some(&NotificationIdentity::default()), &entry).is_ok()
    );
}

#[test]
fn empty_identity_accepts_any_entry() {
    let entry = indexed_info(3, "Calendar", "Meeting");
    let expected = NotificationIdentity {
        expected_app: Some(String::new()),
        expected_title: None,
    };
    assert!(verify_notification_identity(3, Some(&expected), &entry).is_ok());
}

#[test]
fn matching_identity_accepts_the_entry() {
    let entry = indexed_info(3, "Calendar", "Meeting");
    let expected = NotificationIdentity {
        expected_app: Some("Calendar".into()),
        expected_title: Some("Meeting".into()),
    };
    assert!(verify_notification_identity(3, Some(&expected), &entry).is_ok());
}

#[test]
fn mismatched_identity_reports_notification_not_found_with_the_index() {
    let expected = NotificationIdentity {
        expected_app: Some("Calendar".into()),
        expected_title: Some("Meeting".into()),
    };
    let error =
        verify_notification_identity(3, Some(&expected), &indexed_info(3, "Calendar", "Reminder"))
            .expect_err("a different title must not verify");
    assert_eq!(error.code, ErrorCode::NotificationNotFound);
    assert_eq!(
        error.message,
        "Notification at index 3 no longer matches its expected identity"
    );
    assert_eq!(
        error.suggestion.as_deref(),
        Some("Run list-notifications again and retry with the freshly-observed index")
    );
}

#[test]
fn serialization_omits_absent_and_empty_fields() {
    let json = serde_json::to_value(sample_info("Messages", "New message")).unwrap();
    assert!(!json.as_object().unwrap().contains_key("body"));
    assert!(!json.as_object().unwrap().contains_key("actions"));
}

#[test]
fn serialization_includes_present_fields() {
    let info = NotificationInfo {
        index: 2,
        app_name: "Slack".into(),
        title: "Channel update".into(),
        body: Some("New message in #general".into()),
        actions: vec!["Reply".into(), "Open".into()],
    };
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["body"], "New message in #general");
    assert_eq!(json["actions"], serde_json::json!(["Reply", "Open"]));
}

fn sample_info(app: &str, title: &str) -> NotificationInfo {
    indexed_info(1, app, title)
}

fn indexed_info(index: usize, app: &str, title: &str) -> NotificationInfo {
    NotificationInfo {
        index,
        app_name: app.into(),
        title: title.into(),
        body: None,
        actions: vec![],
    }
}
