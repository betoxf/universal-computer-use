use super::*;
use crate::system::display::wayland_outputs::OutputInfo;

fn at(name: &str, x: i32, y: i32) -> OutputInfo {
    OutputInfo {
        name: name.into(),
        x,
        y,
        width: 100,
        height: 100,
        scale: 1.5,
        transform: 0,
    }
}

fn layout(outputs: Vec<OutputInfo>, positioned: bool) -> OutputLayout {
    OutputLayout {
        outputs,
        positioned,
    }
}

fn primaries(outputs: Vec<OutputInfo>) -> Vec<bool> {
    monitors(&layout(outputs, true))
        .expect("a positioned layout answers")
        .iter()
        .map(|monitor| monitor.primary)
        .collect()
}

#[test]
fn primary_is_the_origin_else_left_most_then_top_most() {
    assert_eq!(
        primaries(vec![at("a", 100, 0), at("b", 0, 0)]),
        [false, true]
    );
    assert_eq!(
        primaries(vec![at("a", -100, 0), at("b", 0, 0)]),
        [false, true]
    );
    assert_eq!(
        primaries(vec![at("a", 300, 0), at("b", 100, 50), at("c", 100, 20)]),
        [false, false, true]
    );
}

#[test]
fn a_monitor_carries_the_output_rectangle_scale_and_name() {
    let found = monitors(&layout(vec![at("DP-9", -1920, 40)], true)).expect("answers");
    let [monitor] = found.as_slice() else {
        panic!("one output: {found:?}")
    };
    assert_eq!(
        (monitor.x, monitor.y, monitor.width, monitor.height),
        (-1920, 40, 100, 100)
    );
    assert!((monitor.scale - 1.5).abs() < 1e-9);
    assert_eq!(monitor.connectors, ["DP-9"]);
}

#[test]
fn a_layout_without_logical_positions_is_no_answer() {
    assert_eq!(monitors(&layout(vec![at("a", 0, 0)], false)), None);
}
