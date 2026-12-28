use super::ActionRequest;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::{Action, InteractionLeaseScope, ProcessId};

struct Desktop {
    guards_front: bool,
}

impl ObservationOps for Desktop {}
impl ActionOps for Desktop {}
impl SystemOps for Desktop {}

impl InputOps for Desktop {
    fn guards_front(&self) -> bool {
        self.guards_front
    }
}

const PID: ProcessId = ProcessId::new(42);

fn scope(request: ActionRequest, guards_front: bool) -> InteractionLeaseScope {
    request.lease_scope(&Desktop { guards_front }, PID)
}

#[test]
fn a_headless_action_takes_its_applications_lease() {
    let own = InteractionLeaseScope::app(None, Some(PID));
    assert_eq!(scope(ActionRequest::headless(Action::Click), false), own);
    assert_eq!(scope(ActionRequest::headless(Action::Clear), true), own);
}

#[test]
fn an_action_the_front_guard_watches_takes_the_machine_lease() {
    for action in [Action::Click, Action::RightClick, Action::Toggle] {
        assert!(scope(ActionRequest::headless(action), true).is_global());
    }
}

#[test]
fn real_input_takes_the_machine_lease() {
    assert!(scope(ActionRequest::headed(Action::Clear), false).is_global());
}
