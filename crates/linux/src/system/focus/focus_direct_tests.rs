use std::process::{Child, Command};
use std::sync::Arc;

use agent_desktop_core::{DeliverySemantics, ErrorCode, ProcessId, WindowState};

use super::seam_world::{TITLE, cause_of, deadline};
use super::*;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::process::process_facts;

fn window_of(pid: u32, instance: &str) -> WindowInfo {
    WindowInfo {
        id: crate::system::bus::window_id::encode(":1.7", "/org/a11y/atspi/accessible/5")
            .expect("an id"),
        title: TITLE.to_owned(),
        app: "sleeper".to_owned(),
        pid: ProcessId::new(pid),
        process_instance: Some(instance.to_owned()),
        bounds: None,
        state: WindowState::default(),
    }
}

fn sleeper() -> Child {
    Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep starts")
}

fn run_direct(window: &WindowInfo) -> Result<Activation, AdapterError> {
    let caps = Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native("127.0.0.1:59".to_owned()),
        None,
    ));
    let bus = SharedBus::default();
    let txn = FocusTxn::new(&bus, window, caps, deadline())?;
    run(&txn, window, deadline())
}

fn reap(mut child: Child) {
    let _ = Command::new("kill")
        .args(["-CONT", &child.id().to_string()])
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_stopped_application_is_refused_as_unresponsive_before_anything_is_read() {
    let child = sleeper();
    Command::new("kill")
        .args(["-STOP", &child.id().to_string()])
        .status()
        .expect("stopped");
    for _ in 0..400 {
        if crate::system::process::proc_stat::is_stopped(child.id()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let instance = process_facts::read(child.id()).expect("readable").instance;
    let error = run_direct(&window_of(child.id(), &instance)).expect_err("stopped");
    reap(child);
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
}

#[test]
fn another_process_instance_or_an_exited_process_ends_the_ref_before_any_read() {
    let live = sleeper();
    let changed = run_direct(&window_of(live.id(), "ffff0000:1")).expect_err("changed");
    assert_eq!(changed.code, ErrorCode::StaleRef);
    let (pid, instance) = (
        live.id(),
        process_facts::read(live.id()).expect("readable").instance,
    );
    reap(live);
    let exited = run_direct(&window_of(pid, &instance));
    assert_eq!(exited.expect_err("gone").code, ErrorCode::StaleRef);
}

#[test]
fn a_window_id_of_another_format_is_refused_before_any_read() {
    let mut foreign = window_of(std::process::id(), "instance");
    foreign.id = "0x400003".to_owned();
    assert_eq!(
        run_direct(&foreign).expect_err("foreign").code,
        ErrorCode::InvalidArgs
    );
}

#[test]
fn a_wayland_desktop_refuses_activation_naming_the_session_before_any_write() {
    let caps = Arc::new(SessionCapabilities::for_test(
        DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
        None,
    ));
    let bus = SharedBus::default();
    let child = sleeper();
    let instance = process_facts::read(child.id()).expect("readable").instance;
    let window = window_of(child.id(), &instance);
    let txn = FocusTxn::new(&bus, &window, caps, deadline()).expect("a transaction");
    let error = run(&txn, &window, deadline()).expect_err("wayland");
    reap(child);
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause_of(&error), Some("wayland_session"));
    let details = error.details.as_ref().expect("details");
    assert_eq!(details["correlation"], "none");
    assert_eq!(details["reason"], "no_authoritative_join");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}
