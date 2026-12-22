use std::cell::Cell;
use std::path::PathBuf;

use super::*;
use crate::system::display::display_error::DisplayCause;

fn unavailable() -> DesktopTransport {
    DesktopTransport::BusOnly(DisplayCause::NotConfigured)
}

fn wayland() -> DesktopTransport {
    DesktopTransport::Wayland(PathBuf::from("/run/user/1000/wayland-0"))
}

#[test]
fn the_first_source_that_answers_wins_and_none_falls_through() {
    let later = Cell::new(0);
    let found: Option<&str> = first_answer(&[&|| Ok(None), &|| {
        later.set(later.get() + 1);
        Ok(Some("wl_output"))
    }])
    .unwrap();
    assert_eq!(found, Some("wl_output"));
    assert_eq!(later.get(), 1);

    let later = Cell::new(0);
    let found: Option<&str> = first_answer(&[&|| Ok(Some("mutter")), &|| {
        later.set(later.get() + 1);
        Ok(Some("wl_output"))
    }])
    .unwrap();
    assert_eq!(found, Some("mutter"));
    assert_eq!(later.get(), 0);
}

#[test]
fn an_error_from_a_source_stops_the_walk() {
    let later = Cell::new(0);
    let result: Result<Option<&str>, AdapterError> =
        first_answer(&[&|| Err(AdapterError::internal("boom")), &|| {
            later.set(later.get() + 1);
            Ok(None)
        }]);
    assert!(result.is_err());
    assert_eq!(later.get(), 0);
}

#[test]
fn a_wayland_session_reaches_only_its_wayland_sources_with_its_socket() {
    let seen = std::cell::RefCell::new(String::new());
    let x11 = Cell::new(0);
    let chosen: Option<&str> = dispatch(
        &wayland(),
        &|socket| {
            seen.borrow_mut().push_str(&socket.to_string_lossy());
            Ok(Some("wayland"))
        },
        &|_| {
            x11.set(x11.get() + 1);
            Ok(None)
        },
    )
    .unwrap();
    assert_eq!(chosen, Some("wayland"));
    assert_eq!(*seen.borrow(), "/run/user/1000/wayland-0");
    assert_eq!(x11.get(), 0);
}

#[test]
fn an_x11_session_reaches_only_x11_and_an_unavailable_session_reaches_nothing() {
    let wl = Cell::new(0);
    let seen = std::cell::RefCell::new(String::new());
    let chosen: Option<&str> = dispatch(
        &DesktopTransport::X11Native(":0".into()),
        &|_| {
            wl.set(wl.get() + 1);
            Ok(Some("mutter"))
        },
        &|display| {
            seen.borrow_mut().push_str(display);
            Ok(Some("x11"))
        },
    )
    .unwrap();
    assert_eq!(chosen, Some("x11"));
    assert_eq!(wl.get(), 0);
    assert_eq!(*seen.borrow(), ":0");

    let chosen: Option<&str> = dispatch(
        &unavailable(),
        &|_| {
            wl.set(wl.get() + 1);
            Ok(Some("mutter"))
        },
        &|_| {
            wl.set(wl.get() + 1);
            Ok(Some("x11"))
        },
    )
    .unwrap();
    assert_eq!(chosen, None);
    assert_eq!(wl.get(), 0);
}
