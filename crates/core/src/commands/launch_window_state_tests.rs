use std::sync::Mutex;

use super::*;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::{
    FrontView, FrontWindow, InteractionLease, InteractionPolicy, ProcessId, WindowInfo, WindowState,
};

struct Desk {
    now: Mutex<FrontView>,
    reads_fail: bool,
}

fn view(id: &str, windows: &[&str]) -> FrontView {
    let window = FrontWindow {
        id: id.into(),
        pid: if id == "launched" { 9 } else { 1 },
    };
    FrontView {
        focused: Some(window.clone()),
        top: Some(window),
        windows: windows.iter().map(|id| (*id).into()).collect(),
        ..Default::default()
    }
}

fn launched_window(is_focused: bool) -> WindowInfo {
    WindowInfo {
        id: "launched".into(),
        title: "Fixture".into(),
        app: "Fixture".into(),
        pid: ProcessId::new(9),
        process_instance: None,
        bounds: None,
        state: WindowState {
            is_focused,
            ..WindowState::default()
        },
    }
}

impl ObservationOps for Desk {
    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: crate::Deadline,
    ) -> Result<crate::AppInventory, AdapterError> {
        Ok(query.answer(Vec::new()))
    }

    fn list_windows(
        &self,
        _filter: &crate::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        if self.reads_fail {
            return Err(AdapterError::not_supported("list_windows"));
        }
        let focused = self
            .now
            .lock()
            .unwrap()
            .focused
            .as_ref()
            .map(|window| window.id == "launched")
            .unwrap_or(false);
        Ok(vec![launched_window(focused)])
    }
}
impl ActionOps for Desk {}
impl InputOps for Desk {}

impl SystemOps for Desk {
    crate::adapter::guarded_interaction_lease!();

    fn launch_app(
        &self,
        _id: &str,
        _options: &LaunchOptions,
        _lease: InteractionLease,
    ) -> Result<crate::system::launch_result::LaunchResult, AdapterError> {
        *self.now.lock().unwrap() = view("launched", &["user", "launched"]);
        std::thread::sleep(Duration::from_millis(80));
        Ok(crate::system::launch_result::LaunchResult {
            app: "Fixture".into(),
            pid: ProcessId::new(9),
            process_instance: Some("9:1".into()),
            window: Some(launched_window(true)),
            guidance: crate::LaunchGuidance::default(),
            disposition: crate::DeliverySemantics::delivered_verified(),
        })
    }

    fn front_process(&self, pid: u32) -> Option<crate::FrontProcess> {
        (pid == 9).then(|| crate::FrontProcess {
            image: "Fixture".into(),
            started_ms: u64::MAX / 2,
        })
    }

    fn read_front(&self, _deadline: crate::Deadline) -> Result<FrontView, AdapterError> {
        Ok(self.now.lock().unwrap().clone())
    }

    fn give_back(
        &self,
        window: &FrontWindow,
        _lease: &InteractionLease,
    ) -> Result<(), AdapterError> {
        *self.now.lock().unwrap() = view(&window.id, &["user", "launched"]);
        Ok(())
    }
}

fn run(reads_fail: bool) -> Value {
    let desk = Desk {
        now: Mutex::new(view("user", &["user"])),
        reads_fail,
    };
    execute(
        LaunchArgs {
            app: "Fixture".into(),
            options: LaunchOptions::default(),
        },
        &desk,
        InteractionPolicy::headless(),
    )
    .unwrap()
}

#[test]
fn a_window_whose_focus_was_given_back_reports_it_unfocused() {
    let value = run(false);
    assert_eq!(value["focus_returned"], true);
    assert_eq!(value["window"]["is_focused"], false);
}

#[test]
fn a_window_whose_state_cannot_be_read_again_never_reports_a_stale_focus() {
    let value = run(true);
    assert_eq!(value["focus_returned"], true);
    assert_eq!(value["window"]["is_focused"], false);
}
