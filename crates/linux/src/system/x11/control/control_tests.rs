use agent_desktop_core::Deadline;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::X11Read;
use crate::system::display::session_capabilities::{
    DesktopTransport, DisplayCause, SessionCapabilities,
};
use crate::system::x11::protocol::route;

fn deadline(ms: u64) -> Deadline {
    Deadline::after(ms).expect("a deadline builds")
}

fn x11() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::X11Native(":99".to_owned()), None)
}

fn wayland(xwayland: Option<&str>) -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::Wayland("/run/w".into()), xwayland)
}

#[test]
fn the_read_gets_the_display_of_the_session() {
    let seen = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&seen);
    route(&x11(), deadline(2_000), move |display| {
        *sink.lock().expect("the lock is not poisoned") = display;
        X11Read::Ready(())
    });
    assert_eq!(*seen.lock().expect("the lock is not poisoned"), ":99");
}

#[test]
fn a_wayland_session_is_not_x11_and_opens_no_connection() {
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let read = route(&wayland(None), deadline(2_000), move |_| {
        flag.store(true, Ordering::SeqCst);
        X11Read::Ready(())
    });
    assert_eq!(read, X11Read::NotX11);
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn a_session_with_no_display_is_unavailable_and_opens_no_connection() {
    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let gone =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let read = route(&gone, deadline(2_000), move |_| {
        flag.store(true, Ordering::SeqCst);
        X11Read::Ready(())
    });
    assert_eq!(read, X11Read::Unavailable);
    assert!(!ran.load(Ordering::SeqCst));
}

#[test]
fn a_wayland_session_with_an_xwayland_display_reads_it() {
    let read = route(&wayland(Some(":7")), deadline(2_000), X11Read::Ready);
    assert_eq!(read, X11Read::Ready(":7".to_owned()));
}

#[test]
fn a_wayland_session_whose_xwayland_does_not_answer_is_not_x11() {
    let read = route(&wayland(Some(":7")), deadline(2_000), |_| -> X11Read<u32> {
        X11Read::Unavailable
    });
    assert_eq!(read, X11Read::NotX11);
}
