use super::*;
use crate::cli_args::batch::BatchArgs;
use agent_desktop_core::{AdapterError, Deadline, ErrorCode, InteractionLease, PermissionReport};
use serde_json::{Value, json};

const SECRET_TEXT: &str = "batch-stdin-secret";

struct ClipboardAdapter {
    failure: Option<AdapterError>,
}

impl agent_desktop_core::ObservationOps for ClipboardAdapter {}
impl agent_desktop_core::ActionOps for ClipboardAdapter {}

impl agent_desktop_core::InputOps for ClipboardAdapter {
    fn set_clipboard_content(
        &self,
        _content: &agent_desktop_core::ClipboardContent,
        _lease: &InteractionLease,
    ) -> Result<agent_desktop_core::OperationReport, AdapterError> {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        Ok(agent_desktop_core::OperationReport::new(
            agent_desktop_core::ActionResult::delivered_unverified("clipboard-set").with_state(
                agent_desktop_core::ElementState {
                    role: "clipboard".into(),
                    states: Vec::new(),
                    value: Some(SECRET_TEXT.into()),
                    enabled: None,
                    hidden: None,
                    offscreen: None,
                },
            ),
            agent_desktop_core::OperationTarget::Clipboard,
        ))
    }
}

impl agent_desktop_core::SystemOps for ClipboardAdapter {
    fn acquire_interaction_lease(
        &self,
        deadline: Deadline,
    ) -> Result<InteractionLease, AdapterError> {
        InteractionLease::guarded(deadline, ())
    }
}

fn clipboard_batch(from_stdin: bool) -> BatchArgs {
    BatchArgs {
        commands_json: json!([
            {"command": "clipboard-set", "args": {"text": SECRET_TEXT}}
        ])
        .to_string(),
        from_stdin,
        stop_on_error: false,
        timeout_ms: 60_000,
    }
}

fn clipboard_output(from_stdin: bool, failure: Option<AdapterError>) -> Value {
    let output = execute(
        clipboard_batch(from_stdin),
        &ClipboardAdapter { failure },
        &PermissionReport::default(),
        &CommandContext::default().with_headed(true),
    )
    .expect("the entry failure stays a structured batch result");
    output["results"][0].clone()
}

#[test]
fn stdin_batch_drops_written_text_from_a_successful_readback() {
    for from_stdin in [true, false] {
        let entry = clipboard_output(from_stdin, None);
        let post_state = &entry["data"]["post_state"];
        assert_eq!(post_state["role"], "clipboard");
        assert_eq!(
            post_state.get("value").is_some(),
            !from_stdin,
            "a batch that read its JSON from stdin must not repeat the written text: {entry}"
        );
    }
}

#[test]
fn stdin_batch_drops_written_text_from_adapter_error_details() {
    let failure = AdapterError::new(ErrorCode::ActionFailed, "clipboard write failed")
        .with_details(json!({ "kind": "clipboard_write", "value": SECRET_TEXT }));
    for from_stdin in [true, false] {
        let entry = clipboard_output(from_stdin, Some(failure.clone()));
        let details = &entry["error"]["details"];
        assert_eq!(details["kind"], "clipboard_write");
        assert_eq!(
            details.get("value").is_some(),
            !from_stdin,
            "a batch that read its JSON from stdin must not repeat the written text: {entry}"
        );
    }
}
