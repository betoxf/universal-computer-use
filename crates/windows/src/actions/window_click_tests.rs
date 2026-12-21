use super::*;
use crate::actions::foreground_effect::gated;
use agent_desktop_core::{DeclaredEffect, DeliverySemantics, Effect, ErrorCode, InteractionPolicy};
use std::cell::Cell;

const TARGET_PID: u32 = 4;
const TARGET_HWND: isize = 77;
const OTHER_HWND: isize = 99;

fn identity(uia: (Option<u32>, Option<isize>), win32: (Option<isize>, Option<u32>)) -> HitIdentity {
    HitIdentity {
        uia_pid: uia.0,
        uia_root: uia.1,
        win32_root: win32.0,
        win32_pid: win32.1,
    }
}

#[test]
fn a_hit_of_the_target_process_and_window_is_admitted() {
    let hit = identity(
        (Some(TARGET_PID), Some(TARGET_HWND)),
        (Some(TARGET_HWND), Some(TARGET_PID)),
    );
    assert!(admit_hit(hit, TARGET_PID, TARGET_HWND).is_ok());
}

#[test]
fn a_uia_hit_with_no_window_handle_is_admitted_when_win32_names_the_target() {
    let hit = identity(
        (Some(TARGET_PID), None),
        (Some(TARGET_HWND), Some(TARGET_PID)),
    );
    assert!(admit_hit(hit, TARGET_PID, TARGET_HWND).is_ok());
}

#[test]
fn another_process_covering_the_point_is_covered() {
    let hit = identity((Some(9), Some(OTHER_HWND)), (Some(OTHER_HWND), Some(9)));
    assert!(admit_hit(hit, TARGET_PID, TARGET_HWND).is_err());
}

#[test]
fn a_uia_hit_of_another_window_is_covered() {
    let hit = identity(
        (Some(TARGET_PID), Some(OTHER_HWND)),
        (Some(TARGET_HWND), Some(TARGET_PID)),
    );
    let error = admit_hit(hit, TARGET_PID, TARGET_HWND).expect_err("another window");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(error.message.contains("Another window"));
}

#[test]
fn a_win32_hit_of_another_window_is_covered() {
    let hit = identity(
        (Some(TARGET_PID), None),
        (Some(OTHER_HWND), Some(TARGET_PID)),
    );
    let error = admit_hit(hit, TARGET_PID, TARGET_HWND).expect_err("another window");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(error.message.contains("Another window"));
}

#[test]
fn a_win32_hit_of_another_application_is_covered() {
    let hit = identity((Some(TARGET_PID), None), (Some(OTHER_HWND), Some(9)));
    let error = admit_hit(hit, TARGET_PID, TARGET_HWND).expect_err("another application");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(error.message.contains("Another application"));
}

#[test]
fn an_unestablished_owner_is_not_covered() {
    let hit = identity((Some(TARGET_PID), None), (None, None));
    let error = admit_hit(hit, TARGET_PID, TARGET_HWND).expect_err("unestablished");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(error.message.contains("could not be established"));
    assert!(!error.message.contains("covers"));
}

fn menu_declaration() -> DeclaredEffect {
    DeclaredEffect {
        effect: Effect::FocusSteal,
        kind: "shows_menu",
    }
}

#[test]
fn a_window_click_that_declares_a_menu_is_refused_unsent_and_presses_nothing() {
    let pressed = Cell::new(0);
    let press = || {
        pressed.set(pressed.get() + 1);
        Ok(())
    };

    let error = gated(
        InteractionPolicy::headless(),
        Some(menu_declaration()),
        press,
    )
    .expect_err("headless refusal");

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.as_ref().expect("details");
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("shows_menu"));
    assert_eq!(pressed.get(), 0);

    gated(InteractionPolicy::headed(), Some(menu_declaration()), press).expect("headed press");
    assert_eq!(pressed.get(), 1);
}
