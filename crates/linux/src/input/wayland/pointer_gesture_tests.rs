use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, DragParams, ErrorCode, MouseButton, Point,
};

use super::*;
use crate::input::held_journal::HeldJournal;
use crate::input::held_journal::edges::EdgeLedger;
use crate::input::held_scope::HeldScope;
use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::drag_plan::plan_drag;
use crate::input::mouse::pointer_plan::plan_click;
use crate::input::mouse::wheel_plan::plan_wheel;
use crate::input::wayland::edge_send::drive;
use crate::input::wayland::sink::{Emitted, SinkNeed, WaylandSink};
use crate::system::display::wayland_outputs::OutputInfo;
use crate::system::test_support::scratch_dir::ScratchDir;

fn layout() -> OutputLayout {
    let output = |name: &str, x| OutputInfo {
        name: name.into(),
        x,
        y: 0,
        width: 1000,
        height: 800,
        scale: 1.0,
        transform: 0,
    };
    OutputLayout {
        outputs: vec![output("A", 0), output("B", 1000)],
        positioned: true,
    }
}

fn edges(batches: &[Batch]) -> Vec<Vec<Edge>> {
    batches.iter().map(|batch| batch.edges.clone()).collect()
}

fn motion(output: &str, x: f64, y: f64) -> Edge {
    Edge::MotionAbsolute {
        output: output.into(),
        x,
        y,
    }
}

#[test]
fn a_click_is_a_motion_with_a_round_trip_then_a_press_and_a_release_in_output_coordinates() {
    let plan = plan_click(
        &Keymap::default(),
        Point { x: 1100.0, y: 40.0 },
        &MouseButton::Right,
        1,
        &[],
    )
    .unwrap();
    let (output, batches) = batches_of(&layout(), &[plan], &[]).unwrap();
    assert_eq!(output, "B");
    assert_eq!(
        edges(&batches),
        [
            vec![motion("B", 100.0, 40.0), Edge::Sync],
            vec![Edge::Button {
                code: 273,
                down: true
            }],
            vec![Edge::Button {
                code: 273,
                down: false
            }],
        ]
    );
    assert_eq!(batches[0].settle, ENTER_SETTLE);
    assert!(batches[1].settle > Duration::ZERO);
}

#[test]
fn a_wheel_turn_is_one_axis_step_per_click_with_the_wayland_sign() {
    let at = Point { x: 10.0, y: 10.0 };
    let plans = plan_wheel(&Keymap::default(), at, 1.0, -2.0, &[]).unwrap();
    let (_, batches) = batches_of(&layout(), &plans, &[]).unwrap();
    let axes: Vec<Edge> = edges(&batches)
        .into_iter()
        .flatten()
        .filter(|edge| matches!(edge, Edge::Axis { .. }))
        .collect();
    assert_eq!(
        axes,
        [
            Edge::Axis { dx: 0.0, dy: 1.0 },
            Edge::Axis { dx: 0.0, dy: 1.0 },
            Edge::Axis { dx: 1.0, dy: 0.0 },
        ]
    );
    assert!(
        !edges(&batches)
            .iter()
            .flatten()
            .any(|edge| matches!(edge, Edge::Button { .. }))
    );
}

#[test]
fn a_drag_holds_the_button_across_its_moves_and_releases_last() {
    let params = DragParams {
        from: Point { x: 100.0, y: 100.0 },
        to: Point { x: 300.0, y: 200.0 },
        duration_ms: Some(100),
        drop_delay_ms: Some(0),
    };
    let plan = plan_drag(&params, Deadline::after(10_000).unwrap()).unwrap();
    let (_, batches) = batches_of(&layout(), &[plan], &[]).unwrap();
    let flat: Vec<Edge> = edges(&batches).into_iter().flatten().collect();
    let down = flat
        .iter()
        .position(|e| matches!(e, Edge::Button { down: true, .. }))
        .unwrap();
    let up = flat
        .iter()
        .position(|e| matches!(e, Edge::Button { down: false, .. }))
        .unwrap();
    assert!(down < up && up == flat.len() - 1);
    assert!(
        flat[down + 1..up]
            .iter()
            .all(|e| matches!(e, Edge::MotionAbsolute { .. }))
    );
    assert_eq!(flat[up - 1], motion("A", 300.0, 200.0));
}

