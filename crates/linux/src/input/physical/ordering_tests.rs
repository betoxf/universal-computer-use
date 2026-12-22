//! Order of checks and writes, read off the X server: what reached the
//! server, and in what order, after each refusal.

use agent_desktop_core::{Action, DeliverySemantics, InteractionPolicy, KeyCombo};

use super::target_keyboard::{Chord, press_for_process, target_steps};
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::plan::Plan;
use crate::input::x11::seam_log_tests::{Recorded, deadline, tap_plan};
use crate::tree::AtspiElement;

fn combo() -> KeyCombo {
    KeyCombo {
        key: "a".to_owned(),
        modifiers: Vec::new(),
    }
}

fn keys(xorg: &Xorg) -> Vec<Recorded> {
    xorg.logged
        .events()
        .into_iter()
        .filter(|event| matches!(event, Recorded::Key(..)))
        .collect()
}

#[test]
fn an_unrecordable_session_refuses_before_any_focus_write_or_key() {
    for action in [Action::TypeText("hi".to_owned()), Action::PressKey(combo())] {
        let xorg = Xorg::start();
        let element = AtspiElement::new(":1.2", "/leaf", 7);
        let error = target_steps(
            &xorg.world().unrecordable(),
            &element,
            &action,
            InteractionPolicy::headed(),
            deadline(30_000),
        )
        .expect_err("nothing can record held input");
        let details = error.details.as_ref().expect("details");
        assert_eq!(details["cause"], "held_input_unrecorded");
        assert!(details.get("focus_outcome").is_none());
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(keys(&xorg).is_empty());
    }
}

#[test]
fn each_burst_is_preceded_by_its_gate_and_a_flipped_gate_stops_the_next_burst() {
    let xorg = Xorg::start();
    let plans: Vec<Plan> = vec![tap_plan(38), tap_plan(39)];
    let mut checks = 0;

    let error = xorg
        .world()
        .send_plans(
            plans,
            &mut || {
                checks += 1;
                if checks == 2 {
                    Err(agent_desktop_core::AdapterError::internal("window lost"))
                } else {
                    Ok(())
                }
            },
            deadline(30_000),
        )
        .expect_err("the gate stops the second burst");

    assert_eq!(error.message, "window lost");
    assert_eq!(checks, 2);
    assert_eq!(
        keys(&xorg),
        [Recorded::Key(38, true), Recorded::Key(38, false)]
    );
}

#[test]
fn the_receiver_is_checked_before_the_first_key_of_a_press() {
    let xorg = Xorg::start();
    let client = xorg.logged.seam.window(std::process::id());
    let other = xorg.logged.seam.window(std::process::id());
    xorg.logged.watch(client);
    xorg.logged.watch(other);
    xorg.logged.activate(other);

    let error = press_for_process(
        &xorg.world(),
        &Chord {
            combo: &combo(),
            receiver: Some(client),
        },
        InteractionPolicy::headed(),
        &mut || Ok(()),
        deadline(30_000),
    )
    .expect_err("another window holds the focus");

    assert_eq!(error.details.as_ref().unwrap()["check"], "window_active");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(keys(&xorg).is_empty());
}
