use std::cell::Cell;

use agent_desktop_core::{
    DeliverySemantics, ErrorCode, InteractionPolicy, KeyCombo, ProcessId, ProcessIdentity,
};

use super::*;
use crate::input::physical::target_keyboard::{physical_step, worded_for};
use crate::input::physical::target_world::LiveWorld;
use crate::input::physical::xorg_world_tests::Xorg;
use crate::input::x11::seam_log_tests::{Recorded, deadline};
use crate::system::process::process_facts::ProcessFacts;

const PID: u32 = 4242;
const OTHER: u32 = 99;
const INSTANCE: &str = "0123456789abcdef0123456789abcdef:100";

fn facts(instance: &str) -> ProcessFacts {
    ProcessFacts {
        executable: None,
        comm: "app".to_owned(),
        exe_basename: None,
        instance: instance.to_owned(),
    }
}

fn window(pid: u32, id: &str) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        title: id.into(),
        app: "app".into(),
        pid: ProcessId::new(pid),
        process_instance: Some(INSTANCE.into()),
        bounds: None,
        state: Default::default(),
    }
}

fn process() -> ProcessIdentity {
    ProcessIdentity::new(ProcessId::new(PID), INSTANCE)
}

fn combo() -> KeyCombo {
    KeyCombo {
        key: "n".to_owned(),
        modifiers: Vec::new(),
    }
}

fn check_of(error: &AdapterError) -> Option<String> {
    error.details.as_ref()?["check"].as_str().map(str::to_owned)
}

fn not_delivered(error: &AdapterError) -> bool {
    error.disposition == DeliverySemantics::not_delivered()
}

fn letter_events(xorg: &Xorg) -> Vec<Recorded> {
    xorg.logged
        .events()
        .into_iter()
        .filter(|event| matches!(event, Recorded::Key(..)))
        .collect()
}

fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

fn press(
    physical: &LiveWorld<'_>,
    policy: InteractionPolicy,
    check: &dyn Fn(&Route) -> Result<(), AdapterError>,
    settled: &dyn Fn() -> Result<(), AdapterError>,
) -> Result<ActionResult, AdapterError> {
    press_in(Press {
        physical,
        process: &process(),
        window: None,
        combo: &combo(),
        policy,
        deadline: deadline(30_000),
        gates: Gates { check, settled },
    })
}

fn press_window(
    physical: &LiveWorld<'_>,
    target: &WindowInfo,
    receiver: Option<u32>,
    check: &dyn Fn(&Route) -> Result<(), AdapterError>,
) -> Result<ActionResult, AdapterError> {
    press_in(Press {
        physical,
        process: &process(),
        window: Some(WindowTarget {
            window: target,
            receiver,
        }),
        combo: &combo(),
        policy: InteractionPolicy::headless(),
        deadline: deadline(30_000),
        gates: Gates {
            check,
            settled: &settled,
        },
    })
}

fn open(_: &Route) -> Result<(), AdapterError> {
    Ok(())
}

fn settled() -> Result<(), AdapterError> {
    Ok(())
}

#[test]
fn the_active_owner_gets_one_synthesis_under_headless_and_headed_policy() {
    for policy in [InteractionPolicy::headless(), InteractionPolicy::headed()] {
        let xorg = Xorg::start();
        let result = press(&xorg.world(), policy, &open, &settled).expect("the owner");
        xorg.logged
            .wait_for(|events| events.contains(&Recorded::Key(57, false)) || events.len() >= 2);
        assert_eq!(letter_events(&xorg).len(), 2);
        assert_eq!(
            result.disposition(),
            DeliverySemantics::delivered_unverified()
        );
        assert_eq!(result.steps[0].label(), "XTEST.press_key");
        assert_eq!(result.steps[0].verified(), Some(false));
    }
}

#[test]
fn a_gate_that_refuses_sends_nothing_on_either_session() {
    let xorg = Xorg::start();
    let refuse = |_: &Route| focus_verdict(Ok(None), &process(), None);
    let error = press(
        &xorg.world(),
        InteractionPolicy::headed(),
        &refuse,
        &settled,
    )
    .unwrap_err();
    assert_eq!(check_of(&error).as_deref(), Some("window_active"));
    assert_eq!(cause_of(&error), Some("frame_not_active"));
    assert!(not_delivered(&error));
    assert!(letter_events(&xorg).is_empty());
    let wayland = focus_verdict(Ok(None), &process(), None).unwrap_err();
    assert_eq!(cause_of(&wayland), Some("frame_not_active"));
}

