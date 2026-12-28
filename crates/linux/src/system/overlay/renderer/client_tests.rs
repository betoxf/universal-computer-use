use agent_desktop_core::{CursorOverlayConfig, CursorOverlayInstruction, CursorPhase, Point};

use super::*;

fn present(phase: CursorPhase) -> CursorOverlayControl {
    let config = CursorOverlayConfig::enabled(None, 8).unwrap();
    let instruction = CursorOverlayInstruction::new(Point { x: 1.0, y: 2.0 }, &config, false)
        .unwrap()
        .with_phase(phase);
    CursorOverlayControl::present("s".into(), instruction)
}

#[test]
fn only_a_control_that_draws_may_start_a_renderer() {
    let id = || "s".to_owned();
    let drawing = [
        CursorOverlayControl::enable(id(), Default::default()),
        present(CursorPhase::Travel),
        present(CursorPhase::Drag),
        present(CursorPhase::Effect),
        present(CursorPhase::Caret),
    ];
    for control in drawing {
        assert!(may_start(&control), "{control:?}");
    }
    let quiet = [
        CursorOverlayControl::disable(id()),
        CursorOverlayControl::hide(id()),
        CursorOverlayControl::show(id()),
        present(CursorPhase::CaretFollow),
    ];
    for control in quiet {
        assert!(!may_start(&control), "{control:?}");
    }
}

#[test]
fn a_retired_answer_asks_for_a_new_renderer_while_a_plain_refusal_does_not() {
    assert!(retired(&serde_json::json!({
        "ok": false,
        "message": "refused",
        "retired": true
    })));
    assert!(!retired(&serde_json::json!({
        "ok": false,
        "message": "refused"
    })));
    assert!(!retired(&serde_json::json!({"ok": true})));
}

#[test]
fn an_answer_reports_the_renderer_message_it_failed_with() {
    assert!(answered(&serde_json::json!({"ok": true})).is_ok());
    let error = answered(&serde_json::json!({"ok": false, "message": "no display"}))
        .expect_err("a refused control is an error");
    assert_eq!(error.message, "no display");
    let default = answered(&serde_json::json!({"ok": false}))
        .expect_err("a refused control without a message is an error");
    assert!(default.message.contains("refused the control"));
}
