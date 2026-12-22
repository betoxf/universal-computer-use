use super::*;
use agent_desktop_core::PermissionScope;

fn scope_of(json: &str) -> PermissionScope {
    parse_and_validate(json)
        .expect("batch entries parse")
        .permission_scope()
}

#[test]
fn an_accessibility_only_batch_never_asks_for_screen_recording() {
    let scope = scope_of(
        r#"[{"command":"get","args":{"ref_id":"@s8f3k2p9:e1"}},
            {"command":"wait","args":{"text":"Ready"}}]"#,
    );

    assert_eq!(scope, PermissionScope::ACCESSIBILITY);
}

#[test]
fn a_screenshot_entry_adds_screen_recording_to_the_batch_scope() {
    let scope = scope_of(
        r#"[{"command":"get","args":{"ref_id":"@s8f3k2p9:e1"}},
            {"command":"screenshot","args":{}}]"#,
    );

    assert_eq!(scope, PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING);
}

#[test]
fn a_status_entry_widens_the_batch_scope_to_every_permission() {
    assert_eq!(
        scope_of(r#"[{"command":"status","args":{}}]"#),
        PermissionScope::ALL
    );
}

#[test]
fn a_duration_only_batch_asks_for_no_permission() {
    assert!(
        scope_of(r#"[{"command":"wait","args":{"ms":50}}]"#).is_empty(),
        "a batch of sleeps reads no platform permission"
    );
}
