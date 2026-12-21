use super::*;
use crate::AdapterError;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use std::sync::Mutex;

#[derive(Default)]
struct BackgroundAdapter {
    clicked: Mutex<Option<(i32, Option<String>, MouseEvent)>>,
}

impl ActionOps for BackgroundAdapter {}
impl SystemOps for BackgroundAdapter {
    crate::adapter::guarded_interaction_lease!();
}

impl ObservationOps for BackgroundAdapter {
    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: crate::Deadline,
    ) -> Result<crate::AppInventory, AdapterError> {
        Ok(query.answer(vec![crate::AppInfo {
            name: "Calculator".into(),
            pid: crate::ProcessId::new(7),
            bundle_id: None,
            process_instance: Some("calculator-instance".into()),
            presentation: None,
            aliases: Vec::new(),
        }]))
    }
}

impl InputOps for BackgroundAdapter {
    fn background_click(
        &self,
        pid: i32,
        window_id: Option<&str>,
        event: MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        *self.clicked.lock().unwrap() = Some((pid, window_id.map(str::to_owned), event));
        Ok(crate::adapter::test_report())
    }
}

fn click(app: &str, window_id: Option<&str>, count: u32) -> MouseClickAppArgs {
    MouseClickAppArgs {
        app: app.into(),
        window_id: window_id.map(str::to_owned),
        point: Point { x: 10.0, y: 20.0 },
        button: MouseButton::Right,
        count,
        modifiers: vec![Modifier::Shift],
    }
}

#[test]
fn the_click_goes_to_the_named_app_as_it_was_asked_for() {
    let adapter = BackgroundAdapter::default();

    let response = execute(click("Calculator", None, 2), &adapter).expect("the click succeeds");

    let clicked = adapter.clicked.lock().unwrap();
    let (pid, window_id, event) = clicked.as_ref().expect("the adapter got the click");
    assert_eq!((*pid, window_id.as_deref()), (7, None));
    assert_eq!((event.point.x, event.point.y), (10.0, 20.0));
    assert!(matches!(event.kind, MouseEventKind::Click { count: 2 }));
    assert!(matches!(event.button, MouseButton::Right));
    assert_eq!(event.modifiers, vec![Modifier::Shift]);
    assert_eq!(response["app"], "Calculator");
    assert!(response.get("window_id").is_none());
}

#[test]
fn the_click_names_the_window_it_is_for() {
    let adapter = BackgroundAdapter::default();

    let response =
        execute(click("Calculator", Some("w-42"), 1), &adapter).expect("the click succeeds");

    let clicked = adapter.clicked.lock().unwrap();
    assert_eq!(clicked.as_ref().unwrap().1.as_deref(), Some("w-42"));
    assert_eq!(response["window_id"], "w-42");
}

#[test]
fn an_unknown_app_or_a_bad_count_sends_nothing() {
    let adapter = BackgroundAdapter::default();

    let unknown = execute(click("Notes", None, 1), &adapter).expect_err("no such app runs");
    assert_eq!(unknown.code(), "APP_NOT_FOUND");
    let zero = execute(click("Calculator", None, 0), &adapter).expect_err("zero clicks");
    assert_eq!(zero.code(), "INVALID_ARGS");
    assert!(adapter.clicked.lock().unwrap().is_none());
}
