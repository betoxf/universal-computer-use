use super::*;
use crate::AdapterError;
use crate::ErrorPayload;
use crate::MouseEvent;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use std::sync::Mutex;

const HOLDS: [MouseHold; 2] = [MouseHold::Down, MouseHold::Up];

struct ModifierCaptureAdapter {
    captured: Mutex<Option<MouseEvent>>,
}

impl ModifierCaptureAdapter {
    fn new() -> Self {
        Self {
            captured: Mutex::new(None),
        }
    }
}

impl ObservationOps for ModifierCaptureAdapter {}
impl ActionOps for ModifierCaptureAdapter {}
impl SystemOps for ModifierCaptureAdapter {}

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

fn args(modifiers: Vec<Modifier>) -> MouseHoldArgs {
    MouseHoldArgs {
        x: 10.0,
        y: 20.0,
        button: MouseButton::Left,
        modifiers,
    }
}

fn message(error: AppError) -> serde_json::Value {
    serde_json::to_value(ErrorPayload::from_app_error(&error)).unwrap()["message"].clone()
}

#[test]
fn requested_modifiers_do_not_bypass_stateless_rejection() {
    for hold in HOLDS {
        let adapter = ModifierCaptureAdapter::new();

        let err = execute(
            args(vec![Modifier::Ctrl, Modifier::Alt, Modifier::Shift]),
            hold,
            &adapter,
            &CommandContext::default().with_headed(true),
        )
        .unwrap_err();

        assert_eq!(err.code(), "ACTION_NOT_SUPPORTED");
        assert!(adapter.captured.lock().unwrap().is_none());
    }
}

#[test]
fn no_modifiers_still_requires_a_daemon_owned_transaction() {
    for hold in HOLDS {
        let adapter = ModifierCaptureAdapter::new();

        let err = execute(
            args(Vec::new()),
            hold,
            &adapter,
            &CommandContext::default().with_headed(true),
        )
        .unwrap_err();

        assert_eq!(err.code(), "ACTION_NOT_SUPPORTED");
        assert!(adapter.captured.lock().unwrap().is_none());
    }
}

#[test]
fn headless_refusal_does_not_send_the_agent_to_headed_mode() {
    for hold in HOLDS {
        let adapter = ModifierCaptureAdapter::new();

        let err =
            execute(args(Vec::new()), hold, &adapter, &CommandContext::default()).unwrap_err();

        assert_eq!(err.code(), "ACTION_NOT_SUPPORTED");
        assert!(!err.suggestion().unwrap_or_default().contains("--headed"));
    }
}

#[test]
fn each_half_of_the_hold_names_its_own_command() {
    let errors: Vec<_> = HOLDS
        .into_iter()
        .map(|hold| {
            message(
                execute(
                    args(Vec::new()),
                    hold,
                    &ModifierCaptureAdapter::new(),
                    &CommandContext::default(),
                )
                .unwrap_err(),
            )
        })
        .collect();

    assert_eq!(errors[0], "mouse-down is unavailable in stateless mode");
    assert_eq!(errors[1], "mouse-up is unavailable in stateless mode");
}
