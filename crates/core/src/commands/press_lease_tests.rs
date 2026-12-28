use super::{PressArgs, execute};
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::context::CommandContext;
use crate::{AdapterError, InteractionLeaseScope, ProcessId};
use std::sync::Mutex;

#[derive(Default)]
struct LeaseAdapter {
    scope: Mutex<Option<InteractionLeaseScope>>,
    shares_keyboard: bool,
}

impl ObservationOps for LeaseAdapter {
    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: crate::Deadline,
    ) -> Result<crate::AppInventory, AdapterError> {
        Ok(query.answer(vec![crate::AppInfo {
            aliases: Vec::new(),
            name: "Editor".into(),
            pid: ProcessId::new(42),
            bundle_id: Some("com.example.Editor".into()),
            process_instance: Some("generation-1".into()),
            presentation: None,
        }]))
    }

    fn list_windows(
        &self,
        _filter: &crate::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<crate::WindowInfo>, AdapterError> {
        Ok(vec![crate::WindowInfo {
            id: "w-42".into(),
            title: "Editor".into(),
            app: "Editor".into(),
            pid: ProcessId::new(42),
            process_instance: Some("generation-1".into()),
            bounds: None,
            state: crate::WindowState {
                visible: Some(true),
                ..Default::default()
            },
        }])
    }
}

impl ActionOps for LeaseAdapter {}

impl InputOps for LeaseAdapter {
    fn targeted_press_shares_session_keyboard(&self) -> bool {
        self.shares_keyboard
    }
}

impl SystemOps for LeaseAdapter {
    crate::adapter::guarded_interaction_lease!();
    crate::adapter::exact_window_focus!();

    fn acquire_scoped_interaction_lease(
        &self,
        scope: InteractionLeaseScope,
        deadline: crate::Deadline,
    ) -> Result<crate::InteractionLease, AdapterError> {
        *self.scope.lock().unwrap() = Some(scope);
        crate::InteractionLease::guarded(deadline, ())
    }

    fn press_key_for_app(
        &self,
        _process: crate::ProcessIdentity,
        _combo: &crate::KeyCombo,
        _policy: crate::InteractionPolicy,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::ActionResult, AdapterError> {
        Ok(crate::ActionResult::delivered_unverified("PressKey"))
    }
}

fn scope_of_a_press(adapter: LeaseAdapter, headed: bool) -> InteractionLeaseScope {
    let args = PressArgs {
        combo: "ctrl+tab".into(),
        app: Some("Editor".into()),
        window_id: None,
        force: false,
    };
    execute(
        args,
        &adapter,
        &CommandContext::default().with_headed(headed),
    )
    .unwrap();
    adapter.scope.into_inner().unwrap().unwrap()
}

#[test]
fn a_press_through_the_session_keyboard_takes_the_machine_lease() {
    let adapter = LeaseAdapter {
        shares_keyboard: true,
        ..Default::default()
    };
    assert!(scope_of_a_press(adapter, false).is_global());
}

#[test]
fn a_press_posted_to_its_process_keeps_the_application_lease() {
    assert_eq!(
        scope_of_a_press(LeaseAdapter::default(), false),
        InteractionLeaseScope::app(Some("com.example.Editor"), Some(ProcessId::new(42)))
    );
}

#[test]
fn a_headed_press_takes_the_machine_lease() {
    assert!(scope_of_a_press(LeaseAdapter::default(), true).is_global());
}
