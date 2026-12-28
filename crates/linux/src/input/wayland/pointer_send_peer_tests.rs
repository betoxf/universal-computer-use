use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, DisplayInfo, ErrorCode, MouseButton, MouseEvent,
    MouseEventKind, Point, Rect,
};

use super::send;
use crate::input::wayland::mutter_peer::run as scripted;
use crate::input::wayland::sink::SinkKind;

const TEST: &str = "input::wayland::pointer_send::peer_tests::";

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

fn details(error: &AdapterError) -> &serde_json::Value {
    error.details.as_ref().expect("delivery details")
}

fn run(
    name: &str,
    configure: impl FnOnce(&crate::input::wayland::mutter_peer::Script),
    check: impl FnOnce(&crate::tree::test_support::atspi_seam::Scene),
    judge: impl FnOnce(&crate::input::wayland::mutter_peer::Script),
) {
    scripted(&format!("{TEST}{name}"), configure, check, judge);
}

fn click() -> (MouseEvent, [DisplayInfo; 1]) {
    let event = MouseEvent {
        point: Point { x: 677., y: 71. },
        button: MouseButton::Left,
        kind: MouseEventKind::Click { count: 1 },
        modifiers: Vec::new(),
    };
    let display = DisplayInfo {
        id: "DP-1".into(),
        bounds: Rect {
            x: 600.,
            y: 50.,
            width: 1280.,
            height: 800.,
        },
        is_primary: true,
        scale: 1.,
    };
    (event, [display])
}

fn shell_click_allowing(gates: usize) -> Result<(), AdapterError> {
    let (event, displays) = click();
    let mut seen = 0;
    send(
        SinkKind::RemoteDesktop,
        &event,
        &displays,
        &mut || {
            seen += 1;
            if seen <= gates {
                return Ok(());
            }
            Err(
                AdapterError::new(ErrorCode::ActionFailed, "sibling overlap")
                    .with_disposition(DeliverySemantics::not_delivered()),
            )
        },
        live(),
    )
    .map(|_| ())
}

fn session_to_motion() -> Vec<String> {
    [
        "CreateSession",
        "ScreenCast.CreateSession",
        "RecordMonitor:DP-1",
        "Start",
        "absolute:/org/gnome/Mutter/ScreenCast/Stream/u1:77:21",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn a_shell_click_moves_presses_and_releases_behind_two_gates_and_ends_its_session() {
    run(
        "a_shell_click_moves_presses_and_releases_behind_two_gates_and_ends_its_session",
        |_| {},
        |_| shell_click_allowing(2).unwrap(),
        |script| {
            let mut expected = session_to_motion();
            expected.extend(["button:272:down", "button:272:up", "Stop"].map(String::from));
            assert_eq!(script.calls(), expected);
            assert_eq!(script.journal_when("Stop").as_deref(), Some(""));
            assert!(
                script
                    .journal_when("button:272:down")
                    .unwrap()
                    .contains("\"evdev_buttons\":[272]")
            );
        },
    );
}

#[test]
fn a_gate_refusal_before_the_press_keeps_the_motion_and_is_delivered_unverified() {
    run(
        "a_gate_refusal_before_the_press_keeps_the_motion_and_is_delivered_unverified",
        |_| {},
        |_| {
            let error = shell_click_allowing(1).unwrap_err();
            assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
            assert_eq!(details(&error)["physical_delivery_started"], true);
        },
        |script| {
            let mut expected = session_to_motion();
            expected.push("Stop".into());
            assert_eq!(script.calls(), expected);
        },
    );
}

#[test]
fn a_gate_refusal_before_the_motion_sends_nothing() {
    run(
        "a_gate_refusal_before_the_motion_sends_nothing",
        |_| {},
        |_| {
            let error = shell_click_allowing(0).unwrap_err();
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
        |script| {
            let calls = script.calls();
            assert!(!calls.iter().any(|call| call.starts_with("absolute")));
            assert_eq!(calls.last().map(String::as_str), Some("Stop"));
        },
    );
}
