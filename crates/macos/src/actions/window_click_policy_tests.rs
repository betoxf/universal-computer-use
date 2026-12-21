use super::*;
use agent_desktop_core::{DeliverySemantics, ErrorCode, MouseEventKind, Point};
use std::cell::Cell;

fn effects(shows_menu: bool, declared: Option<DeclaredEffect>) -> ClickForeground {
    ClickForeground {
        shows_menu,
        declared,
    }
}

fn focus_steal(kind: &'static str) -> Option<DeclaredEffect> {
    Some(DeclaredEffect {
        effect: Effect::FocusSteal,
        kind,
    })
}

fn click(button: MouseButton, modifiers: Vec<Modifier>) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Click { count: 1 },
        point: Point { x: 10.0, y: 20.0 },
        button,
        modifiers,
    }
}

fn deadline() -> Deadline {
    Deadline::standard().unwrap()
}

#[test]
fn a_headless_right_click_is_refused_unsent_before_the_pid_rung() {
    let sent = Cell::new(0);

    let error = deliver_pid_click(effects(true, None), InteractionPolicy::headless(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap_err();

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("shows_menu"));
    assert_eq!(sent.get(), 0);
}

#[test]
fn a_headed_right_click_reaches_the_pid_rung() {
    let sent = Cell::new(0);

    deliver_pid_click(effects(true, None), InteractionPolicy::headed(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap();

    assert_eq!(sent.get(), 1);
}

#[test]
fn a_headless_ctrl_left_click_is_refused_as_a_context_menu() {
    let deadline = deadline();
    for modifier in [Modifier::Ctrl, Modifier::LeftCtrl, Modifier::RightCtrl] {
        let event = click(MouseButton::Left, vec![modifier]);
        let sent = Cell::new(0);
        let read = ClickForeground::read(&event, None, InteractionPolicy::headless(), deadline);

        let error = deliver_pid_click(read.unwrap(), InteractionPolicy::headless(), || {
            sent.set(sent.get() + 1);
            Ok(())
        })
        .unwrap_err();

        assert_eq!(error.code, ErrorCode::PolicyDenied);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        let details = error.details.as_ref().unwrap();
        assert_eq!(details["foreground_effect"], serde_json::json!(true));
        assert_eq!(details["kind"], serde_json::json!("shows_menu"));
        assert_eq!(sent.get(), 0);

        let headed = ClickForeground::read(&event, None, InteractionPolicy::headed(), deadline);
        deliver_pid_click(headed.unwrap(), InteractionPolicy::headed(), || {
            sent.set(sent.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(sent.get(), 1);
    }
}

#[test]
fn a_headless_click_on_an_unreadable_target_is_refused_unsent() {
    let deadline = deadline();
    let event = click(MouseButton::Left, Vec::new());
    let sent = Cell::new(0);
    let read = ClickForeground::read(&event, None, InteractionPolicy::headless(), deadline);

    let error = deliver_pid_click(read.unwrap(), InteractionPolicy::headless(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap_err();

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("opens_dialog"));
    assert_eq!(sent.get(), 0);

    let headed = ClickForeground::read(&event, None, InteractionPolicy::headed(), deadline);
    deliver_pid_click(headed.unwrap(), InteractionPolicy::headed(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(sent.get(), 1);
}

#[test]
fn a_declared_foreground_effect_refuses_unsent_without_the_pid_rung() {
    let sent = Cell::new(0);
    let declared = effects(false, focus_steal("opens_dialog"));

    let error = deliver_pid_click(declared, InteractionPolicy::headless(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap_err();

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.as_ref().unwrap();
    assert_eq!(details["foreground_effect"], serde_json::json!(true));
    assert_eq!(details["kind"], serde_json::json!("opens_dialog"));
    assert_eq!(sent.get(), 0);
    assert!(deliver_pid_click(declared, InteractionPolicy::headed(), || Ok(())).is_ok());
}

#[test]
fn a_click_that_declares_nothing_is_admitted_headless() {
    let sent = Cell::new(0);

    deliver_pid_click(effects(false, None), InteractionPolicy::headless(), || {
        sent.set(sent.get() + 1);
        Ok(())
    })
    .unwrap();

    assert_eq!(sent.get(), 1);
}