#[test]
fn only_an_x11_route_has_the_display_measure_and_seat_routes_name_their_step() {
    let step = physical_step(&Route::MutterRemoteDesktop, "press_key");
    assert_eq!(step.label(), "RemoteDesktop.press_key");
    assert!(display_active(&Route::PortalScreenshot, None, PID));
    assert!(!display_active(&Route::X11(":0".into()), None, PID));
    assert!(!display_active(&Route::X11(":0".into()), Some(OTHER), PID));
    assert!(display_active(&Route::X11(":0".into()), Some(PID), PID));
}

#[test]
fn an_inactive_wayland_press_offers_manual_focus_then_a_supported_retry() {
    let refused = focus_verdict(Ok(None), &process(), None).unwrap_err();
    let error = worded_for(
        refused,
        InteractionPolicy::headless(),
        &Route::MutterRemoteDesktop,
    );
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(cause_of(&error), Some("frame_not_active"));
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let hint = error.suggestion.as_deref().unwrap();
    assert!(
        hint.contains("bring the target window to the front yourself"),
        "{hint}"
    );
    assert!(
        hint.contains("global press without --app, --window-id or --headed"),
        "{hint}"
    );
    let xorg = Xorg::start();
    let consent = || Ok(());
    crate::input::physical::target_keyboard::press_key_global_steps(
        &xorg.world().consent_verdict(&consent),
        &combo(),
        deadline(30_000),
    )
    .unwrap();
    xorg.logged
        .wait_for(|events| events.contains(&Recorded::Key(57, false)));
}

#[test]
fn another_application_owning_either_active_measure_gets_no_keys() {
    let other = focus_verdict(Ok(Some(window(OTHER, "target"))), &process(), None).unwrap_err();
    assert_eq!(check_of(&other).as_deref(), Some("window_active"));
    assert_eq!(cause_of(&other), Some("other_application"));
    assert!(not_delivered(&other));
    let display = inactive(&process(), None);
    assert_eq!(check_of(&display).as_deref(), Some("window_active"));
    assert_eq!(cause_of(&display), Some("display_active_window"));
    assert!(not_delivered(&display));
    assert!(focus_verdict(Ok(Some(window(PID, "target"))), &process(), None).is_ok());
}

#[test]
fn a_target_whose_process_changed_is_refused_not_delivered_whatever_the_lookup() {
    for lookup in [Lookup::Found(facts("boot:other")), Lookup::Gone] {
        let error = process_verdict(lookup, false, &process()).unwrap_err();
        assert_eq!(error.code, ErrorCode::AppUnresponsive);
        assert!(not_delivered(&error));
    }
    assert!(process_verdict(Lookup::Unreadable, false, &process()).is_ok());
    assert!(process_verdict(Lookup::Found(facts(INSTANCE)), false, &process()).is_ok());
}

#[test]
fn a_stopped_target_is_unresponsive_and_nothing_is_synthesised() {
    let error =
        process_verdict(Lookup::Found(facts(INSTANCE)), true, &process()).expect_err("stopped");
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let xorg = Xorg::start();
    let refuse = |_: &Route| process_verdict(Lookup::Found(facts(INSTANCE)), true, &process());
    press(
        &xorg.world(),
        InteractionPolicy::headed(),
        &refuse,
        &settled,
    )
    .expect_err("stopped");
    assert!(letter_events(&xorg).is_empty());
}

#[test]
fn a_token_that_changed_after_synthesis_is_a_delivered_unverified_error() {
    let xorg = Xorg::start();
    let after = || process_verdict(Lookup::Found(facts("boot:other")), false, &process());
    let error = press(&xorg.world(), InteractionPolicy::headed(), &open, &after).unwrap_err();
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        true
    );
    xorg.logged
        .wait_for(|events| events.contains(&Recorded::Key(57, false)));
    assert_eq!(letter_events(&xorg).len(), 2);
}

