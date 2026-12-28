use agent_desktop_core::{
    Deadline, Effect, ErrorCode, InteractionPolicy, KeyCombo, Modifier, SystemOps,
};

use crate::actions::background_effect::{
    authorize_press_fallback, may_show, require, require_shown,
};
use crate::system::key_dispatch::chord_needs_frontmost;

#[test]
fn a_headless_action_may_show_a_menu_or_a_dialog() {
    let headless = InteractionPolicy::headless();
    assert!(may_show(headless));
    assert!(require_shown(headless, Effect::FocusSteal, "select", "shows_menu").is_ok());
    assert!(authorize_press_fallback(headless, None).is_ok());
}

#[test]
fn real_input_still_needs_the_policy_for_it() {
    let refusal = require(
        InteractionPolicy::headless(),
        Effect::FocusSteal,
        "keyboard input",
        "keyboard",
    )
    .expect_err("the user's keyboard is never taken headless");
    assert_eq!(refusal.code, ErrorCode::PolicyDenied);
}

#[test]
fn the_front_guard_is_left_to_the_caller() {
    let answer = crate::adapter::MacOSAdapter::new().read_front(Deadline::standard().unwrap());
    assert_eq!(
        answer.err().map(|error| error.code),
        Some(ErrorCode::PlatformNotSupported)
    );
}

#[test]
fn a_chord_reaches_a_background_application() {
    let combo = KeyCombo {
        key: "k".into(),
        modifiers: vec![Modifier::Ctrl],
    };
    assert!(!chord_needs_frontmost(
        &combo,
        InteractionPolicy::headless()
    ));
}
