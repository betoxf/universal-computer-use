use super::*;
use agent_desktop_core::{Action, KeyCombo};

use crate::input::held_scope::no_private_runtime;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

fn recordable(_: Option<&str>) -> Result<(), AdapterError> {
    Ok(())
}

fn focus_on(session: &SessionCapabilities, request: &ActionRequest) -> Option<HeadedFocus> {
    headed_focus_on(session, request, recordable).expect("no refusal")
}

#[test]
fn a_headed_action_focuses_nothing_on_wayland_and_keeps_its_focus_on_x11() {
    let set_value = ActionRequest::headed(Action::SetValue("x".into()));
    let click = ActionRequest::headed(Action::Click);
    let wayland = SessionCapabilities::for_test(DesktopTransport::Wayland("/run/w".into()), None);
    assert_eq!(focus_on(&wayland, &set_value), None);
    assert_eq!(focus_on(&wayland, &click), None);
    let x11 = SessionCapabilities::for_test(DesktopTransport::X11Native(":0".into()), None);
    assert_eq!(focus_on(&x11, &set_value), Some(HeadedFocus::Window));
    assert_eq!(focus_on(&x11, &click), Some(HeadedFocus::WindowAndCursor));
}

#[test]
fn a_headed_key_action_that_cannot_record_held_input_is_refused_before_core_activates() {
    let x11 = SessionCapabilities::for_test(DesktopTransport::X11Native(":0".into()), None);
    let combo = KeyCombo {
        key: "a".into(),
        modifiers: Vec::new(),
    };
    let unrecordable = |display: Option<&str>| {
        assert_eq!(display, Some(":0"));
        Err(no_private_runtime())
    };
    for action in [Action::TypeText("hi".into()), Action::PressKey(combo)] {
        let error = headed_focus_on(&x11, &ActionRequest::headed(action), unrecordable)
            .expect_err("no record can be kept");
        assert_eq!(
            error.details.as_ref().expect("details")["cause"],
            "held_input_unrecorded"
        );
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
    for action in [
        Action::Click,
        Action::SetValue("x".into()),
        Action::TypeText(String::new()),
    ] {
        let focus = headed_focus_on(&x11, &ActionRequest::headed(action), unrecordable);
        assert!(focus.is_ok(), "only key actions are refused here");
    }
    let headless = ActionRequest::headless(Action::TypeText("hi".into()));
    assert_eq!(
        headed_focus_on(&x11, &headless, unrecordable).ok(),
        Some(None)
    );
}