#[test]
fn a_gesture_that_crosses_outputs_is_refused_before_any_edge() {
    let params = DragParams {
        from: Point { x: 900.0, y: 100.0 },
        to: Point {
            x: 1100.0,
            y: 100.0,
        },
        duration_ms: Some(100),
        drop_delay_ms: Some(0),
    };
    let plan = plan_drag(&params, Deadline::after(10_000).unwrap()).unwrap();
    let error = batches_of(&layout(), &[plan], &[]).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

struct LosesAfterTheDown {
    pressed: bool,
    failed: bool,
    sent: Vec<Edge>,
}

impl WaylandSink for LosesAfterTheDown {
    fn open(&mut self, _: &SinkNeed, _: Deadline) -> Result<HeldScope, AdapterError> {
        unreachable!("drive does not open")
    }

    fn emit(&mut self, batch: &[Edge], _: Deadline) -> Result<Emitted, AdapterError> {
        if self.pressed && !self.failed {
            self.failed = true;
            return Err(AdapterError::new(
                ErrorCode::ActionFailed,
                "The Wayland socket broke",
            ));
        }
        self.pressed |= batch.iter().any(Edge::is_press);
        self.sent.extend_from_slice(batch);
        Ok(Emitted::Sent)
    }

    fn finish(&mut self, _: bool, _: Deadline) -> Result<(), AdapterError> {
        Ok(())
    }
}

#[test]
fn a_loss_after_the_down_edge_reports_a_started_delivery_and_releases_the_button() {
    let params = DragParams {
        from: Point { x: 100.0, y: 100.0 },
        to: Point { x: 300.0, y: 200.0 },
        duration_ms: Some(100),
        drop_delay_ms: Some(0),
    };
    let plan = plan_drag(&params, Deadline::after(10_000).unwrap()).unwrap();
    let (_, batches) = batches_of(&layout(), &[plan], &[]).unwrap();
    let dir = ScratchDir::new("pointer-loss");
    let scope = HeldScope {
        transport: "t".into(),
        endpoint: "e".into(),
        peer: "p".into(),
        seat: "s".into(),
    };
    let journal = HeldJournal::open(Some(dir.path()), scope).unwrap();
    journal.arm().unwrap();
    let mut ledger = EdgeLedger::new(journal);
    let mut sink = LosesAfterTheDown {
        pressed: false,
        failed: false,
        sent: Vec::new(),
    };
    let error = drive(
        &mut sink,
        &batches,
        &mut ledger,
        &mut || Ok(()),
        Deadline::after(10_000).unwrap(),
    )
    .unwrap_err();
    assert_ne!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        true
    );
    assert!(sink.sent.contains(&Edge::Button {
        code: 272,
        down: false
    }));
}

fn ctrl_click() -> Vec<Batch> {
    let plan = plan_click(
        &Keymap::default(),
        Point { x: 100.0, y: 40.0 },
        &MouseButton::Left,
        1,
        &[],
    )
    .unwrap();
    batches_of(&layout(), &[plan], &[agent_desktop_core::Modifier::Ctrl])
        .unwrap()
        .1
}

#[test]
fn a_held_modifier_is_a_key_down_before_the_motion_and_a_key_up_after_the_release() {
    let flat: Vec<Edge> = edges(&ctrl_click()).into_iter().flatten().collect();
    let ctrl = |down| Edge::Key {
        keysym: 0xffe3,
        down,
    };
    assert_eq!(flat.first(), Some(&ctrl(true)));
    assert_eq!(flat.last(), Some(&ctrl(false)));
    assert!(matches!(flat[1], Edge::MotionAbsolute { .. }));
}

#[test]
fn a_failure_after_the_modifier_down_releases_the_modifier() {
    let dir = ScratchDir::new("pointer-mod");
    let scope = HeldScope {
        transport: "t".into(),
        endpoint: "e".into(),
        peer: "p".into(),
        seat: "s".into(),
    };
    let journal = HeldJournal::open(Some(dir.path()), scope).unwrap();
    journal.arm().unwrap();
    let mut ledger = EdgeLedger::new(journal);
    let mut sink = LosesAfterTheDown {
        pressed: false,
        failed: false,
        sent: Vec::new(),
    };
    let error = drive(
        &mut sink,
        &ctrl_click(),
        &mut ledger,
        &mut || Ok(()),
        Deadline::after(10_000).unwrap(),
    )
    .unwrap_err();
    assert_ne!(error.disposition, DeliverySemantics::not_delivered());
    assert!(!error.message.contains("keyboard"));
    assert!(sink.sent.contains(&Edge::Key {
        keysym: 0xffe3,
        down: false
    }));
}

#[test]
fn a_modifier_only_plan_types_no_key_and_a_letter_does() {
    use crate::input::wayland::edge_report::types_keys;
    assert!(!types_keys(&ctrl_click()));
    let letter = Batch::of(
        vec![Edge::Key {
            keysym: 0x61,
            down: true,
        }],
        Duration::ZERO,
    );
    assert!(types_keys(&[letter]));
}
