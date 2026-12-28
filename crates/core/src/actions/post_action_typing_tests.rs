use crate::actions::TypingMode;
use crate::typing::{EchoStatus, TypingEvidence, TypingReport};
use crate::{
    Action, ActionOps, ActionRequest, ActionResult, AdapterError, Deadline, DeliverySemantics,
    ErrorCode, InputOps, InteractionLease, LiveElement, NativeHandle, ObservationOps, SystemOps,
    execute_verified_action,
};
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Adapter {
    before: LiveElement,
    after: LiveElement,
    execution: Result<ActionResult, AdapterError>,
    calls: AtomicUsize,
    mode: Mutex<Option<TypingMode>>,
}

impl ObservationOps for Adapter {
    fn get_live_element(
        &self,
        _handle: &NativeHandle,
        _deadline: Deadline,
    ) -> Result<LiveElement, AdapterError> {
        if self.calls.load(Ordering::SeqCst) == 0 {
            Ok(self.before.clone())
        } else {
            Ok(self.after.clone())
        }
    }

    fn get_text_selection(
        &self,
        _handle: &NativeHandle,
        _deadline: Deadline,
    ) -> Result<Option<std::ops::Range<usize>>, AdapterError> {
        Ok(None)
    }
}

impl ActionOps for Adapter {
    fn execute_action(
        &self,
        _handle: &NativeHandle,
        request: ActionRequest,
        _lease: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.mode.lock().unwrap() = Some(request.typing_mode);
        self.execution.clone()
    }
}

impl InputOps for Adapter {}
impl SystemOps for Adapter {}

fn element(value: Option<&str>) -> LiveElement {
    LiveElement {
        identity: crate::adapter::live_identity("field"),
        state: crate::ElementState {
            role: "textfield".into(),
            states: Vec::new(),
            value: value.map(str::to_string),
            enabled: Some(true),
            hidden: Some(false),
            offscreen: Some(false),
        },
        states_complete: true,
        bounds: None,
        available_actions: Vec::new(),
    }
}

fn executed(evidence: EchoStatus) -> ActionResult {
    let mut result = ActionResult::delivered_unverified("type");
    result.typing_evidence = Some(evidence);
    result.with_details(json!({ "typing": { "echo": echo_token(evidence) } }))
}

fn echo_token(evidence: EchoStatus) -> &'static str {
    match evidence {
        EchoStatus::Confirmed => "confirmed",
        EchoStatus::Contradicted => "contradicted",
        EchoStatus::Dropped => "dropped",
        EchoStatus::Unavailable => "unavailable",
    }
}

fn run(
    mode: TypingMode,
    after: &str,
    execution: Result<ActionResult, AdapterError>,
) -> (Result<ActionResult, AdapterError>, Adapter) {
    let adapter = Adapter {
        before: element(Some("")),
        after: element(Some(after)),
        execution,
        calls: AtomicUsize::new(0),
        mode: Mutex::new(None),
    };
    let lease = InteractionLease::guarded(Deadline::after(1_000).unwrap(), ()).unwrap();
    let request = ActionRequest::headless(Action::TypeText("hello".into())).with_typing_mode(mode);
    let result = execute_verified_action(&adapter, &NativeHandle::null(), request, &lease);
    (result, adapter)
}

#[test]
fn confirmed_skips_the_poll_and_stays_verified() {
    let (result, adapter) = run(
        TypingMode::EchoPaced,
        "hello",
        Ok(executed(EchoStatus::Confirmed)),
    );

    let result = result.expect("confirmed");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_verified()
    );
    assert_eq!(result.details.unwrap()["typing"]["echo"], "confirmed");
    assert_eq!(adapter.calls.load(Ordering::SeqCst), 1);
    assert_eq!(*adapter.mode.lock().unwrap(), Some(TypingMode::EchoPaced));
}

#[test]
fn confirmed_downgrades_when_fresh_post_state_contradicts_typed_text() {
    let (result, _adapter) = run(
        TypingMode::EchoPaced,
        "WRONG",
        Ok(executed(EchoStatus::Confirmed)),
    );

    let result = result.expect("downgraded to unverified");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        result.details.unwrap()["verification_reason"],
        "postcondition_mismatch"
    );
}

#[test]
fn contradicted_stays_unverified_without_action_failed() {
    let (result, _adapter) = run(
        TypingMode::EchoPaced,
        "HELLO",
        Ok(executed(EchoStatus::Contradicted)),
    );

    let result = result.expect("contradicted is not an error");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    let details = result.details.unwrap();
    assert_eq!(details["typing"]["echo"], "contradicted");
    assert_eq!(details["verification_reason"], "postcondition_mismatch");
}

#[test]
fn unavailable_never_upgrades_to_verified() {
    let (result, _adapter) = run(
        TypingMode::EchoPaced,
        "hello",
        Ok(executed(EchoStatus::Unavailable)),
    );

    let result = result.expect("unavailable keeps today's path");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        result.details.unwrap()["verification_reason"],
        "insufficient_evidence"
    );
}

#[test]
fn dropped_propagates_with_its_details() {
    let execution = TypingReport {
        chunks: 1,
        confirmed_units: 9,
        p50_echo_ms: None,
        evidence: TypingEvidence::Dropped {
            requested_units: 10,
        },
    }
    .into_action_result("type");

    let (result, _adapter) = run(TypingMode::EchoPaced, "abcdefghi", execution);

    let error = result.expect_err("dropped");
    assert_eq!(error.code, ErrorCode::TextDropped);
    let details = error.details.expect("details");
    assert_eq!(details["confirmed_units"], 9);
    assert_eq!(details["requested_units"], 10);
}

#[test]
fn fixed_interval_units_keep_legacy_behavior_and_typing() {
    let (result, adapter) = run(
        TypingMode::FixedIntervalUnit,
        "hello",
        Ok(ActionResult::delivered_unverified("type")),
    );

    let result = result.expect("legacy path");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_verified()
    );
    assert!(result.typing_evidence.is_none());
    assert!(
        result
            .details
            .as_ref()
            .is_none_or(|details| details.get("typing").is_none())
    );
    assert_eq!(
        *adapter.mode.lock().unwrap(),
        Some(TypingMode::FixedIntervalUnit)
    );
}
