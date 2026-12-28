use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};

use super::plan::{GrabReply, Next, Preparation, Seen, grab_verdict};
use super::{Prepared, Settle, after_focus, refused, settle_after};
use crate::actions::write::mutation::Fault;

const FAULTS: [Fault; 9] = [
    Fault::AppGone,
    Fault::ObjectUnknown,
    Fault::InterfaceMissing,
    Fault::Unsupported,
    Fault::NoSuchAction,
    Fault::InvalidArgs,
    Fault::AccessDenied,
    Fault::TimedOut,
    Fault::Uncertain,
];

fn every_grab_reply() -> Vec<GrabReply> {
    let errors = FAULTS
        .into_iter()
        .flat_map(|fault| [Some((fault, true)), Some((fault, false))]);
    std::iter::once(None).chain(errors).collect()
}

#[derive(Debug, Clone, Copy)]
struct Case {
    focused_first: bool,
    grab: GrabReply,
    settles_after_grab: bool,
    editable: bool,
    click_allowed: bool,
    settles_after_click: bool,
}

fn every_case() -> Vec<Case> {
    let flags = [false, true];
    let mut cases = Vec::new();
    for focused_first in flags {
        for grab in every_grab_reply() {
            for settles_after_grab in flags {
                for editable in flags {
                    for click_allowed in flags {
                        for settles_after_click in flags {
                            cases.push(Case {
                                focused_first,
                                grab,
                                settles_after_grab,
                                editable,
                                click_allowed,
                                settles_after_click,
                            });
                        }
                    }
                }
            }
        }
    }
    cases
}

fn policy_refusal() -> AdapterError {
    AdapterError::new(ErrorCode::PolicyDenied, "the click is not allowed")
        .with_disposition(DeliverySemantics::not_delivered())
}

/// Runs the reducer over the observations `case` scripts, as `prepare` runs
/// it over live reads. Returns the outcome and the clicks it asked for.
fn run(case: Case) -> (Result<Prepared, AdapterError>, usize) {
    let mut plan = Preparation::default();
    let mut next = Next::ReadFocus;
    let mut clicks = 0;
    loop {
        let seen = match next {
            Next::ReadFocus => Seen::Focused(case.focused_first),
            Next::Grab => Seen::Grab(grab_verdict(case.grab)),
            Next::Settle if clicks == 0 => Seen::Settled(case.settles_after_grab),
            Next::Settle => Seen::Settled(case.settles_after_click),
            Next::ReadEditable => Seen::Editable(case.editable),
            Next::Click => {
                clicks += 1;
                Seen::Clicked(if case.click_allowed {
                    Ok(())
                } else {
                    Err(policy_refusal())
                })
            }
            Next::Done(outcome) => return (outcome, clicks),
        };
        next = plan.see(seen);
    }
}

