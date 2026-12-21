use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use agent_desktop_core::{Deadline, ErrorCode};

use super::*;
use crate::system::test_support::headless_session::HeadlessSession;
use crate::system::test_support::scratch_dir::ScratchDir;
use crate::system::test_support::wayland_wire::{
    first_round, global, global_remove, send, spawn_compositor,
};

fn deadline(millis: u64) -> Deadline {
    Deadline::after(millis).expect("a deadline builds")
}

fn globals_over(stream: UnixStream) -> Link<GlobalsOnly> {
    open_stream(stream).expect("a stream opens")
}

#[test]
fn a_missing_socket_is_no_answer() {
    let scratch = ScratchDir::new("registry-missing");
    let opened = open::<GlobalsOnly>(&scratch.join("wayland-0"), deadline(500))
        .expect("a missing socket is not an error");
    assert!(opened.is_none());
}

#[test]
fn a_path_that_names_no_socket_is_no_answer() {
    let scratch = ScratchDir::new("registry-regular");
    let path = scratch.join("wayland-0");
    std::fs::write(&path, "").expect("a regular file");
    let opened = open::<GlobalsOnly>(&path, deadline(500)).expect("a refused connect is no error");
    assert!(opened.is_none());
}

#[test]
fn a_compositor_that_accepts_and_never_answers_is_the_silent_cause_in_time() {
    let scratch = ScratchDir::new("registry-silent");
    let path = scratch.join("wayland-0");
    let listener = UnixListener::bind(&path).expect("a listening socket");
    let mut globals = SessionGlobals::new(path);
    let started = Instant::now();
    let error = globals
        .read(deadline(300))
        .map(|_| ())
        .expect_err("a silent compositor times out");
    let _held = listener.accept().expect("the client connected");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|d| d.get("display_unavailable")),
        Some(&serde_json::json!("silent"))
    );
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_compositor_that_hangs_up_is_no_answer() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    drop(compositor);
    let mut link = globals_over(client);
    let mut state = GlobalsOnly::default();
    assert!(
        !link
            .roundtrip(&mut state, deadline(2_000))
            .expect("a broken stream is not an error")
    );
}

#[test]
fn an_advertised_global_is_recorded_with_its_version() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(
            stream,
            &[(3, "zwlr_virtual_pointer_manager_v1", 2), (4, "wl_seat", 9)],
        );
    });
    let mut link = globals_over(client);
    let mut state = GlobalsOnly::default();
    assert!(
        link.roundtrip(&mut state, deadline(5_000))
            .expect("a round trip")
    );
    handle.join().expect("the compositor thread ends");
    assert_eq!(
        state.record.version_of("zwlr_virtual_pointer_manager_v1"),
        Some(2)
    );
    assert_eq!(state.record.version_of("wl_seat"), Some(9));
    assert_eq!(
        state.record.version_of("zwp_virtual_keyboard_manager_v1"),
        None
    );
    assert!(state.record.is_valid());
}

#[test]
fn a_global_removed_at_runtime_invalidates_the_record() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(stream, &[(3, "wl_output", 4), (4, "wl_seat", 9)]);
    });
    let mut link = globals_over(client);
    let mut state = GlobalsOnly::default();
    assert!(
        link.roundtrip(&mut state, deadline(5_000))
            .expect("a round trip")
    );
    let mut compositor = handle.join().expect("the compositor thread ends");
    send(&mut compositor, &global_remove(77));
    assert!(wait_until_drained(&mut link, &mut state));
    assert!(state.record.is_valid());
    send(&mut compositor, &global_remove(3));
    assert!(wait_until_drained(&mut link, &mut state));
    assert!(!state.record.is_valid());
    assert_eq!(state.record.version_of("wl_output"), None);
    assert_eq!(state.record.version_of("wl_seat"), Some(9));
}

#[test]
fn a_global_added_later_does_not_invalidate_the_record() {
    let (client, compositor) = UnixStream::pair().expect("a socket pair");
    let handle = spawn_compositor(compositor, |stream| {
        first_round(stream, &[(3, "wl_output", 4)]);
    });
    let mut link = globals_over(client);
    let mut state = GlobalsOnly::default();
    assert!(
        link.roundtrip(&mut state, deadline(5_000))
            .expect("a round trip")
    );
    let mut compositor = handle.join().expect("the compositor thread ends");
    send(&mut compositor, &global(9, "wl_seat", 9));
    assert!(wait_until_drained(&mut link, &mut state));
    assert!(state.record.is_valid());
    assert_eq!(state.record.version_of("wl_seat"), Some(9));
}

