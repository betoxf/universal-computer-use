use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy};

use super::super::Request;
use super::super::refusal::Standing;
use super::{FanOut, Plan, Reading, Settled, plan};
use crate::system::menu::menu_surface::NestedDialogs;
use crate::system::process::liveness::Liveness;
use crate::system::x11::X11Read;
use crate::system::x11::control::ControlError;
use crate::system::x11::protocol::Toplevel;
use crate::system::x11::protocol::WindowKind;

pub(super) fn request() -> Request<'static> {
    Request {
        name: "Text Editor",
        pid: 42,
        instance: None,
        force: false,
        policy: InteractionPolicy::headless(),
    }
}

pub(super) fn window(id: u32) -> Toplevel {
    Toplevel {
        id,
        title: String::new(),
        kind: WindowKind::Normal,
        transient: false,
    }
}

pub(super) fn dialog(id: u32) -> Toplevel {
    Toplevel {
        id,
        title: format!("dialog {id}"),
        kind: WindowKind::Dialog,
        transient: true,
    }
}

pub(super) fn timeout() -> AdapterError {
    AdapterError::timeout("Operation exceeded its deadline")
}

pub(super) fn nested(titles: &[&str], complete: bool) -> NestedDialogs {
    NestedDialogs {
        titles: titles.iter().map(|title| (*title).to_owned()).collect(),
        complete,
    }
}

pub(super) fn standing(windows: Vec<Toplevel>, nested: Option<NestedDialogs>) -> Standing {
    Standing { windows, nested }
}

pub(super) fn clean(windows: Vec<Toplevel>) -> Standing {
    standing(windows, Some(nested(&[], true)))
}

struct Scene {
    route: X11Read<Vec<Toplevel>>,
    liveness: Liveness,
    wayland: bool,
    budget_spent: bool,
    policy: InteractionPolicy,
}

impl Scene {
    fn new(route: X11Read<Vec<Toplevel>>) -> Self {
        Self {
            route,
            liveness: Liveness::Alive,
            wayland: false,
            budget_spent: false,
            policy: InteractionPolicy::headless(),
        }
    }

    fn plan(self) -> Plan {
        let request = Request {
            policy: self.policy,
            ..request()
        };
        plan(Reading {
            route: self.route,
            liveness: self.liveness,
            wayland: self.wayland,
            budget_spent: self.budget_spent,
            request: &request,
            timeout: timeout(),
        })
    }
}

