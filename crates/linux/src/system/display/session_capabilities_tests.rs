use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use agent_desktop_core::{Deadline, ErrorCode};

use super::*;
use crate::system::display::session_route::{Intent, Refusal, Route, route_for};
use crate::system::display::session_services::{Facts, ServiceFact};

fn scope(vars: &[(&str, &str)]) -> EndpointScope {
    let owned: Vec<(String, String)> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    EndpointScope::from_vars(&|name| {
        owned
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| OsString::from(value))
    })
}

fn runtime_scope(wayland: Option<&str>, display: Option<&str>) -> EndpointScope {
    let mut vars = vec![("XDG_RUNTIME_DIR", "/run/user/1000")];
    if let Some(name) = wayland {
        vars.push(("WAYLAND_DISPLAY", name));
    }
    if let Some(name) = display {
        vars.push(("DISPLAY", name));
    }
    scope(&vars)
}

struct Fixed {
    wayland: Reach,
    x11: Reach,
    sockets: RefCell<Vec<PathBuf>>,
}

fn fixed(wayland: Reach, x11: Reach) -> Fixed {
    Fixed {
        wayland,
        x11,
        sockets: RefCell::new(Vec::new()),
    }
}

impl Fixed {
    fn answer(&self, endpoint: Endpoint<'_>) -> Reach {
        match endpoint {
            Endpoint::Wayland(socket) => {
                self.sockets.borrow_mut().push(socket.to_path_buf());
                self.wayland
            }
            Endpoint::X11(_) => self.x11,
        }
    }
}

fn classified(scope: &EndpointScope, probe: &Fixed) -> DesktopTransport {
    classify(scope, &|endpoint| probe.answer(endpoint))
}

fn bus_only_cause(desktop: DesktopTransport) -> DisplayCause {
    match desktop {
        DesktopTransport::BusOnly(cause) => cause,
        other => panic!("expected a bus-only session, got {other:?}"),
    }
}

fn detail_of(cause: &DisplayCause) -> &str {
    match cause {
        DisplayCause::Missing { address } => address,
        DisplayCause::Refused { detail } => detail,
        _ => "",
    }
}

#[test]
fn an_empty_variable_counts_as_unset() {
    let scope = scope(&[
        ("WAYLAND_DISPLAY", ""),
        ("DISPLAY", ""),
        ("XDG_RUNTIME_DIR", ""),
    ]);
    assert_eq!(scope.wayland_name(), None);
    assert_eq!(scope.display(), None);
}

#[test]
fn a_reachable_wayland_socket_wins_over_a_working_display() {
    let desktop = classified(
        &runtime_scope(Some("wayland-0"), Some(":0")),
        &fixed(Reach::Connected, Reach::Connected),
    );
    assert_eq!(
        desktop,
        DesktopTransport::Wayland(PathBuf::from("/run/user/1000/wayland-0"))
    );
}

#[test]
fn a_stale_wayland_socket_falls_through_to_a_working_display() {
    for stale in [Reach::Missing, Reach::Refused] {
        let desktop = classified(
            &runtime_scope(Some("wayland-9"), Some(":0")),
            &fixed(stale, Reach::Connected),
        );
        assert_eq!(desktop, DesktopTransport::X11Native(":0".to_owned()));
    }
}

#[test]
fn the_wayland_socket_is_resolved_under_the_runtime_dir_unless_absolute() {
    let relative = fixed(Reach::Connected, Reach::Missing);
    classified(&runtime_scope(Some("wayland-0"), None), &relative);
    assert_eq!(
        relative.sockets.borrow().as_slice(),
        [PathBuf::from("/run/user/1000/wayland-0")]
    );
    let absolute = fixed(Reach::Connected, Reach::Missing);
    classified(&runtime_scope(Some("/tmp/wl"), None), &absolute);
    assert_eq!(
        absolute.sockets.borrow().as_slice(),
        [PathBuf::from("/tmp/wl")]
    );
}

#[test]
fn a_relative_wayland_name_without_a_runtime_dir_is_missing() {
    let bare = scope(&[("WAYLAND_DISPLAY", "wayland-0")]);
    let cause = bus_only_cause(classified(&bare, &fixed(Reach::Connected, Reach::Missing)));
    assert!(matches!(cause, DisplayCause::Missing { .. }), "{cause:?}");
}

