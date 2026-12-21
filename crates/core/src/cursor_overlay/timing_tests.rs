use super::{rest_is_due, rest_wait};
use crate::{CURSOR_IDLE_REST_MS, CursorOverlayConfig, CursorOverlayControl};
use std::time::Duration;

#[test]
fn rest_is_due_for_every_rest_and_elapsed_pair() {
    for rest in [0, 1, CURSOR_IDLE_REST_MS] {
        for elapsed in [0, rest.saturating_sub(1), rest, rest + 1] {
            let due = rest_is_due(rest, Duration::from_millis(elapsed));
            assert_eq!(due, rest != 0 && elapsed >= rest, "{rest} {elapsed}");
        }
    }
}

#[test]
fn rest_wait_ends_when_the_rest_is_due_and_is_capped() {
    let most = Duration::from_millis(1_500);
    let ms = Duration::from_millis;
    assert_eq!(rest_wait(500, ms(100), most), ms(400));
    assert_eq!(rest_wait(500, ms(900), most), Duration::ZERO);
    assert_eq!(rest_wait(6_000, Duration::ZERO, most), most);
    assert_eq!(rest_wait(0, Duration::ZERO, most), most);
}

#[test]
fn rest_ms_defaults_stays_out_of_json_and_round_trips() {
    let config = CursorOverlayConfig::enabled(None, 6).unwrap();
    assert_eq!(config.rest_ms(), CURSOR_IDLE_REST_MS);
    assert!(!serde_json::to_string(&config).unwrap().contains("rest_ms"));
    let tuned = config.with_rest_ms(0);
    let json = serde_json::to_string(&tuned).unwrap();
    assert!(json.contains("\"rest_ms\":0"));
    assert_eq!(
        serde_json::from_str::<CursorOverlayConfig>(&json).unwrap(),
        tuned
    );
}

#[test]
fn a_control_carries_its_rest_ms() {
    let control = CursorOverlayControl::enable("s1".to_owned(), Default::default());
    assert_eq!(control.rest_ms(), Some(CURSOR_IDLE_REST_MS));
    let tuned = control.with_rest_ms(500);
    assert_eq!(tuned.rest_ms(), Some(500));
    let json = serde_json::to_string(&tuned).unwrap();
    assert_eq!(
        serde_json::from_str::<CursorOverlayControl>(&json).unwrap(),
        tuned
    );
    assert_eq!(CursorOverlayControl::hide("s1".to_owned()).rest_ms(), None);
}
