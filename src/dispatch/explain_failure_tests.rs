use super::dispatch;
use crate::cli::Cli;
use agent_desktop_core::{
    ActionOps, AdapterError, AppError, Deadline, DeliverySemantics, ErrorCode, InputOps,
    InteractionLease, ObservationOps, OperationReport, PermissionReport, PlatformAdapter,
    SystemOps, WindowFilter, WindowInfo, context::CommandContext,
};
use clap::Parser;

struct SessionAwareAdapter {
    explains: bool,
}

impl ObservationOps for SessionAwareAdapter {
    fn explain_failure(&self, error: AdapterError) -> AdapterError {
        if self.explains {
            return AdapterError::new(ErrorCode::ActionFailed, "The screen is locked")
                .with_details(serde_json::json!({"kind": "screen_locked"}))
                .with_platform_detail(error.message);
        }
        error
    }

    fn list_windows(
        &self,
        _filter: &WindowFilter,
        _deadline: Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            "CoreGraphics returned no active displays",
        ))
    }
}

impl ActionOps for SessionAwareAdapter {}

impl InputOps for SessionAwareAdapter {}

impl SystemOps for SessionAwareAdapter {}

fn failed_list_windows(adapter: &SessionAwareAdapter) -> AdapterError {
    let command = Cli::try_parse_from(["agent-desktop", "list-windows"])
        .expect("command parses")
        .command
        .expect("subcommand is present");
    match dispatch(
        command,
        adapter,
        &PermissionReport::default(),
        &CommandContext::default(),
    ) {
        Err(AppError::Adapter(error)) => error,
        other => panic!("expected an adapter error, got {other:?}"),
    }
}

#[test]
fn a_failed_command_passes_through_the_platform_explanation_once_at_dispatch() {
    let error = failed_list_windows(&SessionAwareAdapter { explains: true });

    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.details.unwrap()["kind"], "screen_locked");
    assert_eq!(
        error.platform_detail.as_deref(),
        Some("CoreGraphics returned no active displays")
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_platform_with_nothing_to_explain_keeps_the_original_failure() {
    let error = failed_list_windows(&SessionAwareAdapter { explains: false });

    assert_eq!(error.code, ErrorCode::AppUnresponsive);
}

fn locked_session_rewrite(error: AdapterError) -> AdapterError {
    if error.code != ErrorCode::AppUnresponsive {
        return error;
    }
    let next_step = if error.disposition == DeliverySemantics::not_delivered() {
        "Then run the command again."
    } else {
        "Then read the current state with a fresh snapshot before deciding whether to repeat the command."
    };
    AdapterError::new(ErrorCode::ActionFailed, "The screen is locked")
        .with_details(serde_json::json!({ "kind": "screen_locked" }))
        .with_platform_detail(error.message)
        .with_disposition(error.disposition)
        .with_suggestion(format!(
            "Unlock the Mac; agent-desktop cannot unlock it. {next_step}"
        ))
}

struct LockedSessionAdapter;

impl ObservationOps for LockedSessionAdapter {
    fn explain_failure(&self, error: AdapterError) -> AdapterError {
        locked_session_rewrite(error)
    }

    fn list_windows(
        &self,
        _filter: &WindowFilter,
        _deadline: Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            "CoreGraphics returned no active displays",
        ))
    }
}

impl ActionOps for LockedSessionAdapter {}

impl InputOps for LockedSessionAdapter {
    fn clear_clipboard(&self, _lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            "the clipboard write did not run",
        ))
    }
}

impl SystemOps for LockedSessionAdapter {
    fn acquire_interaction_lease(
        &self,
        deadline: Deadline,
    ) -> Result<InteractionLease, AdapterError> {
        InteractionLease::guarded(deadline, ())
    }
}

fn headed_failure(adapter: &dyn PlatformAdapter, arguments: &[&str]) -> AdapterError {
    let mut argv = vec!["agent-desktop"];
    argv.extend_from_slice(arguments);
    let command = Cli::try_parse_from(argv)
        .expect("command parses")
        .command
        .expect("subcommand is present");
    match dispatch(
        command,
        adapter,
        &PermissionReport::default(),
        &CommandContext::default().with_headed(true),
    ) {
        Err(AppError::Adapter(error)) => error,
        other => panic!("expected an adapter error, got {other:?}"),
    }
}

#[test]
fn a_locked_session_settles_delivery_before_choosing_its_retry_advice() {
    let read_only = headed_failure(&LockedSessionAdapter, &["list-windows"]);
    assert_eq!(read_only.disposition, DeliverySemantics::not_delivered());
    assert!(
        read_only
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .contains("run the command again")
    );

    let mutating = headed_failure(&LockedSessionAdapter, &["clipboard-clear"]);
    assert_eq!(mutating.disposition, DeliverySemantics::unknown());
    let suggestion = mutating.suggestion.as_deref().unwrap_or_default();
    assert!(suggestion.contains("fresh snapshot"));
    assert!(!suggestion.contains("run the command again"));
}
