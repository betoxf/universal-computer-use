use super::{is_panel_role_subrole, post_trigger_failure, trigger_clock};
use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionPolicy, RetryDisposition,
};

#[test]
fn the_clock_is_not_pressed_when_the_policy_forbids_the_foreground() {
    let deadline = Deadline::standard().expect("deadline");
    let refusal = trigger_clock(InteractionPolicy::headless(), deadline).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::PolicyDenied);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    assert_eq!(refusal.disposition.retry(), RetryDisposition::Safe);
    let details = refusal.details.expect("details");
    assert_eq!(details["foreground_effect"], true);
    assert_eq!(details["kind"], "shows_menu");
}

#[test]
fn the_panel_is_a_system_dialog_window_only() {
    let window = Some("AXWindow");
    assert!(is_panel_role_subrole(window, Some("AXSystemDialog")));
    assert!(!is_panel_role_subrole(window, Some("AXDialog")));
    assert!(!is_panel_role_subrole(
        Some("AXSheet"),
        Some("AXSystemDialog")
    ));
    assert!(!is_panel_role_subrole(None, Some("AXSystemDialog")));
}

#[test]
fn post_trigger_failure_is_unsafe_and_tells_the_caller_to_inspect_first() {
    let error = post_trigger_failure(AdapterError::timeout("notification center did not open"));
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(error.disposition.retry(), RetryDisposition::Unsafe);
    let suggestion = error.suggestion.expect("suggestion");
    assert!(suggestion.contains("toggles Notification Center closed"));
    assert!(suggestion.contains("snapshot --surface notification-center"));
}
