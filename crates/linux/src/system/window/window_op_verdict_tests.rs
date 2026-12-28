use super::*;
use crate::tree::Extents;

fn facts(x: i32, y: i32, width: i32, height: i32) -> WindowFacts {
    WindowFacts {
        client: Extents {
            x,
            y,
            width,
            height,
        },
        hidden: false,
        maximized_vertical: false,
        maximized_horizontal: false,
        allowed: Default::default(),
    }
}

fn move_to(x: i32, y: i32) -> WindowWrite {
    WindowWrite::MoveResize {
        x: Some(x),
        y: Some(y),
        width: None,
        height: None,
    }
}

#[test]
fn readback_tolerance_is_two_pixels_at_the_boundary() {
    let requested = WindowWrite::MoveResize {
        x: None,
        y: None,
        width: Some(562),
        height: Some(693),
    };
    assert_eq!(
        judge(&requested, &facts(10, 10, 564, 693), true),
        Verdict::Satisfied
    );
    assert_eq!(
        judge(&requested, &facts(10, 10, 565, 693), true),
        Verdict::Mismatch
    );
}

#[test]
fn a_negative_coordinate_is_compared_as_a_signed_value() {
    assert_eq!(
        judge(&move_to(-40, -10), &facts(-40, -10, 5, 5), true),
        Verdict::Satisfied
    );
    assert_eq!(
        judge(&move_to(-40, -10), &facts(40, 10, 5, 5), true),
        Verdict::Mismatch
    );
}

#[test]
fn maximize_needs_both_atoms() {
    let mut half = facts(0, 0, 1, 1);
    half.maximized_vertical = true;
    assert_eq!(
        judge(&WindowWrite::SetMaximized(true), &half, true),
        Verdict::Mismatch
    );
    half.maximized_horizontal = true;
    assert_eq!(
        judge(&WindowWrite::SetMaximized(true), &half, true),
        Verdict::Satisfied
    );
}

#[test]
fn restore_from_maximized_needs_neither_maximized_atom() {
    let mut window = facts(0, 0, 1, 1);
    window.maximized_horizontal = true;
    assert_eq!(
        judge(&WindowWrite::SetMaximized(false), &window, true),
        Verdict::Mismatch
    );
    window.maximized_horizontal = false;
    assert_eq!(
        judge(&WindowWrite::SetMaximized(false), &window, true),
        Verdict::Satisfied
    );
}

#[test]
fn a_resize_is_judged_by_its_size_alone() {
    let resize = WindowWrite::MoveResize {
        x: None,
        y: None,
        width: Some(804),
        height: Some(599),
    };
    assert_eq!(
        judge(&resize, &facts(440, 201, 804, 599), true),
        Verdict::Satisfied
    );
    assert_eq!(
        judge(&resize, &facts(0, 0, 804, 650), true),
        Verdict::Mismatch
    );
}

#[test]
fn a_write_that_may_have_reached_the_server_is_uncertain_and_the_others_say_what_failed() {
    use crate::system::x11::control::ControlError;
    assert_eq!(
        write_failed(ControlError::SendFailed).disposition,
        DeliverySemantics::uncertain()
    );
    let gone = write_failed(ControlError::BadWindow);
    assert_eq!(gone.code, ErrorCode::WindowNotFound);
    assert_eq!(gone.disposition, DeliverySemantics::not_delivered());
    assert_eq!(gone.details.expect("details")["cause"], "window_destroyed");
    assert_eq!(
        write_failed(ControlError::StaleWindow).code,
        ErrorCode::StaleRef
    );
    assert_eq!(
        write_failed(ControlError::TimedOut).code,
        ErrorCode::Timeout
    );
}

#[test]
fn a_read_that_never_answers_is_unverified_with_a_null_observation() {
    let error = unverified(&move_to(1, 2), None, &[]);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["observed"], Value::Null);
    assert_eq!(details["cause"], "readback_unavailable");
}

#[test]
fn a_native_wayland_refusal_names_the_correlation_and_that_no_join_is_authoritative() {
    for correlation in [HintMatch::None, HintMatch::Hint, HintMatch::Ambiguous] {
        let error = native_wayland(correlation);
        let details = error.details.as_ref().expect("details");
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(details["cause"], "wayland_session");
        assert_eq!(details["correlation"], correlation.as_str());
        assert_eq!(details["reason"], "no_authoritative_join");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}
