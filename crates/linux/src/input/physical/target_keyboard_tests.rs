use agent_desktop_core::{
    Action, AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy, KeyCombo,
};

use super::{
    Chord, KeySender, key_operation, key_sender, physical_step, press_for_process,
    press_key_global_steps,
};
use crate::input::deliver::{ensure_budget, ensure_keyboard_policy};
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::x11::seam_log_tests::{Recorded, deadline};
use crate::system::display::session_route::{Refusal, Route};

fn combo() -> KeyCombo {
    KeyCombo {
        key: "a".to_owned(),
        modifiers: Vec::new(),
    }
}

fn expired() -> agent_desktop_core::Deadline {
    let deadline = agent_desktop_core::Deadline::detached_after(1).expect("a deadline");
    std::thread::sleep(std::time::Duration::from_millis(5));
    deadline
}

fn letter_events(xorg: &Xorg) -> Vec<Recorded> {
    xorg.logged
        .events()
        .into_iter()
        .filter(|event| matches!(event, Recorded::Key(38, _)))
        .collect()
}

#[test]
fn empty_typing_is_satisfied_without_delivery_or_focus_changes() {
    assert!(matches!(
        key_operation(&Action::TypeText(String::new())),
        Ok(None)
    ));
    assert!(matches!(
        key_operation(&Action::TypeText("a".into())),
        Ok(Some("type_text"))
    ));
}

#[test]
fn headless_keys_are_denied_by_policy_and_focus_only_lets_them_through() {
    let error = ensure_keyboard_policy(InteractionPolicy::headless()).unwrap_err();
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert!(ensure_keyboard_policy(InteractionPolicy::focus_fallback()).is_ok());
    assert!(ensure_keyboard_policy(InteractionPolicy::headed()).is_ok());
}

#[test]
fn the_x11_route_plans_keys_and_every_other_route_sends_keysyms() {
    assert_eq!(key_sender(&Route::X11(":0".into())), KeySender::Plans);
    for route in [
        Route::MutterRemoteDesktop,
        Route::PortalScreenshot,
        Route::WlClipboardTool,
        Route::Unknown,
        Route::Unavailable(Refusal::WaylandSession),
    ] {
        assert_eq!(key_sender(&route), KeySender::Keysyms);
    }
}

#[test]
fn the_step_names_the_route_that_sent_the_keys_and_is_never_verified() {
    let x11 = Route::X11(":0".into());
    assert_eq!(physical_step(&x11, "type_text").label(), "XTEST.type_text");
    assert_eq!(physical_step(&x11, "press_key").label(), "XTEST.press_key");
    let wayland = Route::MutterRemoteDesktop;
    assert_eq!(
        physical_step(&wayland, "type_text").label(),
        "RemoteDesktop.type_text"
    );
    let step = physical_step(&wayland, "press_key");
    assert_eq!(step.label(), "RemoteDesktop.press_key");
    assert_eq!(step.verified(), Some(false));
}

#[test]
fn a_global_press_needs_only_the_consent_gate_and_reads_no_frame() {
    let xorg = Xorg::start();
    let consent = || Ok(());
    let steps = press_key_global_steps(
        &xorg.world().consent_verdict(&consent),
        &combo(),
        deadline(30_000),
    )
    .unwrap();
    assert_eq!(steps[0].label(), "XTEST.press_key");
    assert_eq!(steps[0].verified(), Some(false));
    xorg.logged
        .wait_for(|events| events.contains(&Recorded::Key(38, false)));
    assert_eq!(
        letter_events(&xorg),
        [Recorded::Key(38, true), Recorded::Key(38, false)]
    );
}

