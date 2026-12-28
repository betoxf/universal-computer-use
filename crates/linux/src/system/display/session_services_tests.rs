use std::cell::Cell;
use std::os::unix::net::UnixListener;

use super::*;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::test_support::scratch_dir::ScratchDir;
use crate::system::test_support::wayland_wire::first_round;

#[test]
fn an_unread_fact_is_asked_again_and_a_later_present_is_kept() {
    let memo = ServiceMemo::new();
    let asked = Cell::new(0);
    let unread = memo.read_of(&Service::ALL, &|_| {
        asked.set(asked.get() + 1);
        ServiceFact::Unread
    });
    assert_eq!(unread, Facts::UNREAD);
    let settled = memo.read_of(&Service::ALL, &|service| match service {
        Service::RemoteDesktop => ServiceFact::Present,
        _ => ServiceFact::Unread,
    });
    assert_eq!(settled.remote_desktop, ServiceFact::Present);
    let again = Cell::new(Vec::new());
    let kept = memo.read_of(&Service::ALL, &|service| {
        let mut asked_for = again.take();
        asked_for.push(service);
        again.set(asked_for);
        ServiceFact::Absent
    });
    assert_eq!(kept.remote_desktop, ServiceFact::Present);
    assert_eq!(kept.portal_screenshot, ServiceFact::Absent);
    assert!(!again.take().contains(&Service::RemoteDesktop));
    assert_eq!(asked.get(), Service::ALL.len() as u32);
}

#[test]
fn an_absent_service_is_asked_again_so_a_later_start_is_seen() {
    let memo = ServiceMemo::new();
    let first = memo.read_of(&Service::ALL, &|_| ServiceFact::Absent);
    assert_eq!(first, Facts::filled(ServiceFact::Absent));
    let later = memo.read_of(&Service::ALL, &|_| ServiceFact::Present);
    assert_eq!(later, Facts::filled(ServiceFact::Present));
    let kept = memo.read_of(&Service::ALL, &|_| ServiceFact::Absent);
    assert_eq!(
        kept,
        Facts {
            portal_grant: ServiceFact::Absent,
            ..Facts::filled(ServiceFact::Present)
        }
    );
}

fn tool_dir(_name: &str, tools: &[&str]) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-tools").into_path();
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for tool in tools {
        let file = dir.join(tool);
        std::fs::write(&file, "#!/bin/sh\n").expect("write tool");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    dir
}

#[test]
fn the_clipboard_tools_are_present_only_when_both_resolve_on_the_path() {
    let both = tool_dir("both", &["wl-copy", "wl-paste"]);
    let one = tool_dir("one", &["wl-copy"]);
    assert_eq!(tools_fact(Some(both.as_os_str())), ServiceFact::Present);
    assert_eq!(tools_fact(Some(one.as_os_str())), ServiceFact::Absent);
    assert_eq!(tools_fact(None), ServiceFact::Absent);
    std::fs::remove_dir_all(&both).expect("cleanup");
    std::fs::remove_dir_all(&one).expect("cleanup");
}

#[test]
fn a_name_without_an_owner_is_present_when_the_bus_can_activate_it() {
    assert_eq!(fact_from(Ok(false), || Ok(true)), ServiceFact::Present);
    assert_eq!(fact_from(Ok(false), || Ok(false)), ServiceFact::Absent);
    assert_eq!(fact_from(Ok(true), || Ok(false)), ServiceFact::Present);
}

#[test]
fn a_keyboard_read_asks_only_for_the_remote_desktop() {
    let memo = ServiceMemo::new();
    let asked = std::cell::RefCell::new(Vec::new());
    let facts = memo.read_of(&[Service::RemoteDesktop], &|service| {
        asked.borrow_mut().push(service);
        ServiceFact::Present
    });
    assert_eq!(*asked.borrow(), vec![Service::RemoteDesktop]);
    assert_eq!(facts.remote_desktop, ServiceFact::Present);
    assert_eq!(facts.portal_screenshot, ServiceFact::Unread);
    assert_eq!(facts.wl_clipboard_tools, ServiceFact::Unread);
}

fn deadline(millis: u64) -> Deadline {
    Deadline::after(millis).expect("a deadline")
}

fn globals_session(
    label: &str,
    globals: &[(u32, &'static str, u32)],
) -> (
    ScratchDir,
    DesktopTransport,
    std::thread::JoinHandle<std::os::unix::net::UnixStream>,
) {
    let scratch = ScratchDir::new(label);
    let path = scratch.join("wayland-0");
    let listener = UnixListener::bind(&path).expect("a listening socket");
    let globals = globals.to_vec();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("the registry connects");
        first_round(&mut stream, &globals);
        stream
    });
    (scratch, DesktopTransport::Wayland(path), server)
}

#[test]
fn every_native_copy_manager_is_a_capture_fact() {
    for interface in [
        "ext_image_copy_capture_manager_v1",
        "zwlr_screencopy_manager_v1",
    ] {
        let (_scratch, desktop, _server) = globals_session(interface, &[(3, interface, 1)]);
        assert_eq!(
            read_live(Service::NativeCapture, &desktop, deadline(2_000)),
            ServiceFact::Present,
            "{interface}"
        );
    }
    let (_scratch, desktop, _server) = globals_session("no-copy", &[(3, "wl_seat", 9)]);
    assert_eq!(
        read_live(Service::NativeCapture, &desktop, deadline(2_000)),
        ServiceFact::Absent
    );
    assert_eq!(
        read_live(
            Service::NativeCapture,
            &DesktopTransport::X11Native(":1".into()),
            deadline(2_000)
        ),
        ServiceFact::Absent
    );
}

#[test]
fn every_native_data_control_manager_is_a_clipboard_fact() {
    let (_scratch, desktop, _server) =
        globals_session("ext-data-control", &[(3, "ext_data_control_manager_v1", 1)]);
    assert_eq!(
        read_live(Service::NativeClipboard, &desktop, deadline(2_000)),
        ServiceFact::Present
    );
    let (_scratch, desktop, _server) = globals_session(
        "wlr-only-data-control",
        &[(3, "zwlr_data_control_manager_v1", 2)],
    );
    assert_eq!(
        read_live(Service::NativeClipboard, &desktop, deadline(2_000)),
        ServiceFact::Absent
    );
    let (_scratch, desktop, _server) = globals_session("no-data-control", &[(3, "wl_seat", 9)]);
    assert_eq!(
        read_live(Service::NativeClipboard, &desktop, deadline(2_000)),
        ServiceFact::Absent
    );
}

#[test]
fn a_compositor_that_never_answers_leaves_the_native_facts_unread() {
    let scratch = ScratchDir::new("silent-copy");
    let path = scratch.join("wayland-0");
    let listener = UnixListener::bind(&path).expect("a listening socket");
    let _held = listener;
    assert_eq!(
        read_live(
            Service::NativeCapture,
            &DesktopTransport::Wayland(path),
            deadline(300)
        ),
        ServiceFact::Unread
    );
}
