use agent_desktop_core::{WindowInfo, WindowState};

use super::*;
use agent_desktop_core::ErrorCode;

fn silent_ownership_is_protected(
    launched: impl FnOnce() -> Result<bool, AdapterError>,
    windowed: impl FnOnce() -> bool,
    named: impl FnOnce() -> Result<bool, AdapterError>,
) -> Result<bool, AdapterError> {
    Ok(silent_app_ownership(launched, windowed, named)? == Ownership::Protected)
}

#[test]
fn a_silent_process_with_no_evidence_of_either_side_is_unproven_not_owned() {
    assert_eq!(
        silent_app_ownership(no, || false, no).unwrap(),
        Ownership::Unproven
    );
    assert_eq!(
        silent_app_ownership(yes, || false, no).unwrap(),
        Ownership::Proven
    );
    assert_eq!(
        silent_app_ownership(no, || true, no).unwrap(),
        Ownership::Proven
    );
}

use crate::system::x11::FrameFacts;
use std::os::unix::net::UnixListener;

#[test]
fn socket_ownership_belongs_to_the_listener_process_not_its_name() {
    let workspace = crate::system::test_support::scratch_dir::ScratchDir::new("ad-owner");
    let path = workspace.join("owner.sock");
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    let own = owns_socket(std::process::id(), &path);
    let unrelated = owns_socket(child.id(), &path);
    child.kill().unwrap();
    child.wait().unwrap();
    drop(listener);
    std::fs::remove_file(path).unwrap();
    assert!(own.unwrap());
    assert!(!unrelated.unwrap());
}

fn no() -> Result<bool, AdapterError> {
    Ok(false)
}

fn yes() -> Result<bool, AdapterError> {
    Ok(true)
}

#[test]
fn a_silent_process_is_protected_by_a_session_bus_name_unless_a_launch_started_it() {
    assert!(silent_ownership_is_protected(no, || false, yes).unwrap());
    assert!(!silent_ownership_is_protected(no, || false, no).unwrap());
    assert!(!silent_ownership_is_protected(yes, || false, yes).unwrap());
}

#[test]
fn a_launched_silent_process_is_cleared_without_reading_the_session_bus() {
    let reads = std::cell::Cell::new(0);
    let named = || {
        reads.set(reads.get() + 1);
        yes()
    };
    assert!(!silent_ownership_is_protected(yes, || false, named).unwrap());
    assert_eq!(reads.get(), 0);
}

#[test]
fn a_silent_process_with_a_managed_window_is_cleared_without_reading_the_session_bus() {
    let reads = std::cell::Cell::new(0);
    let named = || {
        reads.set(reads.get() + 1);
        yes()
    };
    assert!(!silent_ownership_is_protected(no, || true, named).unwrap());
    assert_eq!(reads.get(), 0);
}

#[test]
fn the_measured_session_processes_that_do_not_answer_keep_their_protection_by_their_windows() {
    let measured = [
        ("terminal server with a window", false, true, true, false),
        ("text editor with a window", false, true, true, false),
        (
            "text editor of a launch of this tool",
            true,
            true,
            true,
            false,
        ),
        ("portal backend, no window", false, false, true, true),
        ("portal frontend, no window", false, false, true, true),
    ];
    for (label, launched, has_window, owns_name, protected) in measured {
        let verdict =
            silent_ownership_is_protected(|| Ok(launched), || has_window, || Ok(owns_name))
                .unwrap();
        assert_eq!(verdict, protected, "{label}");
    }
}

#[test]
fn a_launch_marker_that_cannot_be_read_refuses_instead_of_protecting_by_name() {
    let unreadable = || Err(unknown());
    let error =
        silent_ownership_is_protected(unreadable, || false, yes).expect_err("unproven origin");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
}