fn pending_consent() -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "A desktop portal consent dialog is showing, so no input was sent",
    )
    .with_details(serde_json::json!({
        "kind": "consent_surface",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

#[test]
fn a_global_press_whose_consent_check_fails_sends_nothing() {
    let xorg = Xorg::start();
    let consent = || Err(pending_consent());
    let error = press_key_global_steps(
        &xorg.world().consent_verdict(&consent),
        &combo(),
        deadline(30_000),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(letter_events(&xorg).is_empty());
}

#[test]
fn a_global_press_rechecks_consent_before_the_pressing_batch() {
    let xorg = Xorg::start();
    let checks = std::cell::Cell::new(0);
    let consent = || {
        checks.set(checks.get() + 1);
        if checks.get() == 1 {
            Ok(())
        } else {
            Err(pending_consent())
        }
    };
    let error = press_key_global_steps(
        &xorg.world().consent_verdict(&consent),
        &combo(),
        deadline(30_000),
    )
    .unwrap_err();
    assert_eq!(
        checks.get(),
        2,
        "the preflight and the pressing batch both ask"
    );
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert!(letter_events(&xorg).is_empty());
}

#[test]
fn an_expired_deadline_fails_before_any_event() {
    let xorg = Xorg::start();
    let error = press_key_global_steps(&xorg.world(), &combo(), expired()).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(ensure_budget(expired()).is_err());
    assert!(letter_events(&xorg).is_empty());
}

#[test]
fn a_process_press_under_a_passing_gate_ignores_the_focus_steal_policy() {
    let xorg = Xorg::start();
    let result = press_for_process(
        &xorg.world(),
        &Chord::to_seat(&combo()),
        InteractionPolicy::headless(),
        &mut || Ok(()),
        deadline(30_000),
    )
    .unwrap();
    assert_eq!(result.steps[0].verified(), Some(false));
    xorg.logged
        .wait_for(|events| events.contains(&Recorded::Key(38, false)));
    assert_eq!(letter_events(&xorg).len(), 2);
}

#[test]
fn a_process_press_runs_the_gate_before_the_plan_is_read_or_sent() {
    let xorg = Xorg::start();
    let error = press_for_process(
        &xorg.world(),
        &Chord::to_seat(&combo()),
        InteractionPolicy::headed(),
        &mut || Err(AdapterError::new(ErrorCode::ActionFailed, "gate")),
        deadline(30_000),
    )
    .unwrap_err();
    assert_eq!(error.message, "gate");
    assert!(letter_events(&xorg).is_empty());
}

#[test]
fn a_release_the_key_delivery_to_an_element_reported_is_on_the_action_result() {
    use crate::tree::AtspiElement;
    use crate::tree::test_support::atspi_seam::drive;
    use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
    use crate::tree::vocabulary::states::{ACTIVE, FOCUSED, SHOWING, VISIBLE};

    let mut frame = ScriptedNode::frame("Window", &[SHOWING, VISIBLE, ACTIVE]);
    frame.children = vec![ScriptedNode::frame("Entry", &[SHOWING, VISIBLE, FOCUSED])];
    let app = ScriptedApp {
        name: "keys-app".to_owned(),
        frames: vec![frame],
    };
    drive(
        "input::physical::target_keyboard::tests::a_release_the_key_delivery_to_an_element_reported_is_on_the_action_result",
        &[app],
        |_| ((), Vec::new()),
        |scene| {
            let xorg = Xorg::start();
            let frame = scene.frame(0, 0);
            let mut entry = AtspiElement::new(frame.bus_name(), "/scripted/2", scene.pid);
            entry.set_ancestry(crate::tree::element::ancestry::of_root(&frame));
            let action = Action::PressKey(combo());
            crate::input::held_sweep::note_release_posted();
            let steps = super::target_steps(
                &xorg.world_on(&scene.bus),
                &entry,
                &action,
                InteractionPolicy::headed(),
                deadline(30_000),
            )
            .expect("the focused entry of the active frame takes the key");
            assert!(!letter_events(&xorg).is_empty());
            let result = crate::input::held_sweep::with_release_details(
                agent_desktop_core::ActionResult::from_execution(&action, steps),
            );
            let details = result.details.expect("release evidence");
            assert_eq!(details["emergency_release_posted"], true);
            assert_eq!(details["emergency_release_acknowledged"], true);
        },
    );
}
