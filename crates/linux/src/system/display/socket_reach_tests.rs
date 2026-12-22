use std::path::Path;

use super::*;

const HEADER: &str = "Num       RefCount Protocol Flags    Type St Inode Path\n";

fn table(rows: &[&str]) -> Vec<u8> {
    format!("{HEADER}{}", rows.join("\n")).into_bytes()
}

#[test]
fn a_listening_file_socket_is_reachable() {
    let rows = table(&[
        "0000000000000000: 00000002 00000000 00010000 0001 01 4242 /run/user/1000/wayland-0",
    ]);
    assert_eq!(
        reach_from(&rows, Path::new("/run/user/1000/wayland-0"), true, true),
        Reach::Connected
    );
    assert_eq!(
        reach_from(&rows, Path::new("/run/user/1000/wayland-0"), false, true),
        Reach::Missing
    );
}

#[test]
fn a_socket_file_nobody_listens_on_is_refused() {
    let connected_client =
        table(&["0000000000000000: 00000003 00000000 00000000 0001 03 9 /run/user/1000/wayland-0"]);
    assert_eq!(
        reach_from(
            &connected_client,
            Path::new("/run/user/1000/wayland-0"),
            true,
            true
        ),
        Reach::Refused
    );
    assert_eq!(
        reach_from(
            &table(&[]),
            Path::new("/run/user/1000/wayland-0"),
            true,
            true
        ),
        Reach::Refused
    );
}

#[test]
fn a_path_with_no_file_and_no_listener_is_missing() {
    let rows = table(&["0000000000000000: 00000002 00000000 00010000 0001 01 4242 /run/other"]);
    assert_eq!(
        reach_from(&rows, Path::new("/run/user/1000/wayland-9"), false, true),
        Reach::Missing
    );
}

#[test]
fn only_local_display_names_have_a_number() {
    assert_eq!(local_number(":1"), Some("1"));
    assert_eq!(local_number(":12.0"), Some("12"));
    assert_eq!(local_number("unix:3"), Some("3"));
    assert_eq!(local_number("host:0"), None);
    assert_eq!(local_number(":"), None);
    assert_eq!(local_number(":x"), None);
}

#[test]
fn a_remote_display_is_assumed_reachable_because_it_is_not_probed() {
    assert_eq!(socket_reach(Endpoint::X11("host:0")), Reach::Connected);
}

#[cfg(target_os = "linux")]
#[test]
fn the_kernel_table_sees_a_real_listener_and_then_its_stale_file() {
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-probe").into_path();
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let live = dir.join("live");
    let listener = std::os::unix::net::UnixListener::bind(&live).expect("bind");
    assert_eq!(socket_reach(Endpoint::Wayland(&live)), Reach::Connected);
    drop(listener);
    wait_until_the_listener_is_released(&live);
    assert_eq!(socket_reach(Endpoint::Wayland(&live)), Reach::Refused);
    assert_eq!(
        socket_reach(Endpoint::Wayland(&dir.join("absent"))),
        Reach::Missing
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// Waits until no row of the kernel's table names `path`. Another test of this
/// binary forks a child, and a child forked while the listener is open holds a
/// copy of its descriptor until `exec` closes it.
#[cfg(target_os = "linux")]
fn wait_until_the_listener_is_released(path: &Path) {
    let name = path.to_str().expect("utf8 path");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        let text = String::from_utf8_lossy(&unix_table().unwrap_or_default()).into_owned();
        if !text.lines().any(|line| line.ends_with(name)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the kernel never released the listener at {path:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn an_abstract_alias_does_not_make_a_wayland_transport() {
    use std::ffi::OsString;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-caps-alias");
    let socket = dir.join("wayland-0");
    let name = socket.to_str().expect("utf8 path").to_owned();
    let runtime = dir.path().to_str().expect("the runtime dir").to_owned();
    let alias = UnixListener::bind_addr(
        &SocketAddr::from_abstract_name(name.as_bytes()).expect("an abstract name"),
    )
    .expect("the alias binds");
    let scope = EndpointScope::from_vars(&|variable| match variable {
        "WAYLAND_DISPLAY" => Some(OsString::from(&name)),
        "XDG_RUNTIME_DIR" => Some(OsString::from(&runtime)),
        _ => None,
    });
    let caps = SessionCapabilities::build(scope, &socket_reach);
    assert!(
        matches!(caps.desktop(), DesktopTransport::BusOnly(_)),
        "{:?}",
        caps.desktop()
    );
    drop(alias);
}

#[test]
fn a_non_utf8_socket_name_does_not_hide_a_listening_x11_socket() {
    let mut bytes = HEADER.as_bytes().to_vec();
    bytes.extend_from_slice(
        b"0000000000000000: 00000002 00000000 00010000 0001 01 11 @app-\xff\xfe\x80\n",
    );
    bytes.extend_from_slice(
        b"0000000000000000: 00000002 00000000 00010000 0001 01 4242 /tmp/.X11-unix/X0\n",
    );
    assert_eq!(
        reach_from(&bytes, Path::new("/tmp/.X11-unix/X0"), true, true),
        Reach::Connected
    );
}

#[test]
fn a_socket_file_with_no_row_is_reachable_when_the_table_misses_other_namespaces() {
    let path = Path::new("/tmp/.X11-unix/X77");
    assert_eq!(reach_from(&table(&[]), path, true, false), Reach::Connected);
    assert_eq!(reach_from(&table(&[]), path, true, true), Reach::Refused);
    assert_eq!(reach_from(&table(&[]), path, false, false), Reach::Missing);
}
