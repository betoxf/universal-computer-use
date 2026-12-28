use agent_desktop_core::SystemOps;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;

use super::*;

fn update(control: &CursorOverlayControl) -> Result<(), AdapterError> {
    crate::LinuxAdapter::new().update_cursor_overlay(control)
}

#[test]
fn a_wayland_cursor_refusal_is_explicit_without_x11_fallback() {
    const CHILD: &str = "AD_CURSOR_WAYLAND_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let error = update(&CursorOverlayControl::enable(
            "wayland-proof".into(),
            Default::default(),
        ))
        .expect_err("unsupported");
        assert_eq!(
            error.code,
            agent_desktop_core::ErrorCode::PlatformNotSupported
        );
        let details = error.details.expect("explicit overlay state");
        assert_eq!(details["rendered"], false);
        assert_eq!(details["cause"], "wayland_session");
        return;
    }
    let path = std::env::current_dir()
        .unwrap()
        .join(format!(".cursor-wayland-{}.sock", std::process::id()));
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("reachable Wayland socket");
    const FILTER: &str = "system::overlay::cursor_overlay::tests::a_wayland_cursor_refusal_is_explicit_without_x11_fallback";
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", FILTER, "--nocapture"])
        .env(CHILD, "1")
        .env("WAYLAND_DISPLAY", &path)
        .output()
        .unwrap();
    drop(listener);
    std::fs::remove_file(path).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "{FILTER} must execute exactly one test: {output:?}"
    );
}

#[test]
#[ignore = "needs tests/e2e-linux/session/private-session.sh --wm -- tests/e2e-linux/session/private-wayland-shell.sh --"]
fn live_wayland_cursor_refusal_reports_unrendered_without_an_x11_window() {
    std::env::var("AGENT_DESKTOP_PRIVATE_SESSION").expect("private desktop");
    assert!(!std::env::var("WAYLAND_DISPLAY").unwrap().is_empty());
    let (oracle, index) = x11rb::connect(None).expect("private fallback X11 display");
    let root = oracle.setup().roots[index].root;
    let owner = oracle
        .intern_atom(false, b"_AGENT_DESKTOP_CURSOR_OWNER")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let error = update(&CursorOverlayControl::enable(
        "wayland-live-proof".into(),
        Default::default(),
    ))
    .expect_err("Wayland overlay is unsupported");
    assert_eq!(
        error.code,
        agent_desktop_core::ErrorCode::PlatformNotSupported
    );
    let details = error.details.expect("explicit overlay outcome");
    assert_eq!(details["rendered"], false);
    assert_eq!(details["cause"], "wayland_session");
    for window in oracle.query_tree(root).unwrap().reply().unwrap().children {
        let property = oracle
            .get_property(false, window, owner, AtomEnum::STRING, 0, 1024)
            .unwrap()
            .reply();
        if let Ok(property) = property {
            let id = serde_json::from_slice::<(String, Option<String>)>(&property.value).ok();
            assert!(id.is_none_or(|(session, _)| session != "wayland-live-proof"));
        }
    }
}
