use super::*;
use crate::cli::Commands;
use crate::cli_args::{
    RefArgs, ScreenshotArgs, SnapshotArgs, WindowScope, snapshot_tree::SnapshotTreeArgs,
};
use agent_desktop_core::{PermissionReport, PermissionScope, PermissionState};

const VALID_REF_ID: &str = "@s8f3k2p9:e1";

/// A command reads a permission report exactly when its scope is not empty.
fn requires_permission_report(cmd: &Commands) -> bool {
    !permission_scope(cmd).is_empty()
}

#[test]
fn permission_report_is_collected_only_for_permission_consumers() {
    let status = Commands::Status;
    let list_displays = Commands::ListDisplays;
    let batch = Commands::Batch(crate::cli_args::batch::BatchArgs {
        commands_json: r#"[{"command":"status","args":{}}]"#.into(),
        from_stdin: false,
        stop_on_error: false,
        timeout_ms: 1,
    });
    let open_system_surface =
        Commands::OpenSystemSurface(crate::cli_args::system::OpenSystemSurfaceArgs {
            surface: crate::cli_args::Surface::ActionCenter,
        });

    assert!(requires_permission_report(&status));
    assert!(requires_permission_report(&batch));
    assert!(requires_permission_report(&open_system_surface));
    assert!(!requires_permission_report(&list_displays));
}

#[test]
fn unknown_permission_does_not_mask_platform_errors() {
    let report = PermissionReport::default();
    let command = Commands::Screenshot(ScreenshotArgs {
        scope: WindowScope {
            app: None,
            window_id: None,
        },
        screen: None,
        output_path: None,
    });

    assert!(preflight(&command, &report).is_ok());
}

#[test]
fn screen_recording_denial_is_preflighted() {
    let report = PermissionReport {
        accessibility: PermissionState::Granted,
        screen_recording: PermissionState::Denied {
            suggestion: "grant screen recording".into(),
        },
        automation: PermissionState::NotRequired,
    };
    let command = Commands::Screenshot(ScreenshotArgs {
        scope: WindowScope {
            app: None,
            window_id: None,
        },
        screen: None,
        output_path: None,
    });

    let err = preflight(&command, &report).expect_err("denied screen capture fails");

    assert_eq!(err.code(), "PERM_DENIED");
}

#[test]
fn accessibility_denial_is_preflighted_for_ax_commands() {
    let report = PermissionReport {
        accessibility: PermissionState::Denied {
            suggestion: "grant accessibility".into(),
        },
        screen_recording: PermissionState::Granted,
        automation: PermissionState::NotRequired,
    };
    let command = Commands::Click(crate::cli_args::RefArgs {
        ref_id: VALID_REF_ID.into(),
        timeout_ms: 5000,
    });

    let err = preflight(&command, &report).expect_err("denied accessibility fails");

    assert_eq!(err.code(), "PERM_DENIED");
    assert_eq!(err.suggestion(), Some("grant accessibility"));
}

#[test]
fn invalid_ref_args_are_rejected_before_permission_preflight() {
    let command = Commands::Click(RefArgs {
        ref_id: "bad-ref".into(),
        timeout_ms: 5000,
    });

    let err = validate_args(&command).expect_err("invalid ref fails first");

    assert_eq!(err.code(), "INVALID_ARGS");
}

#[test]
fn invalid_snapshot_root_is_rejected_before_permission_preflight() {
    let command = Commands::Snapshot(SnapshotArgs {
        scope: WindowScope {
            app: None,
            window_id: None,
        },
        tree: SnapshotTreeArgs {
            max_depth: 10,
            include_bounds: false,
            interactive_only: false,
            compact: false,
            skeleton: false,
        },
        surface: crate::cli_args::Surface::Window,
        root: Some("bad-root".into()),
        timeout_ms: None,
        force_electron_a11y: false,
        since: None,
    });

    let err = validate_args(&command).expect_err("invalid root fails first");

    assert_eq!(err.code(), "INVALID_ARGS");
}

#[test]
fn notification_identity_is_required_before_permission_preflight() {
    let command =
        Commands::NotificationAction(crate::cli_args::notifications::NotificationActionCliArgs {
            index: 1,
            action: "Reply".into(),
            expected_app: None,
            expected_title: None,
        });

    let error = validate_args(&command).unwrap_err();

    assert_eq!(error.code(), "INVALID_ARGS");
}

#[test]
fn dismiss_notification_identity_is_required_before_permission_preflight() {
    for (expected_app, expected_title) in [(None, None), (Some(String::new()), None)] {
        let command = Commands::DismissNotification(
            crate::cli_args::notifications::DismissNotificationCliArgs {
                index: 1,
                app: None,
                expected_app,
                expected_title,
            },
        );

        let error = validate_args(&command).expect_err("identity fails before permission");

        assert_eq!(error.code(), "INVALID_ARGS");
        assert!(error.to_string().contains("--expected-app"));
    }
}

#[test]
fn trace_show_passes_preflight_with_permissions_denied() {
    let report = PermissionReport {
        accessibility: PermissionState::Denied {
            suggestion: "denied".into(),
        },
        screen_recording: PermissionState::Denied {
            suggestion: "denied".into(),
        },
        automation: PermissionState::Denied {
            suggestion: "denied".into(),
        },
    };
    let command = Commands::Trace(crate::cli_args::trace::TraceArgs {
        action: crate::cli_args::trace::TraceAction::Show(crate::cli_args::trace::TraceShowArgs {
            limit: 500,
            event: None,
        }),
    });
    assert!(preflight(&command, &report).is_ok());
}

