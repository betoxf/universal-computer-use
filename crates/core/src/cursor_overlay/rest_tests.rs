use super::{
    CURSOR_IDLE_REST_MS, CursorOverlayConfig, CursorOverlayControl, CursorOverlayInstruction,
    OverlayVisibility, RestState,
};
use crate::Point;
use std::time::Duration;

fn rest(rest_ms: u64) -> RestState {
    RestState::with_rest_ms(rest_ms)
}

fn present(rest_ms: u64) -> CursorOverlayControl {
    let config = CursorOverlayConfig::enabled(None, 6).unwrap();
    let instruction =
        CursorOverlayInstruction::new(Point { x: 10.0, y: 20.0 }, &config, false).unwrap();
    CursorOverlayControl::present("run-1".to_owned(), instruction).with_rest_ms(rest_ms)
}

#[test]
fn a_hide_takes_the_overlay_off_screen_and_leaves_nothing_to_time() {
    let mut state = rest(1);
    assert!(!state.observe(&CursorOverlayControl::hide("run-1".to_owned())));
    assert_eq!(state.visibility(), OverlayVisibility::Hidden);
    std::thread::sleep(Duration::from_millis(3));
    assert!(
        !state.is_due(),
        "a hidden overlay is never brought back by an idle tick"
    );
    let tick = Duration::from_millis(1_500);
    assert_eq!(state.wait(tick), tick, "no busy wake while hidden");
}

#[test]
fn a_disable_takes_the_overlay_off_screen_too() {
    let mut state = rest(1);
    state.rest();
    assert!(!state.observe(&CursorOverlayControl::disable("run-1".to_owned())));
    assert!(state.is_off_screen());
    state.restart();
    assert!(!state.is_due(), "a restart cannot revive a hidden overlay");
}

#[test]
fn a_show_brings_a_hidden_overlay_back() {
    let mut state = rest(50);
    state.observe(&CursorOverlayControl::hide("run-1".to_owned()));
    assert!(state.observe(&CursorOverlayControl::show("run-1".to_owned())));
    assert_eq!(state.visibility(), OverlayVisibility::Visible);
    assert!(!state.observe(&CursorOverlayControl::show("run-1".to_owned())));
}

#[test]
fn a_rested_overlay_is_woken_by_a_control_that_draws() {
    let mut state = rest(1);
    state.rest();
    assert!(state.observe(&present(1)));
    assert_eq!(state.visibility(), OverlayVisibility::Visible);
    std::thread::sleep(Duration::from_millis(3));
    assert!(state.is_due());
}

#[test]
fn a_control_that_draws_adopts_the_rest_time_it_carries() {
    let mut state = rest(CURSOR_IDLE_REST_MS);
    state.observe(&present(1));
    std::thread::sleep(Duration::from_millis(3));
    assert!(
        state.is_due(),
        "the rest time a control carries replaces the session's"
    );
}

#[test]
fn only_controls_that_draw_wake_the_overlay() {
    assert!(CursorOverlayControl::enable("run-1".to_owned(), Default::default()).wakes_overlay());
    assert!(present(CURSOR_IDLE_REST_MS).wakes_overlay());
    assert!(CursorOverlayControl::show("run-1".to_owned()).wakes_overlay());
    assert!(!CursorOverlayControl::hide("run-1".to_owned()).wakes_overlay());
    assert!(!CursorOverlayControl::disable("run-1".to_owned()).wakes_overlay());
}

#[test]
fn an_idle_wait_stops_at_the_rest_time_and_waits_out_an_off_screen_overlay() {
    let tick = Duration::from_millis(1_500);
    let mut state = rest(600);
    let until_rest = state.wait(tick);
    assert!(until_rest <= Duration::from_millis(600), "{until_rest:?}");
    assert!(until_rest > Duration::from_millis(300), "{until_rest:?}");
    assert_eq!(
        state.wait(Duration::from_millis(40)),
        Duration::from_millis(40)
    );
    state.observe(&CursorOverlayControl::hide("run-1".to_owned()));
    assert_eq!(state.wait(tick), tick);
}
