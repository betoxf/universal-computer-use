use std::sync::atomic::{AtomicUsize, Ordering};

use agent_desktop_core::{
    ActionOps, CommandContext, InputOps, InteractionLease, ObservationOps, OperationReport,
    OperationTarget, PermissionReport, SystemOps,
    session::{ArtifactsMode, SessionTraceMode, StartSessionOptions},
};

use super::*;

struct EndingManifestAdapter {
    session: String,
    clears: AtomicUsize,
}

impl ObservationOps for EndingManifestAdapter {}
impl ActionOps for EndingManifestAdapter {}

impl InputOps for EndingManifestAdapter {
    fn clear_clipboard(&self, _lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        self.clears.fetch_add(1, Ordering::SeqCst);
        end_manifest(&self.session);
        Ok(OperationReport::delivered_unverified(
            "test",
            OperationTarget::Clipboard,
        ))
    }
}

impl SystemOps for EndingManifestAdapter {
    fn acquire_interaction_lease(
        &self,
        deadline: Deadline,
    ) -> Result<InteractionLease, AdapterError> {
        InteractionLease::guarded(deadline, ())
    }
}

/// Ends the session the way `session end` in another process does: the ended
/// timestamp reaches the manifest while the batch sits between entries.
fn end_manifest(session: &str) {
    let mut manifest = agent_desktop_core::session::read_manifest(session)
        .expect("the session manifest reads")
        .expect("the session is started");
    manifest.ended_at = Some(manifest.created_at);
    agent_desktop_core::session::write_manifest(&manifest).expect("the ended manifest is written");
}

fn started_session() -> agent_desktop_core::session::SessionManifest {
    agent_desktop_core::session::start_session(StartSessionOptions {
        trace: SessionTraceMode::Off,
        artifacts: ArtifactsMode::Events,
        name: None,
    })
    .expect("the session starts")
}

fn batch(commands: Value) -> BatchArgs {
    BatchArgs {
        commands_json: commands.to_string(),
        from_stdin: false,
        stop_on_error: false,
        timeout_ms: 60_000,
    }
}

#[test]
fn a_session_entry_that_ends_the_batch_session_refuses_later_entries() {
    let _home = crate::dispatch::test_support::HomeGuard::new();
    let session = started_session();
    let context = CommandContext::new(Some(session.id.clone()), None, false)
        .expect("a session context")
        .with_headed(true);
    let output = execute(
        batch(json!([
            {"command": "session", "args": {"action": "end", "id": session.id.clone()}},
            {"command": "version", "args": {}}
        ])),
        &crate::test_noop_ops::NoopAdapter,
        &PermissionReport::default(),
        &context,
    )
    .expect("the batch runs");

    assert_eq!(output["results"][0]["ok"], true);
    assert_eq!(output["results"][1]["execution"], "not_started");
    assert_eq!(output["results"][1]["not_started_reason"], "session_ended");
    assert_eq!(output["results"][1]["error"]["code"], "INVALID_ARGS");
    assert_eq!(
        output["results"][1]["error"]["details"]["kind"],
        "batch_session_ended"
    );
}

#[test]
fn an_external_session_end_between_entries_refuses_the_next_entry() {
    let _home = crate::dispatch::test_support::HomeGuard::new();
    let session = started_session();
    let adapter = EndingManifestAdapter {
        session: session.id.clone(),
        clears: AtomicUsize::new(0),
    };
    let context = CommandContext::new(Some(session.id.clone()), None, false)
        .expect("a session context")
        .with_headed(true);
    let output = execute(
        batch(json!([
            {"command": "clipboard-clear", "args": {}},
            {"command": "version", "args": {}}
        ])),
        &adapter,
        &PermissionReport::default(),
        &context,
    )
    .expect("the batch runs");

    assert_eq!(adapter.clears.load(Ordering::SeqCst), 1);
    assert_eq!(output["results"][0]["execution"], "completed");
    assert_eq!(output["results"][1]["execution"], "not_started");
    assert_eq!(output["results"][1]["not_started_reason"], "session_ended");
    assert_eq!(output["results"][1]["error"]["code"], "INVALID_ARGS");
    assert_eq!(
        output["results"][1]["error"]["details"]["kind"],
        "batch_session_ended"
    );
    assert_eq!(
        output["results"][1]["error"]["disposition"]["delivery"],
        "not_delivered"
    );
    assert_eq!(output["completed_entries"], 1);
    assert_eq!(output["not_started_entries"], 1);
}
