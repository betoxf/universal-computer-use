use agent_desktop_core::{
    Action, ActionOps, ActionRequest, Deadline, ErrorCode, InteractionLease, NativeHandle,
    ObservationOps, Point,
};

use super::*;
use crate::adapter::LinuxAdapter;

fn tray() -> NativeHandle {
    NativeHandle::new(TrayTarget {
        owner: ":1.5".to_owned(),
        object_path: "/StatusNotifierItem".to_owned(),
        menu_path: None,
        entry_id: None,
        label_path: Vec::new(),
    })
}

fn element() -> NativeHandle {
    NativeHandle::new(AtspiElement::new(":1.1", "/node", 1))
}

#[test]
fn a_tray_handle_is_classified_as_a_tray_target_by_both_constructors() {
    let handle = tray();
    assert!(matches!(Target::of(&handle), Target::Tray(_)));
    assert!(matches!(Target::classified(&handle), Target::Tray(_)));
}

#[test]
fn an_element_of_no_shell_is_classified_as_an_element() {
    let handle = element();
    assert!(matches!(Target::of(&handle), Target::Element(_)));
    assert!(matches!(Target::classified(&handle), Target::Element(_)));
}

#[test]
fn a_tray_handle_never_takes_the_element_path_in_any_routed_method() {
    let adapter = LinuxAdapter::new();
    let handle = tray();
    let deadline = Deadline::after(1_000).expect("a deadline");
    let lease = InteractionLease::guarded(deadline, ()).expect("a lease");
    let refused = [
        adapter
            .execute_action(&handle, ActionRequest::headed(Action::Click), &lease)
            .err(),
        adapter
            .hit_test(&handle, Point { x: 1.0, y: 1.0 }, deadline)
            .err(),
        adapter.get_live_state(&handle, deadline).err(),
        adapter.get_element_bounds(&handle, deadline).err(),
    ];
    for error in refused {
        let error = error.expect("no session bus in a unit test");
        assert_ne!(error.code, ErrorCode::InvalidArgs, "{error:?}");
    }
}
