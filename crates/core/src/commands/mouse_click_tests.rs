use super::*;
use crate::AdapterError;
use crate::InteractionPolicy;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use std::sync::Mutex;

struct ModifierCaptureAdapter {
    captured: Mutex<Option<MouseEvent>>,
    presented: Mutex<Vec<crate::CursorOverlayControl>>,
}

impl ModifierCaptureAdapter {
    fn new() -> Self {
        Self {
            captured: Mutex::new(None),
            presented: Mutex::new(Vec::new()),
        }
    }
}

impl ObservationOps for ModifierCaptureAdapter {}
impl ActionOps for ModifierCaptureAdapter {}
impl SystemOps for ModifierCaptureAdapter {
    crate::adapter::guarded_interaction_lease!();

    fn update_cursor_overlay(
        &self,
        control: &crate::CursorOverlayControl,
    ) -> Result<(), AdapterError> {
        self.presented.lock().unwrap().push(control.clone());
        Ok(())
    }
}

impl InputOps for ModifierCaptureAdapter {
    fn mouse_event(
        &self,
        event: MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        *self.captured.lock().unwrap() = Some(event);
        Ok(crate::adapter::test_report())
    }
}

/// F10 regression: `mouse-click` previously hardcoded `modifiers: Vec::new()`
/// in this command, so `--modifiers cmd,shift` was accepted (once parsed)
/// but silently discarded before reaching the adapter. This proves the
/// requested chord survives unchanged into the dispatched `MouseEvent`.
#[test]
fn requested_modifiers_reach_the_dispatched_mouse_event() {
    let adapter = ModifierCaptureAdapter::new();

    execute(
        MouseClickArgs {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Left,
            count: 1,
            modifiers: vec![Modifier::Meta, Modifier::Shift],
            window_id: None,
        },
        &adapter,
        &CommandContext::default().with_headed(true),
    )
    .unwrap();

    let captured = adapter.captured.lock().unwrap();
    let event = captured
        .as_ref()
        .expect("mouse_event must have been called");
    assert_eq!(event.modifiers, vec![Modifier::Meta, Modifier::Shift]);
}

#[test]
fn no_modifiers_requested_dispatches_empty_modifiers() {
    let adapter = ModifierCaptureAdapter::new();

    execute(
        MouseClickArgs {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Left,
            count: 1,
            modifiers: Vec::new(),
            window_id: None,
        },
        &adapter,
        &CommandContext::default().with_headed(true),
    )
    .unwrap();

    let captured = adapter.captured.lock().unwrap();
    assert!(captured.as_ref().unwrap().modifiers.is_empty());
}

#[test]
fn headed_mouse_click_presents_agent_cursor_after_delivery() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let adapter = ModifierCaptureAdapter::new();
    let session = crate::session::start_session(Default::default()).expect("session starts");
    let config = crate::CursorOverlayConfig::enabled(None, 6)
        .expect("valid config")
        .with_multi_agent(true);
    crate::session::set_cursor_overlay(&session.id, config).expect("overlay enabled");
    let context = CommandContext::new(Some(session.id), None, false)
        .expect("context loads")
        .with_headed(true)
        .with_agent_id(Some("agent-a".into()))
        .expect("valid agent id");

    execute(
        MouseClickArgs {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Left,
            count: 1,
            modifiers: Vec::new(),
            window_id: None,
        },
        &adapter,
        &context,
    )
    .expect("mouse click succeeds");

    let presented = adapter.presented.lock().unwrap();
    assert_eq!(presented.len(), 2);
    assert!(presented[0].is_travel());
    let control = &presented[1];
    let instruction = control.instruction().expect("present instruction");
    assert_eq!(instruction.destination(), &Point { x: 10.0, y: 20.0 });
    assert!(instruction.is_click());
    assert_eq!(control.agent_id(), Some("agent-a"));
}

#[test]
fn zero_clicks_fail_before_dispatch() {
    let adapter = ModifierCaptureAdapter::new();

    let err = execute(
        MouseClickArgs {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Left,
            count: 0,
            modifiers: Vec::new(),
            window_id: None,
        },
        &adapter,
        &CommandContext::default().with_headed(true),
    )
    .unwrap_err();

    assert_eq!(err.code(), "INVALID_ARGS");
    assert!(adapter.captured.lock().unwrap().is_none());
}

#[test]
fn excessive_click_count_fails_before_dispatch() {
    let adapter = ModifierCaptureAdapter::new();

    let err = execute(
        MouseClickArgs {
            x: 10.0,
            y: 20.0,
            button: MouseButton::Left,
            count: crate::MAX_MOUSE_CLICK_COUNT + 1,
            modifiers: Vec::new(),
            window_id: None,
        },
        &adapter,
        &CommandContext::default().with_headed(true),
    )
    .unwrap_err();

    assert_eq!(err.code(), "INVALID_ARGS");
    assert!(adapter.captured.lock().unwrap().is_none());
}