fn wait_until_drained(link: &mut Link<GlobalsOnly>, state: &mut GlobalsOnly) -> bool {
    let started = Instant::now();
    let before = state.record.globals.len();
    let version = state.record.invalid;
    loop {
        assert!(link.drain(state), "the connection stays up");
        if state.record.globals.len() != before || state.record.invalid != version {
            return true;
        }
        if started.elapsed() > Duration::from_millis(300) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs a headless wlroots compositor; run with --ignored in the wl lab"]
fn a_real_compositor_advertises_its_output_and_input_globals() {
    assert!(
        HeadlessSession::available(),
        "the lab image has the compositor"
    );
    let session = HeadlessSession::start();
    let mut globals = SessionGlobals::new(session.socket().to_path_buf());
    let record = globals
        .read(deadline(5_000))
        .expect("the compositor answers")
        .expect("a record");
    assert!(
        record
            .version_of("wl_output")
            .is_some_and(|version| version >= 4)
    );
    assert!(record.version_of("zxdg_output_manager_v1").is_some());
    assert!(
        record
            .version_of("zwlr_virtual_pointer_manager_v1")
            .is_some()
    );
    assert!(record.is_valid());
}

#[test]
#[ignore = "needs a headless wlroots compositor; run with --ignored in the wl lab"]
fn unplugging_a_real_output_invalidates_the_record() {
    assert!(
        HeadlessSession::available(),
        "the lab image has the compositor"
    );
    let session = HeadlessSession::start();
    session.command("create_output");
    let mut globals = SessionGlobals::new(session.socket().to_path_buf());
    let outputs_before = globals
        .read(deadline(5_000))
        .expect("the compositor answers")
        .expect("a record")
        .advertised("wl_output")
        .len();
    assert_eq!(outputs_before, 2);
    session.command("output HEADLESS-2 unplug");
    let started = Instant::now();
    loop {
        let record = globals
            .read(deadline(5_000))
            .expect("the compositor answers")
            .expect("a record");
        if !record.is_valid() {
            assert_eq!(record.advertised("wl_output").len(), 1);
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the removal never arrived"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_peer_of_a_socket_path_is_the_process_that_listens_there() {
    let scratch = ScratchDir::new("registry-peer");
    let socket = scratch.join("wayland-0");
    let _listener = UnixListener::bind(&socket).expect("this process listens");
    assert_eq!(
        socket_peer_pid(&socket, deadline(500)),
        Some(std::process::id())
    );
}

#[test]
fn a_symlink_to_the_display_socket_names_no_peer() {
    let scratch = ScratchDir::new("registry-symlink");
    let socket = scratch.join("wayland-0");
    let link = scratch.join("wayland-link");
    let _listener = UnixListener::bind(&socket).expect("this process listens");
    std::os::unix::fs::symlink(&socket, &link).expect("the link is made");
    assert_eq!(socket_peer_pid(&link, deadline(500)), None);
    assert_eq!(
        socket_peer_pid(&socket, deadline(500)),
        Some(std::process::id())
    );
}

/// Hands `link` to another user where this process may, so the link belongs to
/// no privileged owner and the walker must refuse it.
fn plant_by_a_foreign_owner(link: &std::path::Path) {
    if rustix::process::getuid() != rustix::fs::Uid::ROOT {
        return;
    }
    let _ = rustix::fs::chownat(
        rustix::fs::CWD,
        link,
        Some(rustix::fs::Uid::from_raw(65_534)),
        Some(rustix::fs::Gid::from_raw(65_534)),
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    );
}

#[test]
fn a_symlinked_ancestor_is_followed_only_when_root_owns_the_link() {
    use std::os::unix::fs::MetadataExt;
    let scratch = ScratchDir::new("registry-ancestor-link");
    let real = scratch.join("real");
    std::fs::create_dir(&real).expect("the real directory");
    let socket = real.join("wayland-0");
    let _listener = UnixListener::bind(&socket).expect("this process listens");
    let link = scratch.join("linked");
    std::os::unix::fs::symlink(&real, &link).expect("the link is made");
    plant_by_a_foreign_owner(&link);
    let root_owned = std::fs::symlink_metadata(&link).expect("the link").uid() == 0;
    assert_eq!(
        socket_peer_pid(&link.join("wayland-0"), deadline(500)) == Some(std::process::id()),
        root_owned,
        "a symlinked directory is followed only when root owns the link"
    );
    assert_eq!(
        socket_peer_pid(&socket, deadline(500)),
        Some(std::process::id())
    );
}

#[test]
fn a_path_nobody_listens_on_names_no_peer() {
    let scratch = ScratchDir::new("registry-no-peer");
    assert_eq!(
        socket_peer_pid(&scratch.join("wayland-0"), deadline(500)),
        None
    );
}
