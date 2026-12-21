use super::*;
use crate::tree::test_support::helpers::x11_client;

fn client(id: u32, pid: u32, hidden: bool) -> X11Client {
    X11Client {
        pid: Some(pid),
        hidden,
        ..x11_client(id)
    }
}

#[test]
fn the_top_window_is_the_last_visible_client_of_the_stacking_order() {
    let clients = [
        client(1, 10, false),
        client(2, 20, false),
        client(3, 30, true),
    ];
    let view = view_of(Some(1), &clients, &[1, 2, 3]);
    assert_eq!(view.focused.unwrap().id, "1");
    assert_eq!(view.top.unwrap().id, "2");
    assert_eq!(view.windows, ["1", "2", "3"]);
}

#[test]
fn a_new_window_of_an_unknown_process_is_listed_and_can_be_the_active_one() {
    let clients = [client(1, 10, false), client(9, 99, false)];
    let view = view_of(Some(9), &clients, &[1, 9]);
    assert_eq!(view.focused.unwrap().pid, 99);
    assert!(view.windows.contains(&"9".to_owned()));
}

#[test]
fn an_unreadable_stacking_order_leaves_the_top_window_unknown() {
    let view = view_of(Some(1), &[client(1, 10, false)], &[]);
    assert!(view.top.is_none());
    assert!(view.focused.is_some());
}

#[test]
fn a_window_id_that_is_not_an_x11_window_is_refused() {
    let window = FrontWindow {
        id: "w-1".into(),
        pid: 1,
    };
    assert!(client_of(&window).is_err());
}

#[test]
fn an_active_window_that_is_no_client_is_a_readable_front_with_no_focused_window() {
    let view = view_of(Some(77), &[client(1, 10, false)], &[1]);
    assert!(view.focused.is_none());
    assert_eq!(view.top.unwrap().id, "1");
}

#[test]
fn no_active_window_is_a_readable_front_with_no_focused_window() {
    let view = view_of(None, &[], &[]);
    assert!(view.focused.is_none() && view.top.is_none() && view.windows.is_empty());
}

fn x11_caps() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::X11Native(":0".to_owned()), None)
}

#[test]
fn a_stale_active_window_reads_as_a_front_with_no_focused_window() {
    let read = X11Read::Ready(ClientList {
        active: Some(77),
        clients: vec![client(1, 10, false)],
    });
    let view = front_from_read(read, &x11_caps(), || vec![1]).unwrap();
    assert!(view.focused.is_none());
    assert_eq!(view.top.unwrap().id, "1");
}

#[test]
fn a_display_that_does_not_answer_is_an_unreadable_front() {
    let error = front_from_read(X11Read::Unavailable, &x11_caps(), Vec::new).unwrap_err();
    assert_eq!(error.code, agent_desktop_core::ErrorCode::AppUnresponsive);
}