struct WindowClickAdapter {
    window_calls: Mutex<Vec<(String, MouseEvent, InteractionPolicy)>>,
    pointer_calls: Mutex<u32>,
}

impl ObservationOps for WindowClickAdapter {}
impl ActionOps for WindowClickAdapter {}
impl SystemOps for WindowClickAdapter {
    crate::adapter::guarded_interaction_lease!();
}

impl InputOps for WindowClickAdapter {
    fn mouse_event(
        &self,
        _event: MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        *self.pointer_calls.lock().unwrap() += 1;
        Ok(crate::adapter::test_report())
    }

    fn mouse_click_for_window(
        &self,
        window_id: &str,
        event: MouseEvent,
        policy: InteractionPolicy,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        self.window_calls
            .lock()
            .unwrap()
            .push((window_id.to_string(), event, policy));
        Ok(crate::adapter::test_report())
    }
}

fn window_adapter() -> WindowClickAdapter {
    WindowClickAdapter {
        window_calls: Mutex::new(Vec::new()),
        pointer_calls: Mutex::new(0),
    }
}

fn window_args(x: f64, y: f64, count: u32) -> MouseClickArgs {
    MouseClickArgs {
        x,
        y,
        button: MouseButton::Right,
        count,
        modifiers: vec![Modifier::Shift],
        window_id: Some("w-7".into()),
    }
}

#[test]
fn window_click_needs_no_headed_policy_and_never_uses_the_pointer() {
    let adapter = window_adapter();

    let response = execute(
        window_args(12.5, 30.0, 2),
        &adapter,
        &CommandContext::default(),
    )
    .unwrap();

    assert_eq!(*adapter.pointer_calls.lock().unwrap(), 0);
    let calls = adapter.window_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let (window_id, event, _) = &calls[0];
    assert_eq!(window_id, "w-7");
    assert_eq!(event.point, Point { x: 12.5, y: 30.0 });
    assert!(matches!(event.button, MouseButton::Right));
    assert_eq!(event.modifiers, vec![Modifier::Shift]);
    assert!(matches!(event.kind, MouseEventKind::Click { count: 2 }));
    assert_eq!(response["window_id"], "w-7");
}

#[test]
fn window_click_forwards_the_context_interaction_policy() {
    let adapter = window_adapter();

    for context in [
        CommandContext::default(),
        CommandContext::default().with_headed(true),
    ] {
        execute(window_args(5.0, 5.0, 1), &adapter, &context).unwrap();
    }

    let calls = adapter.window_calls.lock().unwrap();
    let policies = calls
        .iter()
        .map(|(_, _, policy)| *policy)
        .collect::<Vec<_>>();
    assert_eq!(
        policies,
        vec![InteractionPolicy::headless(), InteractionPolicy::headed()]
    );
}

#[test]
fn window_click_refuses_bad_points_and_counts_before_dispatch() {
    let adapter = window_adapter();
    let cases = [
        window_args(f64::NAN, 5.0, 1),
        window_args(f64::INFINITY, 5.0, 1),
        window_args(5.0, 5.0, 0),
        window_args(5.0, 5.0, crate::MAX_MOUSE_CLICK_COUNT + 1),
    ];

    for args in cases {
        let err = execute(args, &adapter, &CommandContext::default()).unwrap_err();
        assert_eq!(err.code(), "INVALID_ARGS");
    }

    assert!(adapter.window_calls.lock().unwrap().is_empty());
}

#[test]
fn window_click_on_an_adapter_without_support_is_not_supported() {
    let adapter = ModifierCaptureAdapter::new();

    let err = execute(
        window_args(5.0, 5.0, 1),
        &adapter,
        &CommandContext::default(),
    )
    .unwrap_err();

    assert_eq!(err.code(), "PLATFORM_NOT_SUPPORTED");
    assert!(adapter.captured.lock().unwrap().is_none());
}

#[test]
fn absolute_click_without_headed_policy_is_still_refused() {
    let adapter = window_adapter();
    let mut args = window_args(5.0, 5.0, 1);
    args.window_id = None;

    assert!(execute(args, &adapter, &CommandContext::default()).is_err());
    assert_eq!(*adapter.pointer_calls.lock().unwrap(), 0);
    assert!(adapter.window_calls.lock().unwrap().is_empty());
}

#[path = "mouse_click_cursor_tests.rs"]
mod cursor;

#[path = "mouse_click_window_tests.rs"]
mod window;
