use super::super::{MouseClickArgs, execute};
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::{
    AdapterError, CommandContext, FrontView, FrontWindow, InteractionPolicy, Modifier, MouseButton,
    MouseEvent, WindowFilter, WindowInfo,
};
use std::sync::Mutex;
use std::time::Duration;

/// The window a click targets, open before the click and owned by another
/// process than the user's front window.
const TARGET_WINDOW: &str = "w-7";
const TARGET_PID: u32 = 7;

struct WindowClickAdapter {
    front: Mutex<FrontView>,
    takes_front: bool,
    click_delay: Duration,
    lists_target: bool,
    clicks: Mutex<u32>,
    given_back: Mutex<Vec<String>>,
}

fn front_of(id: &str, pid: u32) -> FrontView {
    let window = FrontWindow { id: id.into(), pid };
    FrontView {
        focused: Some(window.clone()),
        top: Some(window),
        windows: vec!["user".into(), TARGET_WINDOW.into()],
        ..Default::default()
    }
}

impl WindowClickAdapter {
    fn new(takes_front: bool, click_delay: Duration) -> Self {
        Self {
            front: Mutex::new(front_of("user", 1)),
            takes_front,
            click_delay,
            lists_target: true,
            clicks: Mutex::new(0),
            given_back: Mutex::new(Vec::new()),
        }
    }

    fn without_target() -> Self {
        Self {
            lists_target: false,
            ..Self::new(false, Duration::ZERO)
        }
    }
}

fn args() -> MouseClickArgs {
    MouseClickArgs {
        x: 12.5,
        y: 30.0,
        button: MouseButton::Left,
        count: 1,
        modifiers: vec![Modifier::Shift],
        window_id: Some(TARGET_WINDOW.into()),
    }
}

impl ObservationOps for WindowClickAdapter {
    fn list_windows(
        &self,
        _filter: &WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        if !self.lists_target {
            return Ok(Vec::new());
        }
        Ok(vec![WindowInfo {
            id: TARGET_WINDOW.into(),
            title: "target".into(),
            app: "fixture".into(),
            pid: TARGET_PID.into(),
            process_instance: Some("instance".into()),
            bounds: None,
            state: Default::default(),
        }])
    }
}

impl ActionOps for WindowClickAdapter {}

impl SystemOps for WindowClickAdapter {
    crate::adapter::guarded_interaction_lease!();

    fn read_front(&self, _deadline: crate::Deadline) -> Result<FrontView, AdapterError> {
        Ok(self.front.lock().unwrap().clone())
    }

    fn give_back(
        &self,
        window: &FrontWindow,
        _lease: &crate::InteractionLease,
    ) -> Result<(), AdapterError> {
        *self.front.lock().unwrap() = front_of("user", 1);
        self.given_back.lock().unwrap().push(window.id.clone());
        Ok(())
    }
}

impl InputOps for WindowClickAdapter {
    fn mouse_click_for_window(
        &self,
        _window_id: &str,
        _event: MouseEvent,
        _policy: InteractionPolicy,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        *self.clicks.lock().unwrap() += 1;
        if self.takes_front {
            *self.front.lock().unwrap() = front_of(TARGET_WINDOW, TARGET_PID);
        }
        std::thread::sleep(self.click_delay);
        Ok(crate::adapter::test_report())
    }
}

#[test]
fn a_slow_window_click_on_a_window_that_already_existed_gives_the_front_back() {
    let adapter = WindowClickAdapter::new(true, Duration::from_millis(300));

    let response =
        execute(args(), &adapter, &CommandContext::default()).expect("window click succeeds");

    assert_eq!(*adapter.clicks.lock().unwrap(), 1);
    assert_eq!(adapter.given_back.lock().unwrap().as_slice(), ["user"]);
    assert_eq!(
        response["details"]["focus_returned"],
        serde_json::json!(true)
    );
}

#[test]
fn a_window_click_that_names_no_live_window_is_refused_before_dispatch() {
    let adapter = WindowClickAdapter::without_target();

    let error = execute(args(), &adapter, &CommandContext::default()).expect_err("no such window");

    assert_eq!(error.code(), "WINDOW_NOT_FOUND");
    assert_eq!(*adapter.clicks.lock().unwrap(), 0);
    assert!(adapter.given_back.lock().unwrap().is_empty());
}
