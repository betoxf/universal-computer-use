use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::system::launch_target_verifier::{IDENTITY_UNREADABLE, TargetVerifier};

const MAX_ERROR_BYTES: usize = 64 * 1024;
const MAX_OUTSTANDING_LAUNCHES: usize = 16;
const TARGET_MISSING: u8 = 6;
const TARGET_GENERATION_CHANGED: u8 = 7;
const TARGET_HAS_NO_BUNDLE: u8 = 8;
const TARGET_BUNDLE_MISMATCH: u8 = 9;
const TARGET_EXECUTABLE_OUTSIDE_BUNDLE: u8 = 10;
const TARGET_IDENTITY_UNREADABLE: u8 = 11;
static OUTSTANDING_LAUNCHES: AtomicUsize = AtomicUsize::new(0);

type LaunchResult = Result<(i32, String), AdapterError>;

struct LaunchCompletion {
    result: Mutex<Option<LaunchResult>>,
    changed: Condvar,
    target: Option<TargetVerifier>,
}

impl LaunchCompletion {
    fn new(target: Option<TargetVerifier>) -> Self {
        Self {
            result: Mutex::new(None),
            changed: Condvar::new(),
            target,
        }
    }

    fn wait(&self, deadline: Deadline) -> LaunchResult {
        let mut result = self.result.lock().map_err(|_| {
            AdapterError::internal("Launch completion lock was poisoned")
                .with_disposition(DeliverySemantics::uncertain())
        })?;
        loop {
            if let Some(completed) = result.take() {
                return completed;
            }
            let remaining = deadline.remaining();
            if remaining.is_zero() {
                return Err(deadline
                    .timeout_error()
                    .with_details(serde_json::json!({
                        "kind": "ns_workspace_launch_completion",
                        "callback_may_arrive_late": true,
                    }))
                    .with_disposition(DeliverySemantics::uncertain()));
            }
            let waited = self.changed.wait_timeout(result, remaining).map_err(|_| {
                AdapterError::internal("Launch completion wait was poisoned")
                    .with_disposition(DeliverySemantics::uncertain())
            })?;
            result = waited.0;
        }
    }

    fn complete(&self, result: LaunchResult) {
        if let Ok(mut slot) = self.result.lock()
            && slot.is_none()
        {
            *slot = Some(result);
            self.changed.notify_all();
        }
    }
}

pub(crate) unsafe fn open_and_wait(request: &[u8], deadline: Deadline) -> LaunchResult {
    if deadline.is_expired() {
        return Err(deadline
            .timeout_error()
            .with_disposition(DeliverySemantics::not_delivered()));
    }
    reserve_launch()?;
    let state = Arc::new(LaunchCompletion::new(TargetVerifier::from_request(request)));
    let context = Arc::into_raw(Arc::clone(&state)) as *mut c_void;
    let accepted = unsafe {
        agent_desktop_open_application(
            request.as_ptr(),
            request.len(),
            context,
            launch_completed,
            release_context,
            verify_target,
        )
    };
    if !accepted {
        return Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            "NSWorkspace could not allocate a launch completion context",
        )
        .with_disposition(DeliverySemantics::not_delivered()));
    }
    state.wait(deadline)
}

unsafe extern "C" fn launch_completed(
    context: *mut c_void,
    result: *const crate::system::launch_callback_result::LaunchCallbackResult,
) {
    let _ = std::panic::catch_unwind(|| unsafe {
        let state = &*(context as *const LaunchCompletion);
        let addressed = state.target.is_some();
        let result = result
            .as_ref()
            .ok_or_else(|| AdapterError::internal("NSWorkspace returned a null launch result"))
            .and_then(|result| validate_result(result, addressed));
        state.complete(result);
    });
}

unsafe extern "C" fn release_context(context: *mut c_void) {
    let _ = std::panic::catch_unwind(|| unsafe {
        drop(Arc::from_raw(context as *const LaunchCompletion));
        release_launch();
    });
}

