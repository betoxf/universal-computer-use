use agent_desktop_core::{DeliverySemantics, ErrorCode};

use super::*;
use crate::system::x11::control::ControlError;

const CLIENT: u32 = 0x0040_0003;
const OTHER: u32 = 0x0060_0001;

fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

fn poll(active: Option<u32>) -> Poll {
    Poll {
        active,
        client: CLIENT,
        done: false,
        looked: false,
        deadline_expired: false,
        frame_deadline_expired: false,
    }
}

#[test]
fn a_done_window_ends_the_wait_and_an_unfinished_one_holds_until_a_deadline() {
    assert_eq!(
        wait_step(&Poll {
            done: true,
            ..poll(Some(CLIENT))
        }),
        Wait::Done
    );
    assert_eq!(
        wait_step(&poll(Some(OTHER))),
        Wait::Hold { frame_phase: false }
    );
    assert_eq!(
        wait_step(&poll(Some(CLIENT))),
        Wait::Hold { frame_phase: true }
    );
}

#[test]
fn an_ignored_request_is_resent_after_the_first_look_not_after_the_whole_grace() {
    assert_eq!(
        wait_step(&Poll {
            looked: true,
            ..poll(Some(OTHER))
        }),
        Wait::TimedOut
    );
    assert_eq!(
        wait_step(&Poll {
            looked: true,
            ..poll(None)
        }),
        Wait::TimedOut
    );
}

#[test]
fn a_manager_that_never_names_the_window_is_not_waited_for_past_the_first_grace() {
    assert_eq!(
        wait_step(&Poll {
            deadline_expired: true,
            ..poll(Some(OTHER))
        }),
        Wait::TimedOut
    );
}

#[test]
fn a_display_that_names_the_window_is_waited_on_for_the_whole_frame_grace() {
    let waiting = Poll {
        deadline_expired: true,
        looked: true,
        ..poll(Some(CLIENT))
    };
    assert_eq!(wait_step(&waiting), Wait::Hold { frame_phase: true });
    let spent = Poll {
        frame_deadline_expired: true,
        ..waiting
    };
    assert_eq!(wait_step(&spent), Wait::TimedOut);
}

#[test]
fn a_wait_that_fails_names_a_modal_first_then_an_overview_then_its_own_cause() {
    let modal = failed_wait(Cause::ActivationRefused, Some("Save changes?".into()), true);
    assert_eq!(cause_of(&modal), Some("blocked_by_modal_dialog"));
    assert_eq!(
        modal.details.as_ref().expect("details")["focus_outcome"],
        "uncertain"
    );
    let overview = failed_wait(Cause::ActivationNotGranted, None, true);
    assert_eq!(cause_of(&overview), Some("overview_open"));
    assert!(
        overview
            .suggestion
            .as_deref()
            .is_some_and(|text| text.contains("Escape"))
    );
    let own = failed_wait(Cause::ActivationNotGranted, None, false);
    assert_eq!(cause_of(&own), Some("activation_not_granted"));
    for error in [modal, overview, own] {
        assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    }
}

#[test]
fn a_request_that_cannot_be_sent_is_uncertain_only_when_the_send_itself_failed() {
    let failed = send_failure(ControlError::SendFailed);
    assert_eq!(cause_of(&failed), Some("activation_not_sent"));
    assert_eq!(failed.disposition, DeliverySemantics::uncertain());
    let other = send_failure(ControlError::TimedOut);
    assert_eq!(other.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        send_failure(ControlError::StaleWindow).code,
        ErrorCode::StaleRef
    );
}

#[test]
fn only_the_two_ignored_causes_are_resent_and_a_later_error_keeps_the_prior_delivery() {
    for cause in [Cause::ActivationNotGranted, Cause::ActivationRefused] {
        assert!(was_ignored(&refusal(cause)));
    }
    for cause in [
        Cause::FrameNotActive,
        Cause::OverviewOpen,
        Cause::ActivationNotSent,
    ] {
        assert!(!was_ignored(&refusal(cause)));
    }
    let error = refusal(Cause::WindowHidden);
    assert_eq!(
        stamped(error.clone(), DeliverySemantics::not_delivered()).disposition,
        DeliverySemantics::not_delivered()
    );
    assert_eq!(
        stamped(error, DeliverySemantics::uncertain()).disposition,
        DeliverySemantics::uncertain()
    );
}