#[test]
fn a_missing_socket_and_a_refused_one_are_told_apart() {
    let missing = bus_only_cause(classified(
        &runtime_scope(Some("wayland-9"), None),
        &fixed(Reach::Missing, Reach::Missing),
    ));
    assert!(
        matches!(missing, DisplayCause::Missing { .. }),
        "{missing:?}"
    );
    assert!(detail_of(&missing).contains("WAYLAND_DISPLAY=wayland-9"));
    let refused = bus_only_cause(classified(
        &runtime_scope(None, Some(":4")),
        &fixed(Reach::Missing, Reach::Refused),
    ));
    assert!(
        matches!(refused, DisplayCause::Refused { .. }),
        "{refused:?}"
    );
    assert!(detail_of(&refused).contains("DISPLAY=:4"));
}

#[test]
fn both_failing_reports_both_and_a_refusal_outranks_a_missing_socket() {
    let cause = bus_only_cause(classified(
        &runtime_scope(Some("wayland-9"), Some(":4")),
        &fixed(Reach::Missing, Reach::Refused),
    ));
    assert!(matches!(cause, DisplayCause::Refused { .. }), "{cause:?}");
    assert!(detail_of(&cause).contains("WAYLAND_DISPLAY=wayland-9"));
    assert!(detail_of(&cause).contains("DISPLAY=:4"));
}

#[test]
fn a_display_written_with_the_unix_transport_prefix_is_handed_on_without_it() {
    let prefixed = classified(
        &runtime_scope(None, Some("unix:1.0")),
        &fixed(Reach::Missing, Reach::Connected),
    );
    assert_eq!(prefixed, DesktopTransport::X11Native(":1.0".to_owned()));
    let plain = classified(
        &runtime_scope(None, Some(":2")),
        &fixed(Reach::Missing, Reach::Connected),
    );
    assert_eq!(plain, DesktopTransport::X11Native(":2".to_owned()));
    assert_eq!(canonical_display("unixhost:0"), "unixhost:0");
}

#[test]
fn a_responsive_bus_with_no_display_variables_is_bus_only_and_refuses_every_intent() {
    let bus_only = scope(&[
        ("AT_SPI_BUS_ADDRESS", "unix:path=/run/user/1000/at-spi/bus"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
    ]);
    let caps = SessionCapabilities::build(bus_only, &|_| Reach::Connected);
    assert_eq!(
        caps.desktop(),
        &DesktopTransport::BusOnly(DisplayCause::NotConfigured)
    );
    for fact in [
        ServiceFact::Present,
        ServiceFact::Absent,
        ServiceFact::Unread,
    ] {
        for intent in Intent::ALL {
            assert_eq!(
                route_for(&caps, &Facts::filled(fact), intent),
                Route::Unavailable(Refusal::NoDisplay(DisplayCause::NotConfigured)),
                "{intent:?} with {fact:?}"
            );
        }
    }
}

#[test]
fn a_socket_file_with_no_listener_is_a_refused_cause() {
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-caps-refused").into_path();
    let socket = dir.join("wayland-stale");
    drop(std::os::unix::net::UnixListener::bind(&socket).expect("bind"));
    let stale = scope(&[("WAYLAND_DISPLAY", socket.to_str().expect("utf8 path"))]);
    let caps = SessionCapabilities::build(stale, &socket_reach);
    std::fs::remove_dir_all(&dir).expect("cleanup");
    let cause = bus_only_cause(caps.desktop().clone());
    assert!(matches!(cause, DisplayCause::Refused { .. }), "{cause:?}");
}

#[test]
fn changing_display_between_calls_starts_a_new_epoch() {
    let memo = Memo(std::sync::Mutex::new(None));
    let probe = fixed(Reach::Missing, Reach::Connected);
    let reach = |endpoint: Endpoint<'_>| probe.answer(endpoint);
    let first = memo.resolve(runtime_scope(None, Some(":1")), &reach);
    let same = memo.resolve(runtime_scope(None, Some(":1")), &reach);
    let moved = memo.resolve(runtime_scope(None, Some(":2")), &reach);
    assert!(Arc::ptr_eq(&first, &same));
    assert!(!Arc::ptr_eq(&first, &moved));
    assert_eq!(
        moved.desktop(),
        &DesktopTransport::X11Native(":2".to_owned())
    );
}

#[test]
fn a_new_epoch_does_not_inherit_settled_facts() {
    let memo = Memo(std::sync::Mutex::new(None));
    let reach = |_: Endpoint<'_>| Reach::Connected;
    let first = memo.resolve(runtime_scope(None, Some(":1")), &reach);
    first
        .services
        .read_of(&Service::ALL, &|_| ServiceFact::Present);
    let moved = memo.resolve(runtime_scope(None, Some(":2")), &reach);
    assert_eq!(
        moved
            .services
            .read_of(&Service::ALL, &|_| ServiceFact::Absent),
        Facts::filled(ServiceFact::Absent)
    );
}

#[test]
fn a_wayland_desktop_with_display_set_reports_xwayland_and_stays_wayland() {
    let caps =
        SessionCapabilities::build(runtime_scope(Some("wayland-0"), Some("unix:1")), &|_| {
            Reach::Connected
        });
    assert!(matches!(caps.desktop(), DesktopTransport::Wayland(_)));
    assert_eq!(caps.xwayland(), Some(":1"));
    assert_eq!(caps.x11_control(), Some(":1"));
    let bare = SessionCapabilities::build(runtime_scope(Some("wayland-0"), None), &|_| {
        Reach::Connected
    });
    assert_eq!(bare.xwayland(), None);
    assert_eq!(bare.x11_control(), None);
}

#[test]
fn require_x11_on_a_bus_only_session_gives_the_discovery_cause_without_a_handshake() {
    let caps =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let error = caps
        .require_x11(Deadline::after(200).expect("deadline"))
        .expect_err("no display");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert_eq!(
        error.details.expect("details")["display_unavailable"],
        "not_configured"
    );
}

#[test]
fn require_x11_on_wayland_without_xwayland_is_the_wayland_session_refusal() {
    let error =
        SessionCapabilities::for_test(DesktopTransport::Wayland(PathBuf::from("/wl")), None)
            .require_x11(Deadline::after(200).expect("deadline"))
            .expect_err("no X endpoint");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.details.expect("details")["cause"], "wayland_session");
}