fn refused(plan: Plan) -> (AdapterError, bool) {
    match plan {
        Plan::Refuse(error) => (error, false),
        Plan::RefuseUnlessGone(error) => (error, true),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn live_windows_proceed_and_a_gone_process_is_benign() {
    let windows = vec![window(1), window(2)];
    match Scene::new(X11Read::Ready(windows.clone())).plan() {
        Plan::Proceed(found) => assert_eq!(found, windows),
        other => panic!("{other:?}"),
    }
    let mut gone = Scene::new(X11Read::Ready(vec![window(1)]));
    gone.liveness = Liveness::Gone;
    assert!(matches!(gone.plan(), Plan::Gone));
}

#[test]
fn a_stopped_process_is_unresponsive_and_nothing_is_sent() {
    let mut scene = Scene::new(X11Read::Ready(vec![window(1)]));
    scene.liveness = Liveness::Stopped;
    let (error, check_gone) = refused(scene.plan());
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert!(!check_gone);
}

#[test]
fn no_route_is_not_supported_and_not_delivered_unless_the_process_left() {
    for route in [X11Read::NotX11, X11Read::NoManager] {
        let (error, check_gone) = refused(Scene::new(route).plan());
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(check_gone);
    }
}

#[test]
fn an_unreachable_display_is_action_failed_and_a_spent_budget_is_a_timeout() {
    let (error, check_gone) = refused(Scene::new(X11Read::Unavailable).plan());
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(check_gone);
    let mut spent = Scene::new(X11Read::Unavailable);
    spent.budget_spent = true;
    let (error, check_gone) = refused(spent.plan());
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(!check_gone);
}

#[test]
fn a_windowless_live_process_is_refused_with_the_resident_suggestion() {
    let (error, check_gone) = refused(Scene::new(X11Read::Ready(Vec::new())).plan());
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.suggestion.expect("suggestion").contains("--force"));
    assert!(check_gone);
}

#[test]
fn wayland_refusals_keep_the_wayland_cause() {
    for route in [
        X11Read::Ready(Vec::new()),
        X11Read::NotX11,
        X11Read::NoManager,
    ] {
        let mut scene = Scene::new(route);
        scene.wayland = true;
        let (error, check_gone) = refused(scene.plan());
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        let details = error.details.expect("details");
        assert_eq!(details["cause"], "wayland_session");
        assert_eq!(details["correlation"], "none");
        assert_eq!(details["reason"], "no_authoritative_join");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(check_gone);
    }
}

#[test]
fn a_headless_graceful_close_on_wayland_with_xwayland_windows_fails_closed() {
    let mut scene = Scene::new(X11Read::Ready(vec![window(1)]));
    scene.wayland = true;
    let (error, check_gone) = refused(scene.plan());
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(!check_gone);
}

#[test]
fn a_headed_graceful_close_on_wayland_with_xwayland_windows_proceeds() {
    let mut scene = Scene::new(X11Read::Ready(vec![window(1)]));
    scene.wayland = true;
    scene.policy = InteractionPolicy::headed();
    assert!(matches!(scene.plan(), Plan::Proceed(_)));
}

#[test]
fn every_window_gets_a_request_and_the_fan_out_succeeds() {
    let mut fan = FanOut::new();
    for _ in 0..3 {
        assert!(fan.record(Ok(()), &request(), timeout()).is_none());
    }
    assert!(matches!(fan.finish(&request()), Settled::Sent));
}

#[test]
fn one_failing_send_or_a_vanished_window_does_not_stop_the_others() {
    for failure in [ControlError::SendFailed, ControlError::BadWindow] {
        let mut fan = FanOut::new();
        assert!(fan.record(Err(failure), &request(), timeout()).is_none());
        assert!(fan.record(Ok(()), &request(), timeout()).is_none());
        assert!(matches!(fan.finish(&request()), Settled::Sent));
    }
}

#[test]
fn only_vanished_windows_leave_a_windowless_refusal_that_a_gone_process_clears() {
    let mut fan = FanOut::new();
    fan.record(Err(ControlError::BadWindow), &request(), timeout());
    match fan.finish(&request()) {
        Settled::Failed { error, check_gone } => {
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            assert!(check_gone);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn unconfirmed_close_sends_are_uncertain_and_never_cleared_by_an_exit() {
    let mut fan = FanOut::new();
    for _ in 0..2 {
        fan.record(Err(ControlError::SendFailed), &request(), timeout());
    }
    match fan.finish(&request()) {
        Settled::Failed { error, check_gone } => {
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            assert!(!check_gone);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn unconfirmed_sends_stay_uncertain_when_the_fan_out_runs_out_of_budget() {
    let mut fan = FanOut::new();
    fan.record(Err(ControlError::SendFailed), &request(), timeout());
    match fan.out_of_budget(timeout()) {
        Settled::Failed { error, check_gone } => {
            assert_eq!(error.code, ErrorCode::Timeout);
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            assert!(!check_gone);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_deadline_before_the_first_send_is_a_timeout_that_was_not_delivered() {
    match FanOut::new().out_of_budget(timeout()) {
        Settled::Failed { error, .. } => {
            assert_eq!(error.code, ErrorCode::Timeout);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_deadline_in_the_middle_of_the_fan_out_keeps_the_delivered_requests() {
    let mut fan = FanOut::new();
    fan.record(Ok(()), &request(), timeout());
    assert!(matches!(fan.out_of_budget(timeout()), Settled::Sent));
}

#[test]
fn a_stale_window_stops_the_fan_out_and_keeps_what_was_delivered_before_it() {
    for sent_first in [false, true] {
        let mut fan = FanOut::new();
        if sent_first {
            fan.record(Ok(()), &request(), timeout());
        }
        let error = fan
            .record(Err(ControlError::StaleWindow), &request(), timeout())
            .expect("the owner changed");
        assert_eq!(error.code, ErrorCode::StaleRef);
        assert_eq!(
            error.disposition,
            if sent_first {
                DeliverySemantics::delivered_unverified()
            } else {
                DeliverySemantics::not_delivered()
            }
        );
    }
}
