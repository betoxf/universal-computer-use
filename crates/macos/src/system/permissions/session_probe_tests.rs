use super::*;

const FLAGS: [Option<bool>; 3] = [None, Some(false), Some(true)];

#[test]
fn every_flag_combination_classifies_with_the_lock_taking_precedence() {
    for console in FLAGS {
        for locked in FLAGS {
            let state = classify(console, locked);
            let expected = if locked == Some(true) {
                SessionAvailability::ScreenLocked
            } else if console == Some(false) {
                SessionAvailability::NoConsoleSession
            } else {
                SessionAvailability::Unlocked
            };
            assert_eq!(state, expected, "console {console:?} locked {locked:?}");
        }
    }
}

#[test]
fn a_session_error_is_never_an_unresponsive_app_and_is_never_delivered() {
    for state in [
        SessionAvailability::ScreenLocked,
        SessionAvailability::NoConsoleSession,
    ] {
        let error = unavailable_error(state);
        assert_ne!(error.code, ErrorCode::AppUnresponsive);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert_eq!(error.details.unwrap()["kind"], state.as_str());
        assert!(error.suggestion.is_some());
    }
}

fn display_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "CoreGraphics returned no active displays",
    )
    .with_suggestion("Retry after WindowServer finishes updating the display inventory")
}

fn inaccessible_window() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        "not exposed through accessibility",
    )
    .with_details(serde_json::json!({"kind": "window_without_accessibility_element"}))
}

#[test]
fn a_locked_session_replaces_every_failure_it_explains_and_keeps_the_original_as_detail() {
    for state in [
        SessionAvailability::ScreenLocked,
        SessionAvailability::NoConsoleSession,
    ] {
        for error in [display_error(), inaccessible_window()] {
            let message = error.message.clone();
            let explained = explain(error, || state);
            assert_ne!(explained.code, ErrorCode::AppUnresponsive);
            assert_eq!(explained.details.unwrap()["kind"], state.as_str());
            assert!(explained.platform_detail.unwrap().contains(&message));
        }
    }
}

#[test]
fn a_rewritten_session_error_keeps_the_delivery_evidence_of_the_operation() {
    let dispositions = [
        DeliverySemantics::not_delivered(),
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
        DeliverySemantics::delivered_verified(),
        DeliverySemantics::unknown(),
    ];
    for state in [
        SessionAvailability::ScreenLocked,
        SessionAvailability::NoConsoleSession,
    ] {
        for disposition in dispositions {
            let explained = explain(display_error().with_disposition(disposition), || state);
            assert_eq!(explained.details.unwrap()["kind"], state.as_str());
            assert_eq!(
                explained.disposition, disposition,
                "console {state:?} disposition {disposition:?}"
            );
        }
    }
}

#[test]
fn only_a_never_sent_session_error_tells_the_caller_to_run_the_command_again() {
    for state in [
        SessionAvailability::ScreenLocked,
        SessionAvailability::NoConsoleSession,
    ] {
        let sent_nothing = explain(
            display_error().with_disposition(DeliverySemantics::not_delivered()),
            || state,
        );
        assert!(
            sent_nothing
                .suggestion
                .unwrap()
                .contains("run the command again"),
            "console {state:?}"
        );
        for disposition in [
            DeliverySemantics::uncertain(),
            DeliverySemantics::delivered_unverified(),
            DeliverySemantics::delivered_verified(),
            DeliverySemantics::unknown(),
        ] {
            let suggestion = explain(display_error().with_disposition(disposition), || state)
                .suggestion
                .unwrap();
            assert!(
                !suggestion.contains("run the command again"),
                "console {state:?} disposition {disposition:?}"
            );
            assert!(
                suggestion.contains("fresh snapshot"),
                "console {state:?} disposition {disposition:?}"
            );
        }
    }
}

#[test]
fn an_unlocked_session_leaves_every_error_untouched() {
    for error in [display_error(), inaccessible_window()] {
        let before = (error.code.clone(), error.message.clone());
        let explained = explain(error, || SessionAvailability::Unlocked);
        assert_eq!((explained.code, explained.message), before);
    }
}

#[test]
fn an_error_a_lock_does_not_explain_never_reads_the_session() {
    for error in [
        AdapterError::new(ErrorCode::InvalidArgs, "bad"),
        AdapterError::new(ErrorCode::ElementNotFound, "gone"),
        AdapterError::timeout("slow"),
        AdapterError::new(ErrorCode::ActionNotSupported, "unsupported"),
    ] {
        let explained = explain(error, || panic!("session must not be read"));
        assert_ne!(
            explained.details.as_ref().map(|d| d["kind"].clone()),
            Some("screen_locked".into())
        );
    }
}