#[test]
fn a_settled_x11_answer_is_reused_without_a_new_handshake() {
    let deadline = Deadline::after(200).expect("deadline");
    let answered = SessionCapabilities::for_test(DesktopTransport::X11Native(":9999".into()), None);
    answered
        .x11_answer
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(answered.require_x11(deadline).expect("answered"), ":9999");
}

static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn denied_then_allowed(_: &str) -> Result<(), MonitorFault> {
    if PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
        Err(MonitorFault::Denied("no cookie".into()))
    } else {
        Ok(())
    }
}

#[test]
fn an_auth_refusal_is_asked_again_so_a_fixed_cookie_is_seen() {
    let deadline = Deadline::after(2_000).expect("deadline");
    let caps = SessionCapabilities::for_test(DesktopTransport::X11Native(":9999".into()), None);
    let error = caps
        .answer_x11_with(":9999", deadline, denied_then_allowed)
        .expect_err("auth refused");
    assert_eq!(
        error.details.expect("details")["display_unavailable"],
        "auth_refused"
    );
    caps.answer_x11_with(":9999", deadline, denied_then_allowed)
        .expect("a later answer is read, not the first refusal");
}

#[test]
fn a_refused_classification_is_not_kept_for_the_epoch() {
    let memo = Memo(std::sync::Mutex::new(None));
    let refused = |_: Endpoint<'_>| Reach::Refused;
    let first = memo.resolve(runtime_scope(None, Some(":1")), &refused);
    let second = memo.resolve(runtime_scope(None, Some(":1")), &refused);
    assert!(matches!(
        first.desktop(),
        DesktopTransport::BusOnly(DisplayCause::Refused { .. })
    ));
    assert!(!Arc::ptr_eq(&first, &second));
}

#[test]
fn xauthority_is_part_of_the_epoch() {
    let with = |cookie: &str| {
        scope(&[
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("DISPLAY", ":1"),
            ("XAUTHORITY", cookie),
        ])
    };
    assert_ne!(with("/a"), with("/b"));
    assert_eq!(with("/a"), with("/a"));
}

#[test]
fn a_socket_file_touched_in_place_is_a_new_epoch() {
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-caps-ctime").into_path();
    let socket = dir.join("wayland-ctime");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
    let vars = [("WAYLAND_DISPLAY", socket.to_str().expect("utf8 path"))];
    let before = scope(&vars);
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))
        .expect("chmod");
    let after = scope(&vars);
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert_ne!(before, after);
}

#[test]
fn a_plain_current_and_every_route_open_no_connection_to_a_live_endpoint() {
    let dir =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-caps-quiet").into_path();
    let socket = dir.join("wayland-quiet");
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let live = scope(&[("WAYLAND_DISPLAY", socket.to_str().expect("utf8 path"))]);
    let memo = Memo(std::sync::Mutex::new(None));
    let started = std::time::Instant::now();
    let caps = memo.resolve(live, &socket_reach);
    for intent in Intent::ALL {
        route_for(&caps, &Facts::UNREAD, intent);
    }
    let elapsed = started.elapsed();
    let accepted = listener.accept();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "{elapsed:?}"
    );
    assert!(
        matches!(&accepted, Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "a connection reached the endpoint: {accepted:?}"
    );
}
