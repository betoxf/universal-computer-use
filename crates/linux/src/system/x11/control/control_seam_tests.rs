use std::process::{Child, Command};
use std::sync::mpsc::channel;
use std::time::Duration;

use agent_desktop_core::ProcessIdentity;
use x11rb::protocol::xproto::ConnectionExt;

use super::activate::OwnedWindow;
use super::control_send::close_window;
use super::window_facts::read_facts;
use super::*;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts;
use crate::system::x11::seam::Seam;
use crate::system::x11::stacking::types::StackingSource;
use crate::system::x11::{DisplayReader, X11Read};
use crate::tree::test_support::helpers::deadline;

fn instance_of(pid: u32) -> String {
    process_facts::read(pid)
        .expect("the process is readable")
        .instance
}

fn sleeper() -> Child {
    Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleep starts")
}

fn closed_by(seam: &Seam, window: u32, pid: u32, instance: &str) -> Result<(), ControlError> {
    close_window(&seam.caps(), window, pid, instance, deadline(3_000))
}

#[test]
fn a_display_that_never_answers_times_out_a_close_with_the_known_code() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = listener.local_addr().expect("address").port();
    let caps = SessionCapabilities::for_test(
        DesktopTransport::X11Native(format!("127.0.0.1:{}", port - 6000)),
        None,
    );
    let outcome = close_window(&caps, 1, std::process::id(), "any", deadline(300));
    assert_eq!(outcome, Err(ControlError::TimedOut));
}

#[test]
fn a_session_with_no_window_manager_reads_no_manager_everywhere() {
    let seam = Seam::start();
    let window = seam.window(std::process::id());
    let caps = seam.caps();
    let owner = ProcessIdentity::new(std::process::id(), instance_of(std::process::id()));
    assert_eq!(
        read_facts(&caps, window, &owner, deadline(3_000)),
        X11Read::NoManager
    );
    let reader = DisplayReader::new(&caps);
    assert_eq!(reader.clients_within(deadline(3_000)), X11Read::NoManager);
    assert_eq!(
        reader.read_within(window, deadline(3_000)),
        X11Read::NoManager
    );
}

#[test]
fn a_current_owner_receives_the_close_request() {
    let mut seam = Seam::start();
    let pid = std::process::id();
    let window = seam.window(pid);
    seam.become_manager();
    assert_eq!(closed_by(&seam, window, pid, &instance_of(pid)), Ok(()));
    let message = seam
        .next_message(Duration::from_secs(2))
        .expect("close arrives");
    assert_eq!(message.window, window);
    assert_eq!(message.type_, seam.atom("_NET_CLOSE_WINDOW"));
}

#[test]
fn a_recycled_xid_is_not_closed() {
    let mut seam = Seam::start();
    let mut other = sleeper();
    let window = seam.window(std::process::id());
    seam.become_manager();
    let target = other.id();
    let outcome = closed_by(&seam, window, target, &instance_of(target));
    other.kill().expect("killed");
    other.wait().expect("reaped");
    assert_eq!(outcome, Err(ControlError::StaleWindow));
    assert!(seam.next_message(Duration::from_millis(300)).is_none());
}

#[test]
fn a_replaced_process_is_not_closed() {
    let mut seam = Seam::start();
    let pid = std::process::id();
    let window = seam.window(pid);
    seam.become_manager();
    let outcome = closed_by(&seam, window, pid, "a different start time");
    assert_eq!(outcome, Err(ControlError::StaleWindow));
    assert!(seam.next_message(Duration::from_millis(300)).is_none());
}

#[test]
fn an_exited_process_is_not_closed() {
    let mut seam = Seam::start();
    let mut child = sleeper();
    let pid = child.id();
    let instance = instance_of(pid);
    let window = seam.window(pid);
    seam.become_manager();
    child.kill().expect("killed");
    child.wait().expect("reaped");
    assert_eq!(
        closed_by(&seam, window, pid, &instance),
        Err(ControlError::StaleWindow)
    );
    assert!(seam.next_message(Duration::from_millis(300)).is_none());
}

#[test]
fn the_server_grab_covers_the_whole_operation() {
    let seam = Seam::start();
    let pid = std::process::id();
    let window = seam.window(pid);
    let owner = ProcessIdentity::new(pid, instance_of(pid));
    let pid_atom = seam.atom("_NET_WM_PID");
    let display = seam.server.display.clone();
    let (answered, answers) = channel();
    let (other, _) = crate::system::x11::connect(&display).expect("connects");
    let held = OwnedWindow {
        connection: &seam.connection,
        window,
        pid_atom,
        owner: &owner,
    }
    .run(deadline(3_000), || {
        std::thread::spawn(move || {
            other
                .get_input_focus()
                .expect("sent")
                .reply()
                .expect("answered");
            let _ = answered.send(());
        });
        std::thread::sleep(Duration::from_millis(250));
        Ok(answers.try_recv().is_err())
    });
    assert_eq!(held, Ok(true), "another client waited for the grab");
    answers
        .recv_timeout(Duration::from_secs(2))
        .expect("released after the operation");
}

#[test]
fn a_failed_server_grab_runs_nothing() {
    let seam = Seam::start();
    let pid = std::process::id();
    let window = seam.window(pid);
    let owner = ProcessIdentity::new(pid, instance_of(pid));
    let pid_atom = seam.atom("_NET_WM_PID");
    let (broken, _) = crate::system::x11::connect(&seam.server.display).expect("connects");
    unsafe {
        use std::os::fd::AsFd;
        use std::os::fd::AsRawFd;
        libc::shutdown(broken.stream().as_fd().as_raw_fd(), libc::SHUT_RDWR);
    }
    let mut ran = false;
    let outcome = OwnedWindow {
        connection: &broken,
        window,
        pid_atom,
        owner: &owner,
    }
    .run(deadline(3_000), || {
        ran = true;
        Ok(())
    });
    assert!(outcome.is_err());
    assert!(!ran, "nothing runs without the server grab");
}

#[test]
fn the_active_window_of_an_xwayland_display_is_read_on_a_wayland_desktop() {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, PropMode};
    use x11rb::wrapper::ConnectionExt as WrapperExt;
    let seam = Seam::start();
    let window = seam.window(std::process::id());
    seam.connection
        .change_property32(
            PropMode::REPLACE,
            seam.root,
            seam.atom("_NET_ACTIVE_WINDOW"),
            AtomEnum::WINDOW,
            &[window],
        )
        .expect("active window set");
    seam.connection.flush().expect("flushed");
    let wayland = SessionCapabilities::for_test(
        DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
        Some(&seam.server.display),
    );
    assert_eq!(
        activate::active_window_within(&wayland, Duration::from_secs(3)),
        Some(window)
    );
    let no_xwayland = SessionCapabilities::for_test(
        DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
        None,
    );
    assert_eq!(
        activate::active_window_within(&no_xwayland, Duration::from_secs(3)),
        None
    );
}
