use agent_desktop_core::{
    Deadline, ErrorCode, InteractionLease, InteractionPolicy, SnapshotSurface,
};

use crate::system::SharedBus;
use crate::system::shell::kinds::advertised;

#[test]
fn a_present_shell_advertises_only_the_containers_it_can_locate() {
    assert_eq!(
        advertised(&super::super::detect::Fact::Present),
        [SnapshotSurface::SystemTray, SnapshotSurface::ActionCenter]
    );
}

#[test]
fn an_absent_or_unreadable_tree_advertises_nothing() {
    for tree in [
        super::super::detect::Fact::Absent("x".to_owned()),
        super::super::detect::Fact::Unreadable("y".to_owned()),
    ] {
        assert!(advertised(&tree).is_empty());
    }
}

#[test]
fn taskbar_open_is_refused_before_any_bus_access() {
    let deadline = Deadline::after(1_000).expect("valid deadline");
    let lease = InteractionLease::guarded(deadline, ()).expect("valid lease");
    let error = crate::system::shell::open_surface(
        &SharedBus::default(),
        SnapshotSurface::Taskbar,
        InteractionPolicy::headless(),
        &lease,
    )
    .expect_err("the shell does not present a taskbar");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    assert!(error.message.contains("no stock shell shows a dock"));
}

#[test]
fn an_opened_shell_surface_names_the_shell_process_and_no_window_id() {
    let window = agent_desktop_core::WindowInfo {
        id: "w-1.4-org-a11y-atspi-accessible-42".to_owned(),
        title: "Message list".to_owned(),
        app: "shell".to_owned(),
        pid: agent_desktop_core::ProcessId::new(7),
        process_instance: Some("boot:7".to_owned()),
        bounds: None,
        state: agent_desktop_core::WindowState::default(),
    };
    let presented = crate::system::shell::presented_by_shell(window);
    assert!(presented.is_process_owner());
    assert_eq!(presented.pid.get(), 7);
    assert_eq!(presented.app, "shell");
}

#[test]
fn status_names_why_shell_surfaces_are_not_offered() {
    use super::super::detect::Fact;
    use crate::system::shell::support_of;
    assert_eq!(support_of(&Fact::Present)["state"], "offered");
    let absent = support_of(&Fact::Absent("no owner".to_owned()));
    assert_eq!(
        (absent["state"].as_str(), absent["detail"].as_str()),
        (Some("absent"), Some("no owner"))
    );
    let unread = support_of(&Fact::Unreadable("timed out".to_owned()));
    assert_eq!(
        (unread["state"].as_str(), unread["detail"].as_str()),
        (Some("unreadable"), Some("timed out"))
    );
}
