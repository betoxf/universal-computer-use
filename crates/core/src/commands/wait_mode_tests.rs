use super::*;
use crate::commands::wait::{WaitModeArgs, WaitPredicateArgs};

fn args(mode: WaitModeArgs) -> WaitArgs {
    WaitArgs {
        mode,
        predicate: WaitPredicateArgs {
            predicate: None,
            value: None,
            action: None,
            count: None,
        },
        timeout_ms: 1_000,
        app: None,
    }
}

fn mode() -> WaitModeArgs {
    WaitModeArgs {
        ms: None,
        element: None,
        window: None,
        text: None,
        surface: None,
        event: None,
        window_id: None,
    }
}

#[test]
fn from_args_threads_window_title_into_event_mode() {
    let parsed = WaitMode::from_args(args(WaitModeArgs {
        event: Some("window-opened".into()),
        window: Some("Untitled".into()),
        ..mode()
    }))
    .unwrap();
    match parsed {
        WaitMode::Event {
            event,
            window_title,
            ..
        } => {
            assert_eq!(event, "window-opened");
            assert_eq!(window_title.as_deref(), Some("Untitled"));
        }
        _ => panic!("expected WaitMode::Event, got a different mode"),
    }
}

#[test]
fn from_args_maps_surface_variants_to_menu_open_state() {
    let open = WaitMode::from_args(args(WaitModeArgs {
        surface: Some(SurfaceWait::Menu),
        ..mode()
    }))
    .unwrap();
    assert!(matches!(open, WaitMode::Menu { open: true, .. }));

    let closed = WaitMode::from_args(args(WaitModeArgs {
        surface: Some(SurfaceWait::MenuClosed),
        ..mode()
    }))
    .unwrap();
    assert!(matches!(closed, WaitMode::Menu { open: false, .. }));
}

#[test]
fn from_args_threads_text_filter_into_notification_mode() {
    let parsed = WaitMode::from_args(args(WaitModeArgs {
        surface: Some(SurfaceWait::Notification),
        text: Some("done".into()),
        ..mode()
    }))
    .unwrap();
    match parsed {
        WaitMode::Notification { text, .. } => assert_eq!(text.as_deref(), Some("done")),
        _ => panic!("expected WaitMode::Notification, got a different mode"),
    }
}

#[test]
fn app_event_rejects_window_filter_immediately() {
    let result = args(WaitModeArgs {
        event: Some("app-launched".into()),
        window_id: Some("w-1".into()),
        ..mode()
    })
    .validate_mode();

    assert_eq!(result.unwrap_err().code(), "INVALID_ARGS");
}

#[test]
fn surface_event_requires_app_scope() {
    let result = args(WaitModeArgs {
        event: Some("surface-appeared".into()),
        ..mode()
    })
    .validate_mode();

    assert_eq!(result.unwrap_err().code(), "INVALID_ARGS");
}

#[test]
fn surface_event_accepts_app_scope() {
    let mut request = args(WaitModeArgs {
        event: Some("surface-dismissed".into()),
        ..mode()
    });
    request.app = Some("TextEdit".into());

    assert!(request.validate_mode().is_ok());
}

#[test]
fn mode_lists_in_errors_name_every_mode_flag() {
    let missing = WaitMode::from_args(args(mode())).err().expect("no mode");
    let ambiguous = WaitMode::from_args(args(WaitModeArgs {
        text: Some("a".into()),
        window: Some("b".into()),
        ..mode()
    }))
    .err()
    .expect("two modes");
    let text = format!(
        "{missing:?} {ambiguous:?} {}",
        missing.suggestion().unwrap_or_default()
    );
    for flag in ["--surface", "--menu-closed"] {
        assert!(text.contains(flag), "{flag} missing from {text}");
    }
}