#[test]
fn a_multi_agent_desktop_action_needs_an_agent_id_on_every_platform() {
    let click = Commands::Click(RefArgs {
        ref_id: VALID_REF_ID.into(),
        timeout_ms: 5000,
    });

    assert!(agent_id_missing(&click, true, None));
    assert!(!agent_id_missing(&click, true, Some("agent-a")));
    assert!(!agent_id_missing(&click, false, None));
    assert!(!agent_id_missing(&Commands::Status, true, None));
}

fn denied_report() -> PermissionReport {
    PermissionReport {
        accessibility: PermissionState::Denied {
            suggestion: "denied".into(),
        },
        screen_recording: PermissionState::Granted,
        automation: PermissionState::NotRequired,
    }
}

fn cli_wait(arguments: &[&str]) -> Commands {
    let mut argv = vec!["wait"];
    argv.extend_from_slice(arguments);
    cli(&argv)
}

fn cli(arguments: &[&str]) -> Commands {
    use clap::Parser;
    let mut argv = vec!["agent-desktop"];
    argv.extend_from_slice(arguments);
    crate::cli::Cli::try_parse_from(argv)
        .expect("command parses")
        .command
        .expect("subcommand is present")
}

fn batch_wait(args: serde_json::Value) -> Commands {
    crate::batch::parse_command(agent_desktop_core::commands::batch::BatchCommand {
        command: "wait".into(),
        session: None,
        args,
    })
    .expect("batch wait parses")
}

#[test]
fn a_duration_wait_needs_no_permission_report_and_no_accessibility() {
    let command = cli_wait(&["50"]);
    assert_eq!(policy_for(&command), PermissionNeed::None);
    assert!(!requires_permission_report(&command));
    assert!(preflight(&command, &denied_report()).is_ok());
}

#[test]
fn every_other_wait_still_needs_accessibility() {
    for arguments in [
        &["--text", "hi"][..],
        &["--window", "Doc"],
        &["--menu"],
        &["--notification"],
        &["--event", "window-opened"],
        &["--element", VALID_REF_ID],
    ] {
        let command = cli_wait(arguments);
        assert_eq!(
            policy_for(&command),
            PermissionNeed::Accessibility,
            "{arguments:?}"
        );
        assert!(requires_permission_report(&command), "{arguments:?}");
    }
}

#[test]
fn batch_wait_policy_matches_the_direct_command() {
    let pairs = [
        (cli_wait(&["50"]), serde_json::json!({ "ms": 50 })),
        (
            cli_wait(&["--text", "hi"]),
            serde_json::json!({ "text": "hi" }),
        ),
        (
            cli_wait(&["50", "--action", "type"]),
            serde_json::json!({ "ms": 50, "action": "type" }),
        ),
    ];
    for (direct, batched) in pairs {
        let batched = batch_wait(batched);
        assert_eq!(policy_for(&direct), policy_for(&batched));
        assert_eq!(
            preflight(&direct, &denied_report()).is_ok(),
            preflight(&batched, &denied_report()).is_ok()
        );
    }
}

#[test]
fn a_mixed_up_wait_is_invalid_args_even_when_permission_is_denied() {
    for arguments in [
        &["50", "--action", "type"][..],
        &["50", "--app", "Finder"],
        &["50", "--timeout", "100"],
        &["--count", "2"],
        &["--surface", "sheet", "--menu"],
    ] {
        let command = cli_wait(arguments);
        let error = validate_args(&command).expect_err("mode is refused before any report");
        assert_eq!(error.code(), "INVALID_ARGS", "{arguments:?}");
        assert_eq!(
            policy_for(&command),
            PermissionNeed::Accessibility,
            "{arguments:?}"
        );
    }
}

#[test]
fn a_mixed_up_wait_is_refused_before_the_permission_report_is_read() {
    let command = cli_wait(&["--count", "2"]);
    let error = admit(&command, |_| panic!("the report must not be read")).unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGS");
}

#[test]
fn a_bad_batch_entry_is_refused_before_the_permission_report_is_read() {
    let command = Commands::Batch(crate::cli_args::batch::BatchArgs {
        commands_json: concat!(
            r#"[{"command":"wait","args":{"ms":50,"app":"X"}},"#,
            r#"{"command":"snapshot","args":{}}]"#
        )
        .into(),
        from_stdin: false,
        stop_on_error: false,
        timeout_ms: 1,
    });

    let error = admit(&command, |_| panic!("the report must not be read")).unwrap_err();

    assert_eq!(error.code(), "INVALID_ARGS");
}

#[test]
fn a_batch_asks_for_a_permission_report_only_when_an_entry_reads_one() {
    let needs = |json: &str| {
        requires_permission_report(&Commands::Batch(crate::cli_args::batch::BatchArgs {
            commands_json: json.into(),
            from_stdin: false,
            stop_on_error: false,
            timeout_ms: 1,
        }))
    };
    let sleeps = r#"[{"command":"wait","args":{"ms":50}},{"command":"wait","args":{"ms":5}}]"#;
    let reads = r#"[{"command":"wait","args":{"ms":50}},{"command":"wait","args":{"text":"hi"}}]"#;
    assert!(!needs(sleeps));
    assert!(needs(reads));
    assert!(needs(r#"[{"command":"status","args":{}}]"#));
    assert!(needs("not json"));
}

#[path = "permission_scope_tests.rs"]
mod permission_scope_tests;
