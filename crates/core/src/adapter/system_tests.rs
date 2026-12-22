use super::*;

struct DefaultOnly;
impl SystemOps for DefaultOnly {}

#[test]
fn default_interaction_lease_is_unsupported_in_test_builds_too() {
    let error = match DefaultOnly.acquire_interaction_lease(crate::Deadline::standard().unwrap()) {
        Ok(_) => panic!("default lease must fail closed"),
        Err(error) => error,
    };

    assert_eq!(error.code, crate::ErrorCode::PlatformNotSupported);
}

#[test]
fn default_surfaces_fail_closed() {
    assert!(DefaultOnly.supported_surfaces().is_empty());
}

#[test]
fn default_cursor_overlay_refuses_as_platform_not_supported() {
    let config = crate::CursorOverlayConfig::enabled(None, 6).expect("valid config");
    let instruction =
        crate::CursorOverlayInstruction::new(crate::Point { x: 20.0, y: 40.0 }, &config, true)
            .expect("valid instruction");
    let control = crate::CursorOverlayControl::present("test-session".into(), instruction);

    let error = match DefaultOnly.update_cursor_overlay(&control) {
        Ok(_) => panic!("default cursor overlay must fail closed"),
        Err(error) => error,
    };

    assert_eq!(error.code, crate::ErrorCode::PlatformNotSupported);
    assert!(DefaultOnly.run_cursor_overlay_child().is_none());
}

#[test]
fn default_permission_report_is_unknown_not_denied() {
    let report = DefaultOnly
        .permission_report(crate::Deadline::standard().unwrap())
        .expect("default permission report must not error");

    assert_eq!(report.accessibility, crate::PermissionState::Unknown);
    assert!(!report.accessibility_denied());
    assert!(DefaultOnly.unknown_accessibility_means_unsupported());
}

#[test]
fn an_empty_scope_reads_no_permission_through_the_default() {
    let report = DefaultOnly
        .permission_report_for(
            crate::PermissionScope::NONE,
            crate::Deadline::standard().unwrap(),
        )
        .expect("an empty scope never fails");

    assert_eq!(report, crate::PermissionReport::default());
}

#[test]
fn a_non_empty_scope_falls_back_to_the_adapter_report() {
    let report = DefaultOnly
        .permission_report_for(
            crate::PermissionScope::ACCESSIBILITY,
            crate::Deadline::standard().unwrap(),
        )
        .expect("the default report is never an error");

    assert_eq!(report.accessibility, crate::PermissionState::Unknown);
}

#[test]
fn default_ref_focus_window_preserves_saved_evidence_without_native_reads() {
    let mut entry = crate::adapter::minimal_ref_entry("menuitem", Some("Choice"));
    entry.source.source_window_id = Some("opaque-window".into());
    entry.source.source_window_title = Some("Owner".into());
    entry.source.source_app = Some("Application".into());
    let before = entry.clone();
    let window = DefaultOnly
        .resolve_ref_focus_window(&entry, Deadline::standard().unwrap())
        .unwrap();
    assert_eq!(window.id, "opaque-window");
    assert_eq!(window.title, "Owner");
    assert_eq!(window.app, "Application");
    assert_eq!(window.pid, entry.process.pid);
    assert_eq!(window.process_instance, entry.process.process_instance);
    assert_eq!(entry, before);
}

#[test]
fn default_ref_focus_window_refuses_missing_window_or_generation() {
    let mut entry = crate::adapter::minimal_ref_entry("menuitem", None);
    let deadline = Deadline::standard().unwrap();
    assert_eq!(
        DefaultOnly
            .resolve_ref_focus_window(&entry, deadline)
            .unwrap_err()
            .code,
        crate::ErrorCode::ActionNotSupported
    );
    entry.source.source_window_id = Some("exact".into());
    entry.process.process_instance = None;
    assert_eq!(
        DefaultOnly
            .resolve_ref_focus_window(&entry, deadline)
            .unwrap_err()
            .code,
        crate::ErrorCode::ActionNotSupported
    );
}
