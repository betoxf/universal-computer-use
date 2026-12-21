use agent_desktop_core::{
    ClipboardContent, ClipboardFormat, Deadline, DeliverySemantics, ErrorCode,
};

use super::*;
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_capabilities::DesktopTransport;

fn no_display() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None)
}

fn lease() -> InteractionLease {
    InteractionLease::guarded(Deadline::after(1_000).expect("a deadline"), ()).expect("a lease")
}

fn assert_refused_before_any_change(error: AdapterError) {
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_read_with_no_usable_display_is_not_delivered() {
    let deadline = Deadline::after(1_000).expect("a deadline");
    let error = get_from(
        &no_display(),
        &ClipboardTools::default(),
        ClipboardFormat::Text,
        deadline,
    )
    .expect_err("refused");
    assert_refused_before_any_change(error);
}

#[test]
fn a_set_with_no_usable_display_is_not_delivered() {
    let content = ClipboardContent::Text("hello".to_owned());
    let error = set_from(
        &no_display(),
        &ClipboardTools::default(),
        &content,
        &lease(),
    )
    .expect_err("refused");
    assert_refused_before_any_change(error);
}

#[test]
fn a_clear_with_no_usable_display_is_not_delivered() {
    let error =
        clear_from(&no_display(), &ClipboardTools::default(), &lease()).expect_err("refused");
    assert_refused_before_any_change(error);
}

fn wayland() -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(std::path::PathBuf::from("/wl")),
        None,
    )
}

fn tools_on(path: &std::path::Path) -> ClipboardTools {
    ClipboardTools {
        search_path: Some(path.as_os_str().to_owned()),
    }
}

#[test]
fn a_wayland_clipboard_without_both_tools_is_refused_by_the_route_before_any_tool_runs() {
    let empty =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-clip-none").into_path();
    std::fs::create_dir_all(&empty).expect("scratch dir");
    let routed = routed(
        &wayland(),
        &tools_on(&empty),
        "wl-paste",
        Deadline::after(1_000).expect("a deadline"),
    );
    std::fs::remove_dir_all(&empty).expect("cleanup");
    let error = routed.err().expect("refused");
    assert_refused_before_any_change(error);
}

#[test]
fn a_wayland_clipboard_with_both_tools_goes_to_the_tools() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::system::test_support::scratch_dir::ScratchDir::new("ad-clip-both").into_path();
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for tool in ["wl-copy", "wl-paste"] {
        let file = dir.join(tool);
        std::fs::write(&file, "#!/bin/sh\n").expect("write tool");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let routed = routed(
        &wayland(),
        &tools_on(&dir),
        "wl-paste",
        Deadline::after(1_000).expect("a deadline"),
    );
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(matches!(routed, Ok(Target::Tools)));
}

fn both_tools_in(label: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-clip-{label}"))
            .into_path();
    std::fs::create_dir_all(&dir).expect("scratch dir");
    for tool in ["wl-copy", "wl-paste"] {
        let file = dir.join(tool);
        std::fs::write(&file, "#!/bin/sh\n").expect("write tool");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    dir
}

fn routed_over_compositor(globals: &'static [(u32, &'static str, u32)]) -> Target {
    use crate::system::test_support::scratch_dir::ScratchDir;
    use crate::system::test_support::wayland_wire::{
        callback_done, first_round, read_until_sync, send, sync_callback,
    };
    let scratch = ScratchDir::new("clip-route");
    let socket = scratch.join("wayland-0");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
    let compositor = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        first_round(&mut stream, globals);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            loop {
                let requests = read_until_sync(&mut stream);
                send(&mut stream, &callback_done(sync_callback(&requests)));
            }
        }));
    });
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(socket.clone()), None);
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let label = format!(
        "route-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let tools = both_tools_in(&label);
    let target = routed(
        &caps,
        &tools_on(&tools),
        "wl-paste",
        Deadline::after(3_000).expect("a deadline"),
    )
    .expect("a route");
    std::fs::remove_dir_all(&tools).expect("cleanup");
    compositor.join().expect("the compositor thread ends");
    target
}

#[test]
fn a_session_that_advertises_data_control_gets_the_native_owner_even_with_the_tools_installed() {
    let target =
        routed_over_compositor(&[(1, "wl_seat", 9), (2, "ext_data_control_manager_v1", 1)]);
    assert!(matches!(target, Target::DataControl(_)));
}

#[test]
fn a_session_without_data_control_goes_to_the_tools() {
    let target = routed_over_compositor(&[(1, "wl_seat", 9)]);
    assert!(matches!(target, Target::Tools));
}
