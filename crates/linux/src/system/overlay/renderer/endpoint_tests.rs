use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Barrier};

use serde_json::json;

use crate::system::test_support::scratch_dir::ScratchDir;

use super::*;

const WITHIN: Duration = Duration::from_millis(300);

#[test]
fn the_runtime_directory_falls_back_to_the_login_directory_the_user_owns() {
    let root = ScratchDir::new("endpoint-login");
    let uid = rustix::process::getuid().as_raw();
    fs::create_dir_all(root.join(uid.to_string())).unwrap();
    fs::set_permissions(
        root.join(uid.to_string()),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(
        runtime_directory(None, root.path(), uid),
        Some(root.join(uid.to_string()))
    );
    assert_eq!(runtime_directory(None, root.path(), uid + 1), None);
    assert_eq!(
        runtime_directory(Some("/named".into()), root.path(), uid),
        Some(root.join(uid.to_string())),
        "a named directory that does not exist is not a directory to trust"
    );
    assert_eq!(
        runtime_directory(Some("relative".into()), root.path(), uid),
        Some(root.join(uid.to_string())),
        "a relative XDG_RUNTIME_DIR is not a directory to trust"
    );
}

#[test]
fn a_named_runtime_directory_must_be_private_to_the_user() {
    let root = ScratchDir::new("endpoint-named");
    let uid = rustix::process::getuid().as_raw();
    let login = root.join("login");
    fs::create_dir_all(login.join(uid.to_string())).unwrap();
    fs::set_permissions(
        login.join(uid.to_string()),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let wide = root.join("wide");
    fs::create_dir_all(&wide).unwrap();
    fs::set_permissions(&wide, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        runtime_directory(Some(wide.clone().into_os_string()), &login, uid),
        Some(login.join(uid.to_string())),
        "an XDG_RUNTIME_DIR other users can write is not a directory to trust"
    );
    fs::set_permissions(&wide, fs::Permissions::from_mode(0o700)).unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&wide, &link).unwrap();
    assert_eq!(
        runtime_directory(Some(link.into_os_string()), &login, uid),
        Some(login.join(uid.to_string())),
        "a symlink can be pointed elsewhere after the check"
    );
    assert_eq!(
        runtime_directory(Some(wide.clone().into_os_string()), &login, uid),
        Some(wide)
    );
}

#[test]
fn without_a_runtime_directory_the_endpoint_lives_in_the_state_root() {
    let endpoint = Endpoint::for_display(":99", Path::new("/state"), None);
    assert_eq!(endpoint.socket.parent(), Some(Path::new("/state/cursor")));
    let with = Endpoint::for_display(":99", Path::new("/state"), Some(Path::new("/run/user/1")));
    assert_eq!(
        with.socket.parent(),
        Some(Path::new("/run/user/1/agent-desktop"))
    );
}

#[test]
fn one_display_and_state_root_name_one_endpoint_and_any_change_names_another() {
    let runtime = Some(Path::new("/run/user/1"));
    let base = Endpoint::for_display(":99", Path::new("/state"), runtime);
    assert_eq!(
        base,
        Endpoint::for_display(":99", Path::new("/state"), runtime)
    );
    assert_ne!(
        base,
        Endpoint::for_display(":100", Path::new("/state"), runtime)
    );
    assert_ne!(
        base,
        Endpoint::for_display(":99", Path::new("/other"), runtime)
    );
}

#[test]
fn a_socket_path_too_long_for_an_address_is_refused() {
    let long = PathBuf::from(format!("/{}", "a".repeat(120)));
    let endpoint = Endpoint::for_display(":99", &long, None);
    assert_eq!(
        endpoint.prepare().unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn four_racing_renderers_leave_exactly_one_holder_of_the_lock() {
    let root = ScratchDir::new("endpoint-race");
    let endpoint = Arc::new(Endpoint::for_display(":99", root.path(), Some(root.path())));
    let barrier = Arc::new(Barrier::new(4));
    let release = Arc::new(Barrier::new(5));
    let mut racers = Vec::new();
    for _ in 0..4 {
        let (endpoint, barrier, release) = (endpoint.clone(), barrier.clone(), release.clone());
        racers.push(std::thread::spawn(move || {
            barrier.wait();
            let held = endpoint.take_lock(150).unwrap();
            release.wait();
            held.is_some()
        }));
    }
    release.wait();
    let winners = racers
        .into_iter()
        .map(|racer| racer.join().unwrap())
        .filter(|won| *won)
        .count();
    assert_eq!(winners, 1);
    assert!(
        endpoint.take_lock(150).unwrap().is_some(),
        "released lock is takeable"
    );
}

#[test]
fn a_line_round_trips_and_a_cut_line_is_an_error() {
    let (left, right) = UnixStream::pair().unwrap();
    write_line(&left, &json!({"ok": true})).unwrap();
    assert_eq!(read_line(&right, WITHIN).unwrap(), json!({"ok": true}));
    use std::io::Write;
    (&left).write_all(b"{\"ok\":").unwrap();
    drop(left);
    assert_eq!(
        read_line(&right, WITHIN).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn a_line_over_the_size_limit_is_refused_before_it_ends() {
    let (left, right) = UnixStream::pair().unwrap();
    let writer = std::thread::spawn(move || {
        let big = vec![b'a'; MAX_LINE_BYTES + 8192];
        let _ = (&left).write_all(&big);
    });
    assert_eq!(
        read_line(&right, Duration::from_secs(2))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    drop(right);
    writer.join().unwrap();
}

#[test]
fn a_peer_that_drips_bytes_is_cut_off_at_the_total_time_limit() {
    let (left, right) = UnixStream::pair().unwrap();
    let dripper = std::thread::spawn(move || {
        for _ in 0..40 {
            if (&left).write_all(b" ").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let started = Instant::now();
    let fault = read_line(&right, WITHIN).unwrap_err();
    assert!(matches!(
        fault.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ));
    assert!(started.elapsed() < Duration::from_millis(700));
    drop(right);
    dripper.join().unwrap();
}

#[test]
fn only_a_draw_request_with_a_control_is_accepted() {
    let control = CursorOverlayControl::hide("s".into());
    let request = draw_request(&control).unwrap();
    assert_eq!(
        parse_request(request.clone()).unwrap(),
        Request::Draw(Box::new(control.clone()))
    );
    let mut renamed = request.clone();
    renamed["method"] = json!("type");
    let mut extra = request.clone();
    extra["extra"] = json!(1);
    let missing = json!({"method": DRAW_METHOD});
    let bare = serde_json::to_value(&control).unwrap();
    for refused in [
        renamed,
        extra,
        missing,
        bare,
        json!([]),
        json!({"method": 7}),
    ] {
        assert!(parse_request(refused.clone()).is_err(), "{refused}");
    }
}

#[test]
fn a_hold_and_a_release_are_accepted_with_exactly_their_own_fields() {
    let bound = Duration::from_millis(750);
    assert_eq!(
        parse_request(hold_request(bound)).unwrap(),
        Request::Hold { bound }
    );
    assert_eq!(parse_request(release_request()).unwrap(), Request::Release);
    for refused in [
        json!({"method": HOLD_METHOD}),
        json!({"method": HOLD_METHOD, "bound_ms": "soon"}),
        json!({"method": HOLD_METHOD, "bound_ms": 5, "extra": 1}),
        json!({"method": RELEASE_METHOD, "bound_ms": 5}),
    ] {
        assert!(parse_request(refused.clone()).is_err(), "{refused}");
    }
}

#[test]
fn a_peer_is_read_only_as_this_user_running_this_executable() {
    let (mine, other) = (Some((1, 10)), Some((1, 11)));
    assert!(trusts(5, 5, mine, mine));
    assert!(!trusts(6, 5, mine, mine), "another user");
    assert!(!trusts(5, 5, other, mine), "another executable");
    assert!(
        !trusts(5, 5, None, None),
        "an executable that cannot be read"
    );
    assert!(!trusts(5, 5, None, mine));
}

#[test]
fn the_kernel_names_this_process_as_the_peer_of_its_own_socket() {
    let (left, _right) = UnixStream::pair().unwrap();
    assert_eq!(
        peer_credentials(&left),
        Some((rustix::process::geteuid().as_raw(), std::process::id()))
    );
    assert!(peer_is_trusted(&left));
}

#[test]
fn another_executable_of_the_same_user_is_not_this_one() {
    let mut other = std::process::Command::new("sleep")
        .arg("5")
        .spawn()
        .unwrap();
    let theirs = executable(&other.id().to_string());
    let ours = executable("self");
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(theirs.is_some() && ours.is_some());
    assert!(!trusts(5, 5, theirs, ours));
}

#[test]
fn a_directory_wider_than_0700_or_a_link_to_one_is_refused() {
    let root = ScratchDir::new("endpoint-wide");
    let endpoint = Endpoint::for_display(":98", root.path(), Some(root.path()));
    let directory = endpoint.socket.parent().unwrap().to_path_buf();
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        endpoint.prepare().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    endpoint.prepare().unwrap();
    fs::remove_dir(&directory).unwrap();
    let elsewhere = ScratchDir::new("endpoint-wide-target");
    std::os::unix::fs::symlink(elsewhere.path(), &directory).unwrap();
    assert_eq!(
        endpoint.prepare().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn a_sealed_socket_is_mode_0600() {
    let root = ScratchDir::new("endpoint-seal");
    let endpoint = Endpoint::for_display(":97", root.path(), Some(root.path()));
    endpoint.prepare().unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(&endpoint.socket).unwrap();
    fs::set_permissions(&endpoint.socket, fs::Permissions::from_mode(0o666)).unwrap();
    endpoint.seal_socket().unwrap();
    let mode = fs::metadata(&endpoint.socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn one_screen_with_or_without_zero_or_unix_host_is_one_endpoint() {
    let root = Path::new("/state");
    let base = Endpoint::for_display(":0", root, None);
    for same in [":0.0", "unix:0", "unix:0.0"] {
        assert_eq!(base, Endpoint::for_display(same, root, None), "{same}");
    }
    assert_eq!(
        Endpoint::for_display(":0.1", root, None),
        Endpoint::for_display("unix:0.1", root, None),
    );
    for other in [":0.1", ":1", "host:0", "host:0.0"] {
        assert_ne!(base, Endpoint::for_display(other, root, None), "{other}");
    }
    assert_eq!(endpoint_display_key("host:10"), "host:10.0");
    assert_eq!(endpoint_display_key("host:10.0"), "host:10.0");
    assert_eq!(endpoint_display_key("host:10.1"), "host:10.1");
}

#[test]
fn an_executable_that_still_answers_its_own_file_was_not_replaced() {
    let path = Path::new("/usr/lib/agent-desktop");
    let id = Some((1, 10));
    assert!(!binary_replaced(Some(path), id, id));
    assert!(!binary_replaced(Some(path), None, None));
}

#[test]
fn a_new_file_at_the_executable_path_is_a_replacement() {
    let path = Path::new("/usr/lib/agent-desktop");
    assert!(binary_replaced(Some(path), Some((1, 10)), Some((1, 11))));
}

#[test]
fn a_deleted_or_missing_executable_is_a_replacement() {
    let deleted = Path::new("/usr/lib/agent-desktop (deleted)");
    assert!(binary_replaced(Some(deleted), Some((1, 10)), Some((1, 10))));
    assert!(binary_replaced(
        Some(Path::new("/usr/lib/agent-desktop")),
        Some((1, 10)),
        None
    ));
}
