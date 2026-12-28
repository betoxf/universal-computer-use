use agent_desktop_core::{DeliverySemantics, ErrorCode};

use super::seam_manager::Step;
use super::seam_world::*;
use super::*;
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::states::{ACTIVE, ICONIFIED, MODAL, SHOWING, VISIBLE};

#[test]
fn a_window_already_active_by_both_measures_sends_nothing() {
    run_case(
        "a_window_already_active_by_both_measures_sends_nothing",
        Spec::new(Initial::Client, &[], &[]),
        |outcome| assert_eq!(outcome.expect("quiet"), Activation::Quiet),
    );
}

#[test]
fn an_open_menu_of_the_active_application_is_focus_without_another_request() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.states = vec![SHOWING, VISIBLE];
    spec.menu = true;
    run_case(
        "an_open_menu_of_the_active_application_is_focus_without_another_request",
        spec,
        |outcome| assert_eq!(outcome.expect("quiet"), Activation::Quiet),
    );
}

#[test]
fn an_application_popup_that_reports_active_proves_a_window_the_manager_names() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.states = vec![SHOWING, VISIBLE];
    spec.extra = vec![ScriptedNode::frame("Popup", &[SHOWING, VISIBLE, ACTIVE])];
    run_case(
        "an_application_popup_that_reports_active_proves_a_window_the_manager_names",
        spec,
        |outcome| assert_eq!(outcome.expect("quiet"), Activation::Quiet),
    );
}

#[test]
fn a_granted_request_is_one_write_and_a_success() {
    run_case(
        "a_granted_request_is_one_write_and_a_success",
        Spec::new(Initial::Other, &[Step::Grant], &["activate"]),
        |outcome| assert_eq!(outcome.expect("granted"), Activation::Sent),
    );
}

#[test]
fn a_refused_first_request_is_followed_by_one_more_that_succeeds() {
    run_case(
        "a_refused_first_request_is_followed_by_one_more_that_succeeds",
        Spec::new(
            Initial::Other,
            &[Step::Ignore, Step::Grant],
            &["activate", "activate"],
        ),
        |outcome| assert_eq!(outcome.expect("the second is honoured"), Activation::Sent),
    );
}

