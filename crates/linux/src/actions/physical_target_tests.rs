use agent_desktop_core::{
    Action, DragParams, ErrorCode, InteractionPolicy, KeyCombo, MouseButton, Point,
};

use super::{Leg, leg_of};
use crate::input::deliver::{ensure_headed_click_policy, ensure_keyboard_policy};
use crate::input::physical::target_keyboard::{key_operation, press_key_global_steps};
use crate::input::physical::target_pointer::aim_from;
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::x11::seam_log_tests::{Recorded, deadline};

fn combo() -> KeyCombo {
    KeyCombo {
        key: "a".to_owned(),
        modifiers: Vec::new(),
    }
}

fn not_delivered(error: &agent_desktop_core::AdapterError) -> bool {
    error.disposition == agent_desktop_core::DeliverySemantics::not_delivered()
}

#[test]
fn hover_and_drag_are_rejected_at_the_adapter_with_nothing_sent() {
    let drag = Action::Drag(DragParams {
        from: Point { x: 0.0, y: 0.0 },
        to: Point { x: 1.0, y: 1.0 },
        duration_ms: None,
        drop_delay_ms: None,
    });
    for action in [Action::Hover, drag] {
        let error = leg_of(&action, true).err().expect("rejected");
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert!(error.message.contains("adapter-level handling"));
        assert!(not_delivered(&error));
    }
}

#[test]
fn held_key_edges_are_rejected_at_the_adapter() {
    for action in [Action::KeyDown(combo()), Action::KeyUp(combo())] {
        for has_element in [false, true] {
            let error = leg_of(&action, has_element).err().expect("rejected");
            assert_eq!(error.code, ErrorCode::ActionNotSupported);
            assert!(not_delivered(&error));
        }
    }
}

#[test]
fn an_action_with_no_physical_leg_is_not_supported_with_nothing_sent() {
    for action in [
        Action::SetValue("x".to_owned()),
        Action::Toggle,
        Action::Clear,
    ] {
        let error = leg_of(&action, true).err().expect("unsupported");
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert!(not_delivered(&error));
    }
}

#[test]
fn a_ref_action_without_an_element_is_invalid() {
    let error = leg_of(&Action::Click, false).err().expect("invalid");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    assert!(not_delivered(&error));
}

#[test]
fn every_physical_action_reaches_its_leg() {
    assert!(matches!(
        leg_of(&Action::PressKey(combo()), false),
        Ok(Leg::GlobalPress)
    ));
    assert!(matches!(
        leg_of(&Action::PressKey(combo()), true),
        Ok(Leg::Keys)
    ));
    assert!(matches!(
        leg_of(&Action::TypeText("a".into()), true),
        Ok(Leg::Keys)
    ));
    assert!(matches!(
        leg_of(&Action::TripleClick, true),
        Ok(Leg::Click(MouseButton::Left, 3))
    ));
    assert!(matches!(
        leg_of(&Action::RightClick, true),
        Ok(Leg::Click(MouseButton::Right, 1))
    ));
    assert!(matches!(
        key_operation(&Action::PressKey(combo())),
        Ok(Some("press_key"))
    ));
}

#[test]
fn a_null_handle_press_needs_only_the_consent_gate_even_under_headless_policy() {
    let xorg = Xorg::start();
    let consent = || Ok(());
    let result = press_key_global_steps(
        &xorg.world().consent_verdict(&consent),
        &combo(),
        deadline(30_000),
    )
    .expect("a global press needs no frame and no focus");
    assert_eq!(result[0].label(), "XTEST.press_key");
    xorg.logged
        .wait_for(|events| events.contains(&Recorded::Key(38, false)));
    assert!(xorg.logged.events().contains(&Recorded::Key(38, true)));
}

#[test]
fn the_policies_split_keys_from_the_pointer() {
    assert!(ensure_keyboard_policy(InteractionPolicy::headless()).is_err());
    assert!(ensure_keyboard_policy(InteractionPolicy::focus_fallback()).is_ok());
    assert!(ensure_headed_click_policy(InteractionPolicy::focus_fallback()).is_err());
    assert!(ensure_headed_click_policy(InteractionPolicy::headed()).is_ok());
}

#[test]
fn a_non_finite_verified_point_is_refused_before_it_is_aimed_at() {
    let point = Point {
        x: f64::NAN,
        y: 1.0,
    };
    let error = aim_from(Some(&point), None).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

#[test]
fn a_release_the_click_delivery_reported_is_on_the_action_result() {
    use crate::input::physical::target_pointer::{ClickSpec, click_steps};

    crate::input::held_sweep::tests::run_alone(
        "actions::dispatch::tests::a_release_the_click_delivery_reported_is_on_the_action_result",
        || {
            let xorg = Xorg::start();
            let target = crate::tree::AtspiElement::new(":1.2", "/leaf", 7);
            crate::input::held_sweep::note_release_posted();
            let steps = click_steps(
                &xorg.world().receiver_proven(),
                &target,
                ClickSpec::left(1, Some(Point { x: 7.0, y: 9.0 })),
                InteractionPolicy::headed(),
                deadline(30_000),
            )
            .expect("clicked");
            let result = crate::input::held_sweep::with_release_details(
                agent_desktop_core::ActionResult::from_execution(&Action::Click, steps),
            );
            let details = result.details.expect("release evidence");
            assert_eq!(details["emergency_release_posted"], true);
            assert_eq!(details["emergency_release_acknowledged"], true);
        },
    );
}

#[test]
fn a_release_the_key_delivery_reported_is_on_the_action_result() {
    crate::input::held_sweep::tests::run_alone(
        "actions::dispatch::tests::a_release_the_key_delivery_reported_is_on_the_action_result",
        || {
            let xorg = Xorg::start();
            let action = Action::PressKey(combo());
            let request = agent_desktop_core::ActionRequest::headed(action.clone());
            let consent = || Ok(());
            let press = || {
                let world = xorg.world().consent_verdict(&consent);
                super::deliver_in(&world, &action, None, &request, deadline(30_000))
                    .expect("pressed")
            };
            let quiet = press();
            assert!(
                quiet
                    .details
                    .is_none_or(|details| details.get("emergency_release_posted").is_none())
            );
            crate::input::held_sweep::note_release_posted();
            let details = press().details.expect("release evidence");
            assert_eq!(details["emergency_release_posted"], true);
            assert_eq!(details["emergency_release_acknowledged"], true);
        },
    );
}
