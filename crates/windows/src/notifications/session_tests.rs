use agent_desktop_core::{ErrorCode, InteractionPolicy};

use super::closed_center_policy_error;

#[test]
fn a_closed_center_is_policy_denied_headlessly() {
    let error = closed_center_policy_error(InteractionPolicy::headless());

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert!(
        error
            .suggestion
            .as_deref()
            .is_some_and(|value| value.contains("--headed"))
    );
}
