use agent_desktop_core::ErrorCode;

use super::root_readable;

#[test]
fn a_compositing_screen_is_refused_naming_the_cause_before_any_grab() {
    let error = root_readable(true).expect_err("refused");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert_eq!(
        error.details.as_ref().and_then(|d| d["reason"].as_str()),
        Some("compositing")
    );
    assert!(root_readable(false).is_ok());
}
