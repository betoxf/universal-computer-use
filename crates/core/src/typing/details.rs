//! `details.typing`, the `TEXT_DROPPED` error, and applying a typing report.

use serde::Serialize;

use super::echo_typing::{TypingEvidence, TypingReport};
use crate::{ActionResult, AdapterError, DeliverySemantics, ErrorCode};

/// How an echo-typed run ended, as `details.typing.echo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EchoStatus {
    Confirmed,
    Contradicted,
    Dropped,
    Unavailable,
}

/// The echo-typing report carried under `details.typing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypingDetails {
    pub chunks: usize,
    pub confirmed_units: usize,
    pub echo: EchoStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p50_echo_ms: Option<u64>,
}

impl TypingDetails {
    pub fn from_report(report: &TypingReport) -> Self {
        Self {
            chunks: report.chunks,
            confirmed_units: report.confirmed_units,
            echo: status(&report.evidence),
            p50_echo_ms: report.p50_echo_ms,
        }
    }
}

impl TypingReport {
    /// Applies this report to the platform's action result. A confirmed run
    /// becomes verified, a contradiction or an unreadable field stays
    /// unverified, and a drop is the `TEXT_DROPPED` error.
    pub fn apply(self, mut result: ActionResult) -> Result<ActionResult, AdapterError> {
        let typing = TypingDetails::from_report(&self);
        if let TypingEvidence::Dropped { requested_units } = self.evidence {
            return Err(text_dropped_error(
                &typing,
                self.confirmed_units,
                requested_units,
            ));
        }
        let echo = typing.echo;
        result = match echo {
            EchoStatus::Confirmed => result.with_verified_delivery(),
            EchoStatus::Contradicted | EchoStatus::Unavailable => result.with_unverified_delivery(),
            EchoStatus::Dropped => result,
        };
        result.typing_evidence = Some(echo);
        result = result.with_details(serde_json::json!({
            "typing": typing,
            "verification_scope": if echo == EchoStatus::Confirmed {
                "element_value"
            } else {
                "unavailable"
            },
            "application_commit": "not_verified",
        }));
        if echo == EchoStatus::Contradicted {
            result = result.with_details(serde_json::json!({
                "verification_reason": "postcondition_mismatch",
            }));
        } else if echo == EchoStatus::Unavailable {
            result = result.with_details(serde_json::json!({
                "verification_reason": "insufficient_evidence",
            }));
        }
        Ok(result)
    }

    /// The same application on a fresh action result.
    pub fn into_action_result(self, action: &str) -> Result<ActionResult, AdapterError> {
        self.apply(ActionResult::delivered_unverified(action))
    }
}

fn status(evidence: &TypingEvidence) -> EchoStatus {
    match evidence {
        TypingEvidence::Confirmed => EchoStatus::Confirmed,
        TypingEvidence::Contradicted => EchoStatus::Contradicted,
        TypingEvidence::Dropped { .. } => EchoStatus::Dropped,
        TypingEvidence::Unavailable => EchoStatus::Unavailable,
    }
}

fn text_dropped_error(
    typing: &TypingDetails,
    confirmed_units: usize,
    requested_units: usize,
) -> AdapterError {
    AdapterError::new(
        ErrorCode::TextDropped,
        format!(
            "Typing stopped after {confirmed_units} of {requested_units} UTF-16 code units were confirmed"
        ),
    )
    .with_suggestion(
        "Read the field and retype only the missing text; this command will not retype it.",
    )
    .with_details(serde_json::json!({
        "typing": typing,
        "confirmed_units": confirmed_units,
        "requested_units": requested_units,
    }))
    .with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;