/// Answers the bridge's pre-dispatch question from the same request the bridge
/// decoded, so the proof and the send can never describe different processes.
/// The context is the completion state, which the bridge releases once, so the
/// proof outlives any callback the bridge can still make.
unsafe extern "C" fn verify_target(
    context: *mut c_void,
    pid: i32,
    bundle_path: *const c_char,
    bundle_id: *const c_char,
) -> u8 {
    let state = unsafe { &*(context as *const LaunchCompletion) };
    match state.target.as_ref() {
        Some(target) => target.check(pid, bundle_path, bundle_id),
        None => IDENTITY_UNREADABLE,
    }
}

/// The bridge refused an addressed launch before dispatch, so nothing was sent
/// to the application and the failure carries no delivery. These kinds arrive
/// with no pid, which is why they are classified before the pid check.
fn target_refusal(error_kind: u8) -> Option<AdapterError> {
    let (reason, message, suggestion) = match error_kind {
        TARGET_MISSING => (
            "instance_not_running",
            "The addressed application instance is no longer running",
            "Run the launch again without attaching so it opens the application.",
        ),
        TARGET_GENERATION_CHANGED => (
            "instance_changed",
            "The addressed application instance changed before the documents were sent",
            "Run the launch again to address the application instance that is running now.",
        ),
        TARGET_HAS_NO_BUNDLE => (
            "no_bundle",
            "The addressed application has no bundle to open documents with",
            "Open the document through the application's own interface instead.",
        ),
        TARGET_BUNDLE_MISMATCH => (
            "bundle_mismatch",
            "The addressed application does not carry the requested bundle identifier",
            "Run the launch again so it selects the application from its bundle identifier.",
        ),
        TARGET_EXECUTABLE_OUTSIDE_BUNDLE => (
            "executable_outside_bundle",
            "The addressed application is not running the bundle the documents would be sent to",
            "Run the launch again without attaching so it opens the application it selects.",
        ),
        TARGET_IDENTITY_UNREADABLE => (
            "identity_unreadable",
            "The addressed application instance could not be proved before the send",
            "Run the launch again without attaching so it opens the application it selects.",
        ),
        _ => return None,
    };
    Some(
        AdapterError::new(ErrorCode::AppUnresponsive, message)
            .with_details(serde_json::json!({
                "kind": "launch_target_refused",
                "reason": reason,
            }))
            .with_suggestion(suggestion),
    )
}

fn validate_result(
    result: &crate::system::launch_callback_result::LaunchCallbackResult,
    addressed: bool,
) -> LaunchResult {
    if let Some(error) = target_refusal(result.error_kind) {
        return Err(callback_error(result, error, addressed));
    }
    if result.pid <= 0 {
        let code = if result.error_kind == 1 {
            ErrorCode::AppNotFound
        } else {
            ErrorCode::ActionFailed
        };
        return Err(callback_error(
            result,
            AdapterError::new(
                code,
                "NSWorkspace failed to launch the requested application",
            )
            .with_platform_detail(error_detail(result.error, result.error_len))
            .with_suggestion(failure_advice(result.delivery_started != 0, addressed)),
            addressed,
        ));
    }
    if result.terminated != 0 {
        return Err(callback_error(
            result,
            AdapterError::new(
                ErrorCode::AppUnresponsive,
                "Launched application terminated before identity verification",
            )
            .with_details(serde_json::json!({ "pid": result.pid, "complete": false })),
            addressed,
        ));
    }
    let identity = crate::system::process::process_identity::ProcessIdentity::capture(result.pid)
        .map_err(|error| callback_error(result, error, addressed))?
        .ok_or_else(|| {
            callback_error(
                result,
                AdapterError::new(
                    ErrorCode::AppUnresponsive,
                    "Launched application exited before identity verification",
                ),
                addressed,
            )
        })?;
    if identity.conflicts_with_launch_time(result.launch_time) {
        return Err(callback_error(
            result,
            AdapterError::new(
                ErrorCode::AppUnresponsive,
                "NSWorkspace and libproc returned different launch identities",
            )
            .with_details(serde_json::json!({
                "pid": result.pid,
                "launch_time": result.launch_time,
                "complete": false,
            })),
            addressed,
        ));
    }
    if unsafe { agent_desktop_running_application_is_live(result.application, result.pid) } == 0 {
        return Err(callback_error(
            result,
            AdapterError::new(
                ErrorCode::AppUnresponsive,
                "Launched application changed after libproc identity verification",
            )
            .with_details(serde_json::json!({ "pid": result.pid, "complete": false })),
            addressed,
        ));
    }
    Ok((result.pid, identity.token()))
}

