//! What the AppKit bridge reports about an addressed launch: a refusal before
//! anything was sent carries no delivery, a failure after it carries the
//! uncertainty of a possible misdelivery and never tells the caller to retry,
//! and the real bridge refuses a target it cannot resolve before it ever proves
//! an instance.

use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};

use agent_desktop_core::{AppError, ErrorPayload, RetryDisposition};

use super::*;
use crate::system::launch_callback_result::LaunchCallbackResult;

const PRE_DISPATCH_REFUSALS: [(u8, &str); 6] = [
    (TARGET_MISSING, "instance_not_running"),
    (TARGET_GENERATION_CHANGED, "instance_changed"),
    (TARGET_HAS_NO_BUNDLE, "no_bundle"),
    (TARGET_BUNDLE_MISMATCH, "bundle_mismatch"),
    (
        TARGET_EXECUTABLE_OUTSIDE_BUNDLE,
        "executable_outside_bundle",
    ),
    (TARGET_IDENTITY_UNREADABLE, "identity_unreadable"),
];

fn callback(pid: i32, delivery_started: u8, error_kind: u8) -> LaunchCallbackResult {
    LaunchCallbackResult {
        application: std::ptr::null_mut(),
        pid,
        launch_time: 0.0,
        terminated: u8::from(pid == 0),
        delivery_started,
        error_kind,
        error: std::ptr::null(),
        error_len: 0,
    }
}

#[test]
fn every_pre_dispatch_refusal_is_named_and_never_delivered() {
    for (kind, reason) in PRE_DISPATCH_REFUSALS {
        let error =
            validate_result(&callback(0, 0, kind), true).expect_err("a refused target is an error");

        assert_eq!(error.code, ErrorCode::AppUnresponsive, "kind {kind}");
        assert_eq!(
            error.disposition,
            DeliverySemantics::not_delivered(),
            "kind {kind} must carry no delivery even on an addressed launch"
        );
        let details = error.details.expect("the refusal is named");
        assert_eq!(details["kind"], "launch_target_refused");
        assert_eq!(details["reason"], reason);
    }
    for kind in 0..=5_u8 {
        assert!(
            target_refusal(kind).is_none(),
            "kind {kind} is not a target refusal"
        );
    }
}

#[test]
fn a_failure_after_dispatch_is_uncertain_and_never_advises_a_retry() {
    let delivered = callback(42, 1, 0);
    let failure = || AdapterError::internal("the identity read disagreed after dispatch");

    assert_eq!(
        callback_error(&delivered, failure(), true).disposition,
        DeliverySemantics::uncertain()
    );
    assert_eq!(
        callback_error(&delivered, failure(), false).disposition,
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        callback_error(&callback(0, 0, TARGET_MISSING), failure(), true).disposition,
        DeliverySemantics::not_delivered()
    );

    let unsent = ErrorPayload::from_app_error(&AppError::Adapter(
        validate_result(&callback(0, 0, 1), true).expect_err("no bundle was resolved"),
    ));
    let sent = ErrorPayload::from_app_error(&AppError::Adapter(
        validate_result(&callback(0, 1, 4), true).expect_err("Launch Services failed"),
    ));

    assert_eq!(unsent.disposition.retry(), RetryDisposition::Safe);
    assert!(
        unsent
            .suggestion
            .is_some_and(|advice| advice.contains("and retry")),
        "a refusal before dispatch may still tell the caller to retry"
    );
    assert_eq!(sent.disposition.retry(), RetryDisposition::Unsafe);
    assert!(sent.recovery.is_none());
    let advice = sent.suggestion.expect("the failure says what to do");
    assert!(advice.contains("Inspect running windows"), "{advice}");
    assert!(!advice.contains("and retry"), "{advice}");
}

#[derive(Clone, Default)]
struct Captured {
    pid: i32,
    error_kind: u8,
    delivery_started: u8,
    messages: usize,
}

type Shared = Arc<Mutex<Captured>>;

unsafe extern "C" fn capture(context: *mut c_void, result: *const LaunchCallbackResult) {
    let state = unsafe { &*(context as *const Mutex<Captured>) };
    let Ok(mut slot) = state.lock() else {
        return;
    };
    slot.messages += 1;
    let Some(result) = (unsafe { result.as_ref() }) else {
        return;
    };
    slot.pid = result.pid;
    slot.error_kind = result.error_kind;
    slot.delivery_started = result.delivery_started;
}

unsafe extern "C" fn release_owned(context: *mut c_void) {
    drop(unsafe { Arc::from_raw(context as *const Mutex<Captured>) });
}

unsafe extern "C" fn refuse_target(
    _context: *mut c_void,
    _pid: i32,
    _bundle_path: *const c_char,
    _bundle_id: *const c_char,
) -> u8 {
    crate::system::launch_target_verifier::IDENTITY_UNREADABLE
}

fn refusal_of(target: serde_json::Value) -> (bool, Captured) {
    crate::system::cocoa_runtime::ensure_cocoa_multithreaded()
        .expect("the launch bridge needs a multithreaded AppKit runtime");
    let request = serde_json::to_vec(&serde_json::json!({
        "identifier": "com.example.addressed",
        "arguments": [],
        "documents": ["/tmp/fixture-document"],
        "environment": {},
        "target": target,
    }))
    .expect("the addressed request encodes");
    let state: Shared = Arc::new(Mutex::new(Captured::default()));
    let context = Arc::into_raw(Arc::clone(&state)) as *mut c_void;
    let accepted = unsafe {
        agent_desktop_open_application(
            request.as_ptr(),
            request.len(),
            context,
            capture,
            release_owned,
            refuse_target,
        )
    };
    let captured = state
        .lock()
        .expect("the test state is not poisoned")
        .clone();
    (accepted, captured)
}

#[test]
fn the_bridge_refuses_before_it_can_resolve_or_prove_an_instance() {
    let (accepted, missing) = refusal_of(serde_json::json!({
        "pid": 999_999_999,
        "instance": "macos-proc-v1:1700000000:250000",
        "expected_bundle_id": "com.example.addressed",
    }));
    let (_, malformed) = refusal_of(serde_json::json!({ "pid": "not-a-number" }));

    assert!(accepted, "the bridge accepted the request");
    assert_eq!(missing.messages, 1, "the bridge answers exactly once");
    assert_eq!(missing.pid, 0, "no application was resolved");
    assert_eq!(
        missing.error_kind, TARGET_MISSING,
        "an instance that is not running is refused before the proof is asked for"
    );
    assert_eq!(missing.delivery_started, 0, "nothing was sent");
    assert_eq!(
        malformed.error_kind, 2,
        "an invalid target field is refused"
    );
    assert_eq!(malformed.delivery_started, 0);
}
