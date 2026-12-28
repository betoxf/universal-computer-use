use super::*;

#[test]
fn current_process_token_roundtrips_and_matches() {
    let pid = i32::try_from(std::process::id()).expect("test pid fits macOS pid_t");
    let token = token_for_pid(pid).unwrap().expect("current process token");

    assert!(matches_instance(pid, &token).unwrap());
}

#[test]
fn malformed_token_is_not_treated_as_a_process_match() {
    let pid = i32::try_from(std::process::id()).expect("test pid fits macOS pid_t");
    let error = matches_instance(pid, "broken").expect_err("malformed token must fail closed");

    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

#[test]
fn core_pid_conversion_is_checked_at_the_macos_boundary() {
    let max_pid_t = ProcessId::new(u32::try_from(i32::MAX).unwrap());
    assert_eq!(to_pid_t(max_pid_t).unwrap(), i32::MAX);

    let overflow = to_pid_t(ProcessId::new(u32::MAX)).unwrap_err();
    assert_eq!(overflow.code, ErrorCode::InvalidArgs);

    let invalid_native = from_pid_t(-1).unwrap_err();
    assert_eq!(invalid_native.code, ErrorCode::AppUnresponsive);
}

#[test]
fn missing_process_has_no_identity() {
    assert!(ProcessIdentity::capture(999_999).unwrap().is_none());
}

#[test]
fn launch_time_match_rejects_a_reused_pid_generation() {
    let identity = ProcessIdentity {
        pid: 42,
        start_seconds: 1_700_000_000,
        start_microseconds: 250_000,
    };

    assert!(identity.matches_launch_time(1_700_000_000.25));
    assert!(!identity.matches_launch_time(1_700_000_006.0));
    assert!(!identity.matches_launch_time(0.0));
    assert!(identity.conflicts_with_launch_time(1_700_000_006.0));
    assert!(!identity.conflicts_with_launch_time(1_700_000_000.25));
    assert!(!identity.conflicts_with_launch_time(0.0));
    assert!(!identity.conflicts_with_launch_time(f64::NAN));
}

#[test]
fn instance_launch_time_match_reuses_the_process_token_contract() {
    let identity = ProcessIdentity {
        pid: 42,
        start_seconds: 1_700_000_000,
        start_microseconds: 250_000,
    };
    let token = identity.token();

    assert!(instance_matches_launch_time(42, &token, 1_700_000_000.25).unwrap());
    assert!(!instance_matches_launch_time(42, &token, 1_700_000_006.0).unwrap());
}

#[test]
fn libproc_permission_error_is_structured_for_owner_diagnostics() {
    let error =
        classify_missing_or_inaccessible(418, std::io::Error::from_raw_os_error(libc::EPERM))
            .unwrap_err();

    assert_eq!(error.code, ErrorCode::PermDenied);
    let details = error.details.unwrap();
    assert_eq!(details["kind"], "process_identity_permission");
    assert_eq!(details["source"], "libproc");
    assert_eq!(details["pid"], 418);
    assert_eq!(details["retryable"], false);
}

#[test]
fn denied_owner_error_is_a_structured_permission_denial() {
    let error = denied_owner_error(418);
    assert_eq!(error.code, ErrorCode::PermDenied);
    assert!(is_permission_denial(&error));
    assert_eq!(error.details.unwrap()["pid"], 418);
}

#[test]
fn live_classification_owns_self_and_finds_gone_pids() {
    let own = i32::try_from(std::process::id()).unwrap();
    assert!(matches!(classify_owner(own), Ok(PidOwnership::Owned(_))));
    assert_eq!(classify_owner(999_999).unwrap(), PidOwnership::Gone);
}