#[test]
fn window_scoped_press_rechecks_exact_focus_on_x11_and_is_refused_on_wayland() {
    use crate::input::deliver::{
        Decision, Gesture as DeliveryGesture, Request, Scope, decide_route,
    };
    let target = window(PID, "target");
    let seat = decide_route(
        Ok(Route::MutterRemoteDesktop),
        &Request {
            gesture: DeliveryGesture::Keys,
            scope: Scope::Window(target.clone()),
        },
    );
    let Decision::Refused(error) = seat else {
        panic!("a seat route cannot name the window");
    };
    assert_eq!(cause_of(&error), Some("exact_window_focus_unconfirmed"));
    assert!(not_delivered(&error));
    for changed in [false, true] {
        let xorg = Xorg::start();
        let calls = Cell::new(0);
        let check = |_: &Route| {
            calls.set(calls.get() + 1);
            let focused = if changed && calls.get() > 1 {
                window(PID, "sibling")
            } else {
                target.clone()
            };
            focus_verdict(Ok(Some(focused)), &process(), Some(&target))
        };
        let result = press_window(&xorg.world(), &target, None, &check);
        if changed {
            let error = result.unwrap_err();
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert!(not_delivered(&error));
            let hint = error.suggestion.as_deref().unwrap();
            assert!(hint.contains("--headed"), "{hint}");
            assert!(letter_events(&xorg).is_empty());
        } else {
            assert!(result.is_ok());
            xorg.logged
                .wait_for(|events| events.contains(&Recorded::Key(57, false)));
            assert_eq!(letter_events(&xorg).len(), 2);
        }
    }
}

#[test]
fn an_x11_window_press_sends_keys_only_while_the_named_client_holds_the_focus() {
    let target = window(PID, "target");
    for holds in [false, true] {
        let xorg = Xorg::start();
        let client = xorg.logged.seam.window(std::process::id());
        let other = xorg.logged.seam.window(std::process::id());
        xorg.logged.watch(client);
        xorg.logged.watch(other);
        xorg.logged.activate(if holds { client } else { other });
        let result = press_window(&xorg.world(), &target, Some(client), &open);
        if holds {
            result.expect("the named client holds the focus");
            xorg.logged
                .wait_for(|events| events.contains(&Recorded::Key(57, false)));
            assert!(!letter_events(&xorg).is_empty());
        } else {
            let error = result.expect_err("another client holds the focus");
            assert_eq!(cause_of(&error), Some("exact_window_focus_unconfirmed"));
            assert!(not_delivered(&error));
            assert!(letter_events(&xorg).is_empty());
        }
    }
}

#[test]
fn window_scoped_press_refuses_unknown_or_mismatched_focus() {
    let mut recycled = window(PID, "target");
    recycled.process_instance = Some("recycled".into());
    let target = window(PID, "target");
    for focus in [
        Err(AdapterError::not_supported("focused_window")),
        Ok(None),
        Ok(Some(window(PID, "sibling"))),
        Ok(Some(window(OTHER, "target"))),
        Ok(Some(recycled)),
    ] {
        let error = focus_verdict(focus, &process(), Some(&target)).unwrap_err();
        assert_eq!(error.code, ErrorCode::ActionFailed);
        assert_eq!(check_of(&error).as_deref(), Some("window_active"));
        assert_eq!(cause_of(&error), Some("exact_window_focus_unconfirmed"));
        assert!(not_delivered(&error));
    }
}

#[test]
fn a_press_that_cannot_record_held_input_is_refused_before_its_gate() {
    let xorg = Xorg::start();
    let gates = Cell::new(0);
    let check = |_: &Route| {
        gates.set(gates.get() + 1);
        Ok(())
    };
    let error = press(
        &xorg.world().unrecordable(),
        InteractionPolicy::headed(),
        &check,
        &settled,
    )
    .expect_err("nothing can record held input");
    assert_eq!(cause_of(&error), Some("held_input_unrecorded"));
    assert!(not_delivered(&error));
    assert_eq!(gates.get(), 0);
    assert!(letter_events(&xorg).is_empty());
}