/// What to tell the caller about a launch that failed. Retrying is worth
/// advising only when nothing was sent; once a dispatch has started the request
/// may already have reached an application, so the caller has to read the
/// running state before deciding, exactly as the `uncertain` disposition says.
fn failure_advice(dispatch_started: bool, addressed: bool) -> &'static str {
    match (dispatch_started, addressed) {
        (false, _) => "Verify the app name or bundle identifier and retry",
        (true, true) => {
            "The forward request may already have reached an application. Inspect running windows before retrying."
        }
        (true, false) => {
            "The launch request may already have been sent to an application. Inspect running windows before retrying."
        }
    }
}

fn callback_error(
    result: &crate::system::launch_callback_result::LaunchCallbackResult,
    error: AdapterError,
    addressed: bool,
) -> AdapterError {
    if result.delivery_started == 0 {
        return error.with_disposition(DeliverySemantics::not_delivered());
    }
    if addressed || result.pid <= 0 {
        return error.with_disposition(DeliverySemantics::uncertain());
    }
    error.with_disposition(DeliverySemantics::delivered_unverified())
}

fn reserve_launch() -> Result<(), AdapterError> {
    OUTSTANDING_LAUNCHES
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            (current < MAX_OUTSTANDING_LAUNCHES).then_some(current + 1)
        })
        .map(|_| ())
        .map_err(|_| {
            AdapterError::new(
                ErrorCode::AppUnresponsive,
                "Too many macOS launch completions are still outstanding",
            )
            .with_details(serde_json::json!({
                "kind": "launch_completion_backpressure",
                "limit": MAX_OUTSTANDING_LAUNCHES,
                "retryable": true,
            }))
            .with_suggestion("Wait for earlier launch requests to settle before trying again")
            .with_disposition(DeliverySemantics::not_delivered())
        })
}

fn release_launch() {
    let _ = OUTSTANDING_LAUNCHES.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
        current.checked_sub(1)
    });
}

fn error_detail(error: *const std::ffi::c_char, error_len: usize) -> String {
    if error.is_null() || error_len == 0 {
        return "No NSWorkspace diagnostic".into();
    }
    let retained = error_len.min(MAX_ERROR_BYTES);
    let bytes = unsafe { std::slice::from_raw_parts(error.cast::<u8>(), retained) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe extern "C" {
    fn agent_desktop_open_application(
        request: *const u8,
        request_len: usize,
        context: *mut c_void,
        completion: unsafe extern "C" fn(
            *mut c_void,
            *const crate::system::launch_callback_result::LaunchCallbackResult,
        ),
        release: unsafe extern "C" fn(*mut c_void),
        verify_target: unsafe extern "C" fn(*mut c_void, i32, *const c_char, *const c_char) -> u8,
    ) -> bool;
    fn agent_desktop_running_application_is_live(application: *mut c_void, expected_pid: i32)
    -> u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_completion_state_remains_safe_after_timeout() {
        let state = LaunchCompletion::new(None);
        let timeout = state.wait(Deadline::after(1).unwrap()).unwrap_err();

        assert_eq!(timeout.code, ErrorCode::Timeout);
        state.complete(Ok((7, "generation".into())));
        assert_eq!(state.wait(Deadline::after(50).unwrap()).unwrap().0, 7);
    }

    #[test]
    fn outstanding_launch_quota_applies_backpressure() {
        let mut reserved = 0;
        while reserve_launch().is_ok() {
            reserved += 1;
        }

        assert!(reserved <= MAX_OUTSTANDING_LAUNCHES);
        let error = reserve_launch().unwrap_err();
        assert_eq!(
            error.details.unwrap()["kind"],
            "launch_completion_backpressure"
        );
        for _ in 0..reserved {
            release_launch();
        }
    }
}

#[cfg(test)]
#[path = "launch_bridge_outcome_tests.rs"]
mod outcome_tests;
