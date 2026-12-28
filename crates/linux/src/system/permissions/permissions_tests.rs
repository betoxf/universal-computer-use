use super::*;
use crate::system::bus::bus_fault::BusFault;
use crate::system::bus::bus_fault::Stage;
use crate::system::x11::capture::grab::GrabError;
use crate::tree::test_support::helpers::deadline;
use std::io::ErrorKind;
use std::sync::Arc;
use zbus::Message;

fn method_error(name: &str) -> zbus::Error {
    let call = Message::method_call("/probe", "Probe")
        .and_then(|builder| builder.build(&()))
        .expect("a method call message must build");
    let reply = Message::error(&call.header(), name)
        .and_then(|builder| builder.build(&()))
        .expect("an error reply must build");
    zbus::Error::MethodError(name.try_into().expect("a valid error name"), None, reply)
}

fn io_error(kind: ErrorKind) -> zbus::Error {
    zbus::Error::InputOutput(Arc::new(std::io::Error::from(kind)))
}

fn denied_suggestion(error: zbus::Error, stage: Stage) -> String {
    let fault = BusFault::of(stage, &error).expect("the error must classify as a bus fault");
    let report = report_from_probe(Err(fault.into_error(&error)), CaptureAvailability::Unknown)
        .expect("an unreachable bus must still produce a report");
    assert!(report.accessibility_denied());
    report
        .accessibility_suggestion()
        .expect("a denied state carries its suggestion")
        .to_string()
}

#[test]
fn a_reachable_registry_reports_granted() {
    let report = report_from_probe(Ok(()), CaptureAvailability::Unknown)
        .expect("a granted probe is a report");
    assert!(report.accessibility_granted());
    assert_eq!(report.automation, PermissionState::NotRequired);
    assert_eq!(report.screen_recording, PermissionState::Unknown);
}

#[test]
fn a_missing_accessibility_socket_reports_denied_with_the_restart_step() {
    let suggestion = denied_suggestion(io_error(ErrorKind::NotFound), Stage::AccessibilityBus);
    assert!(suggestion.contains("systemctl --user restart at-spi-dbus-bus.service"));
    assert!(suggestion.contains("log out"));
    assert!(!suggestion.contains("gsettings"));
}

#[test]
fn a_missing_session_bus_reports_denied_with_the_desktop_session_step() {
    let suggestion = denied_suggestion(io_error(ErrorKind::NotFound), Stage::SessionBus);
    assert!(suggestion.contains("session bus"));
    assert!(!suggestion.contains("systemctl"));
}

#[test]
fn an_absent_service_reports_denied_with_the_install_step() {
    for name in [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
    ] {
        let suggestion = denied_suggestion(method_error(name), Stage::SessionBus);
        assert!(suggestion.contains("Install the at-spi2-core package"));
        assert!(suggestion.contains("--talk-name=org.a11y.Bus"));
    }
}

#[test]
fn a_failed_launcher_spawn_reports_denied_with_the_launch_error_step() {
    let suggestion = denied_suggestion(
        method_error("org.freedesktop.DBus.Error.Spawn.ExecFailed"),
        Stage::SessionBus,
    );
    assert!(suggestion.contains("installed but its bus launcher could not start"));
    assert!(suggestion.contains("systemctl --user status at-spi-dbus-bus.service"));
}

#[test]
fn a_bus_timeout_stays_an_error_rather_than_a_denied_report() {
    let timeout = AdapterError::timeout("The accessibility bus did not answer in time");
    let error = report_from_probe(Err(timeout), CaptureAvailability::Unknown)
        .expect_err("a timeout teaches nothing");
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn the_bus_error_carries_explicit_non_retryable_evidence() {
    let source = io_error(ErrorKind::NotFound);
    let error = BusFault::SocketGone.into_error(&source);
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(!error.permits_retry_by_default());
}

fn display_down() -> AdapterError {
    AdapterError::new(ErrorCode::PlatformNotSupported, "no display")
}

fn unreachable_caps() -> SessionCapabilities {
    SessionCapabilities::for_test(
        crate::system::display::session_capabilities::DesktopTransport::X11Native(
            "127.0.0.1:59".to_owned(),
        ),
        None,
    )
}

fn screen_recording_of(probed: Option<Result<bool, GrabError>>) -> PermissionState {
    report_from_probe(Ok(()), capture_availability(probed))
        .expect("a granted probe is a report")
        .screen_recording
}

#[test]
fn an_x11_display_that_answers_needs_no_screen_recording_permission() {
    assert_eq!(
        screen_recording_of(Some(Ok(false))),
        PermissionState::NotRequired
    );
    assert_eq!(
        screen_recording_of(Some(Ok(true))),
        PermissionState::NotRequired
    );
}

#[test]
fn wayland_and_a_missing_display_are_never_asked_and_read_unknown() {
    let caps = unreachable_caps();
    let grabber = DisplayGrabber::new(&caps);
    for route in [Ok(Route::PortalScreenshot), Err(display_down())] {
        let probed = probe_capture(&route, &grabber, deadline(1_000));
        assert!(probed.is_none());
        assert_eq!(screen_recording_of(probed), PermissionState::Unknown);
    }
}

#[test]
fn a_display_that_does_not_answer_is_unknown() {
    let caps = unreachable_caps();
    let grabber = DisplayGrabber::new(&caps);
    let probed = probe_capture(&Ok(Route::X11(":0".into())), &grabber, deadline(1_000));
    assert!(matches!(probed, Some(Err(_))));
    assert_eq!(screen_recording_of(probed), PermissionState::Unknown);
}

#[test]
fn a_failed_capture_probe_never_produces_denied() {
    let failures: [fn() -> GrabError; 4] = [
        || GrabError::Timeout,
        || GrabError::Gone,
        || GrabError::Resource,
        || GrabError::Fault(crate::system::x11::MonitorFault::Denied("refused".into())),
    ];
    for failure in failures {
        let state = screen_recording_of(Some(Err(failure())));
        assert!(!matches!(state, PermissionState::Denied { .. }));
    }
}

#[test]
fn an_unanswering_display_leaves_the_accessibility_result_as_the_bus_probe_found_it() {
    let capture = capture_availability(Some(Err(GrabError::Timeout)));
    let unreachable = AdapterError::new(ErrorCode::PlatformNotSupported, "bus gone");
    let report = report_from_probe(Err(unreachable), capture).expect("a denied report");
    assert!(report.accessibility_denied());
    assert_eq!(report.screen_recording, PermissionState::Unknown);
}