fn window(unshown: bool) -> ListedWindow {
    ListedWindow {
        alert: false,
        app: 0,
        info: WindowInfo {
            id: "w-1".to_owned(),
            title: "Doc".to_owned(),
            app: "app".to_owned(),
            pid: 1.into(),
            process_instance: None,
            bounds: None,
            state: WindowState::default(),
        },
        active: false,
        modal: false,
        dialog: false,
        frame: FrameFacts {
            size_identity: false,
            pid: 1,
            title: "Doc".to_owned(),
            extents: None,
            global_position: false,
        },
        sheet: false,
        unshown,
    }
}

#[test]
fn a_window_the_manager_manages_shows_a_window_without_reading_the_tree() {
    let reads = std::cell::Cell::new(0);
    let listed = || {
        reads.set(reads.get() + 1);
        Ok(Vec::new())
    };
    assert!(shows_a_window(|| true, listed));
    assert_eq!(reads.get(), 0);
}

#[test]
fn a_shown_window_of_the_tree_shows_a_window_where_the_manager_manages_none() {
    assert!(shows_a_window(|| false, || Ok(vec![window(false)])));
    assert!(shows_a_window(
        || false,
        || Ok(vec![window(true), window(false)])
    ));
}

#[test]
fn a_husk_an_empty_tree_and_an_unreadable_tree_show_no_window() {
    assert!(!shows_a_window(|| false, || Ok(vec![window(true)])));
    assert!(!shows_a_window(|| false, || Ok(Vec::new())));
    assert!(!shows_a_window(|| false, || Err(unknown())));
}

#[test]
fn an_unreachable_display_is_reported_as_the_display_not_as_unproven_ownership() {
    use crate::system::display::display_error::DisplayCause;
    let caps = SessionCapabilities::for_test(
        DesktopTransport::BusOnly(DisplayCause::Missing {
            address: "DISPLAY=:999 names a server that is not running".to_owned(),
        }),
        None,
    );
    let error = socket_of(&caps).expect_err("no socket without a display");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(error.message.contains("display server is not running"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_socket_name_does_not_hide_the_listener_that_owns_a_socket() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;
    let mut name = b"ad-owner-\xff\xfe\x80-".to_vec();
    name.extend_from_slice(std::process::id().to_string().as_bytes());
    let unrelated =
        UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    let temp = std::env::temp_dir();
    let base = if temp.as_os_str().len() > 40 {
        std::path::Path::new("/tmp")
    } else {
        temp.as_path()
    };
    let workspace = crate::system::test_support::scratch_dir::ScratchDir::new_under(base, "u8");
    let path = workspace.join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let own = owns_socket(std::process::id(), &path);
    drop(listener);
    drop(unrelated);
    std::fs::remove_file(path).unwrap();
    assert!(own.unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn a_wayland_display_with_no_attested_peer_owns_nothing() {
    let workspace = crate::system::test_support::scratch_dir::ScratchDir::new("ad-owner-no-peer");
    let path = workspace.join("wayland-0");
    let _listener = UnixListener::bind(&path).expect("the display listens");
    let table = unix_table().expect("the table reads");
    assert!(
        crate::system::display::endpoint_socket::is_listening(&table, &path),
        "the listener is in the table, so only the peer can answer"
    );
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(path.clone()), None);
    let owner = DisplayOwner {
        caps: &caps,
        sockets: Ok(SocketOwner::Peer(None)),
        x11: false,
        manager: std::cell::OnceCell::new(),
        deadline: Deadline::after(1_000).expect("a deadline"),
    };
    assert!(owner.is_owner(std::process::id()).is_err());
    assert!(!owner.names_owner());
}

#[cfg(target_os = "linux")]
#[test]
fn the_display_socket_peer_names_the_process_that_listens() {
    let workspace = crate::system::test_support::scratch_dir::ScratchDir::new("ad-owner-peer");
    let path = workspace.join("wayland-0");
    let listener = UnixListener::bind(&path).expect("the display listens");
    assert!(owns_endpoint(std::process::id(), &path).unwrap());
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    assert!(!owns_endpoint(child.id(), &path).unwrap());
    child.kill().unwrap();
    child.wait().unwrap();
    drop(listener);
}