/// What the preparation must do, written from the rules rather than the
/// reducer: a focused target is left alone; an answered grab is a write that
/// is proven by a focused read; a grab the toolkit does not support writes
/// nothing; any other failed grab refuses; only an editable field that no
/// grab focused is clicked, once, and a sent click is a write.
#[test]
fn every_focus_outcome_clicks_only_an_unfocused_editable_field_and_reports_a_write_only_after_one()
{
    let cases = every_case();
    assert_eq!(cases.len(), 2 * 19 * 2 * 2 * 2 * 2);
    for case in cases {
        let (outcome, clicks) = run(case);
        let answered = case.grab.is_none();
        let rejected = matches!(case.grab, Some((Fault::Unsupported, _)));
        let failed = !case.focused_first && !answered && !rejected;
        let grab_settled = answered && case.settles_after_grab;
        let clicked = !case.focused_first && !failed && !grab_settled && case.editable;
        let click_sent = clicked && case.click_allowed;
        let focused =
            case.focused_first || grab_settled || (click_sent && case.settles_after_click);
        let written = !case.focused_first && (answered || click_sent);
        assert_eq!(clicks, usize::from(clicked), "{case:?}");
        assert_eq!(outcome.is_ok(), focused, "{case:?}");
        match outcome {
            Ok(prepared) => assert_eq!(
                prepared,
                if case.focused_first {
                    Prepared::Untouched
                } else if click_sent {
                    Prepared::Clicked
                } else {
                    Prepared::FocusWritten
                },
                "{case:?}"
            ),
            Err(error) => {
                let named = error
                    .details
                    .as_ref()
                    .map(|details| &details["focus_outcome"]);
                let started = error
                    .details
                    .as_ref()
                    .and_then(|details| details["physical_delivery_started"].as_bool());
                assert_eq!(started.unwrap_or(false), click_sent, "{case:?}");
                let lost = failed
                    && (matches!(case.grab, Some((Fault::TimedOut, _)))
                        || !matches!(case.grab, Some((_, true))));
                if lost {
                    assert_eq!(
                        error.disposition,
                        DeliverySemantics::uncertain(),
                        "{case:?}"
                    );
                } else if written {
                    assert_eq!(
                        error.disposition,
                        DeliverySemantics::delivered_unverified(),
                        "{case:?}"
                    );
                    assert_eq!(named.cloned(), Some("uncertain".into()), "{case:?}");
                } else {
                    assert_eq!(
                        error.disposition,
                        DeliverySemantics::not_delivered(),
                        "{case:?}"
                    );
                    assert!(named.is_none_or(|named| named.is_null()), "{case:?}");
                }
                let expected = if clicked && !case.click_allowed {
                    ErrorCode::PolicyDenied
                } else if lost {
                    ErrorCode::Timeout
                } else {
                    ErrorCode::ActionFailed
                };
                assert_eq!(error.code, expected, "{case:?}");
            }
        }
    }
}

#[test]
fn the_settle_waits_ten_pauses_before_it_gives_up() {
    let pauses = (0..=10)
        .filter(|attempt| settle_after(*attempt, false) == Settle::PauseThenRead)
        .count();
    assert_eq!(pauses, 10);
}

