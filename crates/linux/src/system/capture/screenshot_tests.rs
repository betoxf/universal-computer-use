use agent_desktop_core::{DeliverySemantics, ErrorCode, ProcessId, WindowState};

use super::*;
use crate::system::capture::{window_plan, window_xid};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::x11::X11Read;
use crate::system::x11::capture::grab::GrabError;
use crate::tree::test_support::helpers::deadline;

fn window() -> WindowInfo {
    WindowInfo {
        id: "w1".to_owned(),
        title: "Editor".to_owned(),
        app: "editor".to_owned(),
        pid: ProcessId::new(4),
        process_instance: Some("instance".to_owned()),
        bounds: None,
        state: WindowState::default(),
    }
}

fn wayland() -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::Wayland("/nonexistent/wayland-0".into()),
        None,
    ))
}

#[test]
fn a_window_on_a_wayland_session_is_unsupported_and_reads_no_display() {
    let caps = wayland();
    let bus = SharedBus::default();
    let error = capture_with(
        &Capturer::new(&caps, &bus),
        &Route::PortalScreenshot,
        ScreenshotTarget::ExactWindow(window()),
        deadline(5_000),
    )
    .expect_err("unsupported");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(
        error
            .message
            .contains("no authoritative join between a toplevel")
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.suggestion.is_some());
}

#[test]
fn the_debug_frame_on_a_wayland_session_is_unsupported_and_reads_no_display() {
    let caps = wayland();
    let bus = SharedBus::default();
    let error = capture_frame_with(
        &Capturer::new(&caps, &bus),
        &Route::PortalScreenshot,
        &window(),
        deadline(5_000),
    )
    .expect_err("unsupported");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
}

#[test]
fn every_refusal_the_capture_can_raise_leaves_the_call_not_delivered() {
    let refusals: Vec<(&str, AdapterError)> = vec![
        (
            "ambiguous",
            window_xid::xid_or_error(X11Read::Ready(NativeCorrelation::Ambiguous(vec![1, 2])))
                .unwrap_err(),
        ),
        (
            "no client",
            window_xid::xid_or_error(X11Read::Ready(NativeCorrelation::Incomplete)).unwrap_err(),
        ),
        (
            "no manager",
            window_xid::xid_or_error(X11Read::NoManager).unwrap_err(),
        ),
        ("stale xid", window_plan::changed()),
        ("covered", window_plan::covered()),
        ("unresolvable", window_xid::settle(None).unwrap_err()),
        (
            "display out of range",
            display::select(&[], &ScreenshotTarget::Screen(4)).unwrap_err(),
        ),
    ]
    .into_iter()
    .chain(
        [
            GrabError::Gone,
            GrabError::OffScreen,
            GrabError::Resource,
            GrabError::Timeout,
        ]
        .into_iter()
        .map(|error| ("grab", window_plan::grab_failure(error, deadline(5_000)))),
    )
    .collect();
    for (name, error) in refusals {
        assert_eq!(
            AdapterError::unsent(error).disposition,
            DeliverySemantics::not_delivered(),
            "{name}"
        );
    }
}

#[test]
fn the_wayland_route_waits_for_a_person_whatever_the_command_deadline_is() {
    for command_ms in [1, 5_000] {
        let command = Deadline::after(command_ms).expect("a deadline");
        let waited = consent_deadline(command)
            .expect("a consent deadline")
            .remaining();
        assert!(
            waited > std::time::Duration::from_millis(CONSENT_BUDGET_MS - 2_000),
            "{command_ms} ms gave {waited:?}"
        );
    }
}

#[test]
fn a_copy_that_made_no_image_and_a_stopped_output_fall_to_the_portal() {
    let image = || ImageBuffer {
        data: vec![],
        format: agent_desktop_core::ImageFormat::Png,
        width: 1,
        height: 1,
        scale_factor: 1.0,
    };
    assert!(
        prefer_copy(Ok(Some(Ok(image()))), false, true)
            .unwrap()
            .is_some()
    );
    assert!(prefer_copy(Ok(None), false, true).unwrap().is_none());
    for failure in [
        CopyFailure::Unsupported("x".into()),
        CopyFailure::failed("x"),
        CopyFailure::Stopped("gone".into()),
        CopyFailure::Failed(AdapterError::new(ErrorCode::Timeout, "half-budget")),
    ] {
        assert!(
            prefer_copy(Ok(Some(Err(failure))), false, true)
                .unwrap()
                .is_none()
        );
    }
    assert!(prefer_copy(Err(AdapterError::new(ErrorCode::Timeout, "t")), false, true).is_err());
    let real_err = prefer_copy(Ok(Some(Err(CopyFailure::failed("bad shm")))), false, false)
        .expect_err("portal-less session surfaces copy failure");
    assert_eq!(real_err.code, ErrorCode::ActionFailed);
    let stopped = prefer_copy(
        Ok(Some(Err(CopyFailure::Stopped("gone".into())))),
        false,
        false,
    )
    .expect_err("portal-less session surfaces stopped output");
    assert_eq!(stopped.code, ErrorCode::ActionFailed);
}

#[test]
fn a_copy_that_spent_the_deadline_ends_the_capture_instead_of_opening_the_portal() {
    let timed_out = CopyFailure::Failed(AdapterError::new(ErrorCode::Timeout, "deadline"));
    let ended = prefer_copy(Ok(Some(Err(timed_out))), true, true).expect_err("timeout is terminal");
    assert_eq!(ended.code, ErrorCode::Timeout);
}
