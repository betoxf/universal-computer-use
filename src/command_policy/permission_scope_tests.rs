use super::*;

#[test]
fn accessibility_commands_request_only_the_accessibility_scope() {
    for command in [
        cli(&["snapshot"]),
        cli(&["click", VALID_REF_ID]),
        cli(&["get", VALID_REF_ID]),
        cli(&["find", "--text", "Save"]),
        cli_wait(&["--text", "hi"]),
    ] {
        assert_eq!(
            permission_scope(&command),
            PermissionScope::ACCESSIBILITY,
            "{}",
            command.name()
        );
    }
}

#[test]
fn a_screenshot_requests_screen_recording_and_adds_accessibility_for_a_window() {
    assert_eq!(
        permission_scope(&cli(&["screenshot"])),
        PermissionScope::SCREEN_RECORDING
    );
    for arguments in [
        &["screenshot", "--app", "Finder"][..],
        &["screenshot", "--window-id", "w-1"],
    ] {
        assert_eq!(
            permission_scope(&cli(arguments)),
            PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING,
            "{arguments:?}"
        );
    }
}

#[test]
fn status_and_permissions_request_every_permission() {
    for command in [Commands::Status, cli(&["permissions"])] {
        assert_eq!(permission_scope(&command), PermissionScope::ALL);
    }
}

#[test]
fn visual_debug_adds_screen_recording_to_the_scope() {
    let scope = PermissionScope::ACCESSIBILITY;
    assert_eq!(debug_scope(scope, false), scope);
    assert_eq!(
        debug_scope(scope, true),
        PermissionScope::ACCESSIBILITY_AND_SCREEN_RECORDING
    );
}