#[test]
fn a_refusal_after_a_sent_click_reports_that_physical_delivery_started() {
    let error = Prepared::Clicked.account(refused());
    let details = error.details.as_ref().expect("details");
    assert_eq!(details["physical_delivery_started"], true);
    assert_eq!(details["focus_outcome"], "uncertain");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn an_answered_grab_followed_by_a_refusal_reports_the_grab() {
    let error = Prepared::FocusWritten.account(refused());
    let details = error.details.as_ref().expect("details");
    assert_eq!(details["focus_outcome"], "uncertain");
    assert_eq!(details["physical_delivery_started"], false);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
    let untouched = Prepared::Untouched.account(refused());
    assert!(
        untouched
            .details
            .as_ref()
            .expect("details")
            .get("focus_outcome")
            .is_none()
    );
    assert_eq!(
        untouched.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
}

#[test]
fn a_refusal_of_the_budget_after_the_grab_keeps_the_grab_in_its_report() {
    let late = after_focus(
        agent_desktop_core::AdapterError::timeout("budget spent")
            .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()),
    );
    assert_eq!(late.code, agent_desktop_core::ErrorCode::Timeout);
    assert_eq!(
        late.disposition,
        agent_desktop_core::DeliverySemantics::delivered_unverified()
    );
    assert_eq!(
        late.details.as_ref().expect("details")["focus_outcome"],
        "uncertain"
    );
}

mod field_seam {
    use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode, InteractionPolicy};

    use crate::tree::AtspiElement;
    use crate::tree::test_support::atspi_seam::{Scene, drive};
    use crate::tree::test_support::scripted_tree::{Grab, ScriptedApp, ScriptedNode};
    use crate::tree::vocabulary::states::{EDITABLE, SHOWING, VISIBLE};

    const PREFIX: &str = "input::physical::keyboard_focus::pointer_tests::field_seam::";

    fn prepared(
        name: &str,
        grab: Grab,
        editable: bool,
        check: impl FnOnce(&Scene, &AtspiElement, PreparedBy<'_>),
    ) {
        let states: &[u32] = if editable {
            &[SHOWING, VISIBLE, EDITABLE]
        } else {
            &[SHOWING, VISIBLE]
        };
        let mut entry = ScriptedNode::frame("Entry", states);
        entry.grab = grab;
        let mut frame = ScriptedNode::frame("Window", &[SHOWING, VISIBLE]);
        frame.children = vec![entry];
        let app = ScriptedApp {
            name: "grab-app".to_owned(),
            frames: vec![frame],
        };
        drive(
            &format!("{PREFIX}{name}"),
            &[app],
            |_| ((), Vec::new()),
            |scene| {
                let frame = scene.frame(0, 0);
                let mut entry = AtspiElement::new(frame.bus_name(), "/scripted/2", scene.pid);
                entry.set_ancestry(crate::tree::element::ancestry::of_root(&frame));
                let by = |policy: InteractionPolicy| {
                    let deadline = Deadline::after(10_000).expect("a deadline");
                    let lease = agent_desktop_core::InteractionLease::guarded(deadline, ())
                        .expect("a lease");
                    let world =
                        crate::input::physical::target_world::LiveWorld::new(&scene.bus, &lease);
                    super::super::prepare(&world, &entry, policy, deadline).map(drop)
                };
                check(scene, &entry, &by);
            },
        );
    }

    type PreparedBy<'a> =
        &'a dyn Fn(InteractionPolicy) -> Result<(), agent_desktop_core::AdapterError>;

    fn focus_outcome(error: &agent_desktop_core::AdapterError) -> &serde_json::Value {
        &error.details.as_ref().expect("details")["focus_outcome"]
    }

    #[test]
    fn a_policy_refusal_of_the_click_fallback_after_the_grab_keeps_the_grab_in_its_report() {
        prepared(
            "a_policy_refusal_of_the_click_fallback_after_the_grab_keeps_the_grab_in_its_report",
            Grab::Ignored,
            true,
            |_, _, prepare| {
                let error = prepare(InteractionPolicy::focus_fallback())
                    .expect_err("the click fallback is not allowed");
                assert_eq!(error.code, ErrorCode::PolicyDenied);
                assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
                assert_eq!(focus_outcome(&error), "uncertain");
            },
        );
    }

    #[test]
    fn a_grab_the_toolkit_does_not_support_goes_on_to_the_field_click_with_nothing_written() {
        prepared(
            "a_grab_the_toolkit_does_not_support_goes_on_to_the_field_click_with_nothing_written",
            Grab::Unsupported,
            true,
            |scene, entry, prepare| {
                let grabbed =
                    super::super::grab(&scene.bus, entry, Deadline::after(1_500).unwrap())
                        .expect("a rejection, not an error");
                assert!(!grabbed);
                let error = prepare(InteractionPolicy::focus_fallback())
                    .expect_err("the click fallback is reached, and not allowed");
                assert_eq!(error.code, ErrorCode::PolicyDenied);
                assert_eq!(error.disposition, DeliverySemantics::not_delivered());
                assert!(focus_outcome(&error).is_null());
            },
        );
    }

    #[test]
    fn a_grab_the_toolkit_does_not_support_on_a_field_no_click_can_focus_ends_not_delivered() {
        prepared(
            "a_grab_the_toolkit_does_not_support_on_a_field_no_click_can_focus_ends_not_delivered",
            Grab::Unsupported,
            false,
            |_, _, prepare| {
                let error = prepare(InteractionPolicy::headed())
                    .expect_err("not an editable field, so no click");
                assert_eq!(error.code, ErrorCode::ActionFailed);
                assert_eq!(error.disposition, DeliverySemantics::not_delivered());
                assert_eq!(
                    error.details.as_ref().expect("details")["check"],
                    "target_focus"
                );
                assert!(focus_outcome(&error).is_null());
            },
        );
    }
}
