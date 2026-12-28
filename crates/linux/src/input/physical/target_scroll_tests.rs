use agent_desktop_core::{Direction, ErrorCode, InteractionPolicy};

use super::{aim_from, scroll_step, wheel_deltas};
use crate::input::deliver::ensure_headed_click_policy;
use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::gesture::Gesture;
use crate::input::mouse::wheel_plan::plan_wheel;
use crate::input::physical::burst_gate::{BurstGate, split_at_move};
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::x11::seam_log_tests::{Recorded, deadline};

#[test]
fn every_wheel_burst_revalidates_and_a_late_refusal_preserves_sent_clicks() {
    use agent_desktop_core::{AdapterError, DeliverySemantics};
    use serde_json::json;

    for details in [
        json!({"check": "receives_events", "interceptor": {"role": "button", "name": "Cover", "bounds": null}}),
        json!({"kind": "pointer_hit_unproven", "hit_test": "unknown"}),
    ] {
        let at = agent_desktop_core::Point { x: 120.0, y: 210.0 };
        let plans = split_at_move(
            Gesture::unbounded(plan_wheel(&Keymap::default(), at, 0.0, -21.0, &[]).unwrap()).plans,
        );
        let bursts = plans.len();
        let wheel_presses = |upto: usize| -> u32 {
            plans[..upto]
                .iter()
                .flat_map(|plan| &plan.steps)
                .filter(|step| matches!(step, crate::input::step::Step::Button { down: true, .. }))
                .count() as u32
        };
        for allowed in 0..=bursts {
            let mut gate = BurstGate::new(&plans, None);
            let mut proofs = 0;
            let mut outcome = Ok(());
            for _ in 0..bursts {
                outcome = gate.admit(deadline(30_000), |_, _| {
                    proofs += 1;
                    if proofs > allowed {
                        Err(
                            AdapterError::new(ErrorCode::ActionFailed, "receiver changed")
                                .with_details(details.clone())
                                .with_disposition(DeliverySemantics::not_delivered()),
                        )
                    } else {
                        Ok(())
                    }
                });
                if outcome.is_err() {
                    break;
                }
            }
            if allowed == bursts {
                outcome.expect("every receiver was proven");
                continue;
            }
            let error = outcome.expect_err("a receiver refusal stops the wheel");
            let observed = error.details.expect("refusal evidence");
            assert_eq!(observed["delivered_clicks"], wheel_presses(allowed));
            for (key, value) in details.as_object().unwrap() {
                assert_eq!(&observed[key], value);
            }
        }
    }
}

#[test]
fn the_wheel_is_aimed_at_the_centre_of_the_targets_own_bounds_and_scrolls_the_x_button() {
    let rect = agent_desktop_core::Rect {
        x: 100.0,
        y: 200.0,
        width: 40.0,
        height: 20.0,
    };
    let at = aim_from(None, Some(rect)).unwrap();
    assert_eq!((at.x, at.y), (120.0, 210.0));
    let plans = plan_wheel(&Keymap::default(), at, 0.0, -4.0, &[]).unwrap();
    let xorg = Xorg::start();
    xorg.logged
        .run(
            split_at_move(plans),
            &mut || Ok(()),
            deadline(10_000),
            None,
            None,
        )
        .unwrap();
    let events = xorg.logged.events();
    assert!(events.contains(&Recorded::Move(120, 210)));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Recorded::Button(5, true)))
            .count(),
        4
    );
}

#[test]
fn bounds_that_cannot_be_established_refuse_with_no_event() {
    let error = aim_from(None, None).unwrap_err();
    assert_eq!(error.details.as_ref().unwrap()["check"], "geometry");
}

#[test]
fn the_wheel_needs_the_cursor_and_focus_policy() {
    for policy in [
        InteractionPolicy::headless(),
        InteractionPolicy::focus_fallback(),
    ] {
        let error = ensure_headed_click_policy(policy).unwrap_err();
        assert_eq!(error.code, ErrorCode::PolicyDenied);
    }
}

#[test]
fn the_step_is_a_physical_unverified_scroll() {
    let step = scroll_step();
    assert_eq!(step.label(), "XTEST.scroll");
    assert_eq!(step.verified(), Some(false));
}

#[test]
fn every_direction_reaches_the_x_button_that_scrolls_that_way() {
    use crate::input::keyboard::keymap::Keymap;
    use crate::input::mouse::wheel_plan::{
        BUTTON_WHEEL_DOWN, BUTTON_WHEEL_LEFT, BUTTON_WHEEL_RIGHT, BUTTON_WHEEL_UP, plan_wheel,
    };
    use crate::input::step::Step;
    let at = agent_desktop_core::Point { x: 5.0, y: 5.0 };
    for (direction, button) in [
        (Direction::Up, BUTTON_WHEEL_UP),
        (Direction::Down, BUTTON_WHEEL_DOWN),
        (Direction::Left, BUTTON_WHEEL_LEFT),
        (Direction::Right, BUTTON_WHEEL_RIGHT),
    ] {
        let (dx, dy) = wheel_deltas(&direction, 1);
        let plans = plan_wheel(&Keymap::sample(), at.clone(), dx, dy, &[]).expect("plan");
        let pressed: Vec<u8> = plans
            .iter()
            .flat_map(|plan| &plan.steps)
            .filter_map(|step| match step {
                Step::Button { code, down: true } => Some(*code),
                _ => None,
            })
            .collect();
        assert_eq!(pressed, vec![button], "{direction:?}");
    }
}