#[test]
fn a_request_ignored_twice_ends_in_the_refusal_after_exactly_two_requests() {
    run_case(
        "a_request_ignored_twice_ends_in_the_refusal_after_exactly_two_requests",
        Spec::new(Initial::Other, &[], &["activate", "activate"]),
        |outcome| {
            let error = outcome.expect_err("refused");
            assert_eq!(cause_of(&error), Some("activation_refused"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_twin_that_appears_after_the_first_request_stops_the_resend() {
    run_case(
        "a_twin_that_appears_after_the_first_request_stops_the_resend",
        Spec::new(Initial::Other, &[Step::Twin], &["activate"]),
        |outcome| {
            let error = outcome.expect_err("stopped");
            assert_eq!(cause_of(&error), Some("activation_refused"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_window_on_another_desktop_gets_the_switch_before_the_request() {
    let mut spec = Spec::new(Initial::Other, &[Step::Grant], &["desktop 2", "activate"]);
    spec.desktop = Some(2);
    run_case(
        "a_window_on_another_desktop_gets_the_switch_before_the_request",
        spec,
        |outcome| assert_eq!(outcome.expect("granted after the switch"), Activation::Sent),
    );
}

#[test]
fn a_twin_that_appears_after_the_desktop_switch_stops_before_the_request() {
    let mut spec = Spec::new(Initial::Other, &[Step::TwinOnDesktop], &["desktop 2"]);
    spec.desktop = Some(2);
    run_case(
        "a_twin_that_appears_after_the_desktop_switch_stops_before_the_request",
        spec,
        |outcome| {
            let error = outcome.expect_err("stopped");
            assert_eq!(cause_of(&error), Some("ambiguous_window"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_minimized_window_the_manager_lifts_gets_one_write_and_succeeds() {
    let mut spec = Spec::new(Initial::Other, &[Step::Grant], &["activate"]);
    spec.states = vec![SHOWING, VISIBLE, ACTIVE, ICONIFIED];
    spec.hidden = true;
    run_case(
        "a_minimized_window_the_manager_lifts_gets_one_write_and_succeeds",
        spec,
        |outcome| assert_eq!(outcome.expect("lifted"), Activation::Sent),
    );
}

#[test]
fn a_twin_that_appears_with_the_lift_stops_before_the_activation() {
    let mut spec = Spec::new(Initial::Other, &[Step::GrantTwin], &["activate"]);
    spec.states = vec![SHOWING, VISIBLE, ICONIFIED];
    spec.hidden = true;
    run_case(
        "a_twin_that_appears_with_the_lift_stops_before_the_activation",
        spec,
        |outcome| {
            let error = outcome.expect_err("stopped");
            assert_eq!(cause_of(&error), Some("ambiguous_window"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_minimized_window_the_manager_keeps_hidden_is_not_supported_and_names_the_cause() {
    let mut spec = Spec::new(Initial::Other, &[Step::Ignore], &["activate"]);
    spec.states = vec![SHOWING, VISIBLE, ICONIFIED];
    spec.hidden = true;
    run_case(
        "a_minimized_window_the_manager_keeps_hidden_is_not_supported_and_names_the_cause",
        spec,
        |outcome| {
            let error = outcome.expect_err("still hidden");
            assert_eq!(error.code, ErrorCode::ActionNotSupported);
            assert_eq!(cause_of(&error), Some("window_minimized"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_modal_dialog_of_the_application_is_refused_before_any_write_as_not_delivered() {
    let mut spec = Spec::new(Initial::Other, &[], &[]);
    spec.blocker = true;
    spec.extra = vec![ScriptedNode::frame("About", &[SHOWING, VISIBLE, MODAL])];
    run_case(
        "a_modal_dialog_of_the_application_is_refused_before_any_write_as_not_delivered",
        spec,
        |outcome| {
            let error = outcome.expect_err("blocked");
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            assert!(
                error
                    .details
                    .as_ref()
                    .expect("details")
                    .get("focus_outcome")
                    .is_none()
            );
        },
    );
}

#[test]
fn a_modal_dialog_over_an_already_active_window_is_refused_not_passed_as_quiet() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.blocker = true;
    spec.extra = vec![ScriptedNode::frame("About", &[SHOWING, VISIBLE, MODAL])];
    run_case(
        "a_modal_dialog_over_an_already_active_window_is_refused_not_passed_as_quiet",
        spec,
        |outcome| {
            let error = outcome.expect_err("blocked");
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn a_non_modal_transient_with_a_hidden_modal_husk_of_the_application_is_no_blocker() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.blocker = true;
    spec.extra = vec![
        ScriptedNode::frame("About", &[SHOWING, VISIBLE]),
        ScriptedNode::frame("Husk", &[MODAL]),
    ];
    run_case(
        "a_non_modal_transient_with_a_hidden_modal_husk_of_the_application_is_no_blocker",
        spec,
        |outcome| assert_eq!(outcome.expect("quiet"), Activation::Quiet),
    );
}

#[test]
fn a_showing_modal_frame_that_is_not_the_transient_is_no_blocker() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.blocker = true;
    spec.extra = vec![
        ScriptedNode::frame("About", &[SHOWING, VISIBLE]),
        ScriptedNode::frame("Elsewhere", &[SHOWING, VISIBLE, MODAL]),
    ];
    run_case(
        "a_showing_modal_frame_that_is_not_the_transient_is_no_blocker",
        spec,
        |outcome| assert_eq!(outcome.expect("quiet"), Activation::Quiet),
    );
}

#[test]
fn a_dialog_that_takes_the_focus_after_the_write_is_named_and_the_outcome_uncertain() {
    run_case(
        "a_dialog_that_takes_the_focus_after_the_write_is_named_and_the_outcome_uncertain",
        Spec::new(Initial::Other, &[Step::Dialog], &["activate"]),
        |outcome| {
            let error = outcome.expect_err("blocked");
            assert_eq!(cause_of(&error), Some("blocked_by_modal_dialog"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
            let details = error.details.as_ref().expect("details");
            assert_eq!(details["dialog"], "Save changes?");
            assert_eq!(details["focus_outcome"], "uncertain");
        },
    );
}

#[test]
fn a_frame_that_never_reports_active_after_the_display_agrees_is_not_retried() {
    let mut spec = Spec::new(Initial::Other, &[Step::Grant], &["activate"]);
    spec.states = vec![SHOWING, VISIBLE];
    run_case(
        "a_frame_that_never_reports_active_after_the_display_agrees_is_not_retried",
        spec,
        |outcome| {
            let error = outcome.expect_err("not active");
            assert_eq!(cause_of(&error), Some("frame_not_active"));
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
        },
    );
}

#[test]
fn a_server_that_answers_without_the_managers_stacking_evidence_is_refused_at_once() {
    let mut spec = Spec::new(Initial::Other, &[], &[]);
    spec.stacking_unreadable = true;
    run_case(
        "a_server_that_answers_without_the_managers_stacking_evidence_is_refused_at_once",
        spec,
        |outcome| {
            let error = outcome.expect_err("no stacking evidence");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cause_of(&error), Some("manager_evidence_missing"));
            assert!(!error.is_explicitly_retryable());
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

fn run_wayland(test: &str, spec: Spec, check: impl FnOnce(Result<Activation, AdapterError>)) {
    with_frame(&format!("{PREFIX}{test}"), spec, |scene, _, window| {
        let caps = std::sync::Arc::new(SessionCapabilities::for_test(
            DesktopTransport::Wayland("/nonexistent/wayland-0".into()),
            None,
        ));
        let txn = FocusTxn::new(&scene.bus, window, caps, deadline()).expect("a transaction");
        check(run(&txn, window, deadline()));
    });
}

#[test]
fn a_wayland_window_without_compositor_activation_proof_stays_refused() {
    run_wayland(
        "a_wayland_window_without_compositor_activation_proof_stays_refused",
        Spec::new(Initial::Client, &[], &[]),
        |outcome| {
            let error = outcome.expect_err("no compositor activation proof");
            assert_eq!(cause_of(&error), Some("wayland_session"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn a_wayland_window_that_is_not_the_active_frame_stays_refused() {
    let mut spec = Spec::new(Initial::Other, &[], &[]);
    spec.states = vec![SHOWING, VISIBLE];
    run_wayland(
        "a_wayland_window_that_is_not_the_active_frame_stays_refused",
        spec,
        |outcome| {
            let error = outcome.expect_err("not active");
            assert_eq!(cause_of(&error), Some("wayland_session"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn a_partial_active_frame_scan_does_not_prove_the_target_is_the_only_active_frame() {
    let mut peer = ScriptedNode::frame("Peer", &[SHOWING, VISIBLE]);
    peer.states_fail = true;
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.extra_apps = vec![ScriptedApp {
        name: "peer".to_owned(),
        frames: vec![peer],
    }];
    run_wayland(
        "a_partial_active_frame_scan_does_not_prove_the_target_is_the_only_active_frame",
        spec,
        |outcome| {
            let error = outcome.expect_err("a partial scan is not proof");
            assert_eq!(cause_of(&error), Some("wayland_session"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}

#[test]
fn a_second_active_frame_of_another_application_keeps_the_wayland_refusal() {
    let mut spec = Spec::new(Initial::Client, &[], &[]);
    spec.extra_apps = vec![ScriptedApp {
        name: "peer".to_owned(),
        frames: vec![ScriptedNode::frame("Peer", &[SHOWING, VISIBLE, ACTIVE])],
    }];
    run_wayland(
        "a_second_active_frame_of_another_application_keeps_the_wayland_refusal",
        spec,
        |outcome| {
            let error = outcome.expect_err("two frames claim the focus");
            assert_eq!(cause_of(&error), Some("wayland_session"));
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
    );
}
