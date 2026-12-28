use super::*;
use crate::typing::echo_typing::{TypingEvidence, TypingReport};
use serde_json::json;

fn report(
    evidence: TypingEvidence,
    chunks: usize,
    confirmed_units: usize,
    p50_echo_ms: Option<u64>,
) -> TypingReport {
    TypingReport {
        chunks,
        confirmed_units,
        p50_echo_ms,
        evidence,
    }
}

#[test]
fn confirmed_applies_verified_typing_details() {
    let result = report(TypingEvidence::Confirmed, 2, 40, Some(12))
        .apply(ActionResult::delivered_unverified("type"))
        .expect("confirmed");

    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_verified()
    );
    assert_eq!(result.typing_evidence, Some(EchoStatus::Confirmed));
    assert_eq!(
        result.details.unwrap()["typing"],
        json!({
            "chunks": 2,
            "confirmed_units": 40,
            "echo": "confirmed",
            "p50_echo_ms": 12,
        })
    );
}

#[test]
fn contradicted_stays_unverified_without_an_error() {
    let result = report(TypingEvidence::Contradicted, 1, 0, None)
        .apply(ActionResult::delivered_unverified("type"))
        .expect("contradicted is not an error");

    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(result.typing_evidence, Some(EchoStatus::Contradicted));
    let details = result.details.unwrap();
    assert_eq!(details["typing"]["echo"], "contradicted");
    assert_eq!(details["verification_reason"], "postcondition_mismatch");
}

#[test]
fn unavailable_stays_unverified() {
    let result = report(TypingEvidence::Unavailable, 0, 0, None)
        .apply(ActionResult::delivered_unverified("type"))
        .expect("unavailable keeps today's path");

    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    assert_eq!(result.typing_evidence, Some(EchoStatus::Unavailable));
    assert_eq!(
        result.details.unwrap()["verification_reason"],
        "insufficient_evidence"
    );
}

#[test]
fn dropped_returns_text_dropped_with_units() {
    let error = report(
        TypingEvidence::Dropped {
            requested_units: 10,
        },
        1,
        9,
        None,
    )
    .apply(ActionResult::delivered_unverified("type"))
    .expect_err("dropped");

    assert_eq!(error.code, ErrorCode::TextDropped);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["typing"]["echo"], "dropped");
    assert_eq!(details["confirmed_units"], 9);
    assert_eq!(details["requested_units"], 10);
}

#[test]
fn into_action_result_builds_a_verified_type_result() {
    let result = report(TypingEvidence::Confirmed, 1, 5, Some(1))
        .into_action_result("type")
        .expect("confirmed");

    assert_eq!(result.action, "type");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_verified()
    );
}
