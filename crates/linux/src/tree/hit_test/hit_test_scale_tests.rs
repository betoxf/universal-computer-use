use super::*;
use crate::tree::placement::transform::Quarter;

fn scaled_facts(frame_extents: Option<Extents>) -> Facts {
    let mut facts = gtk4_facts();
    facts.window = rect(100, 100, 200, 100);
    facts.screen = rect(0, 0, 200, 100);
    facts.frame.global_position = false;
    facts.frame.extents = frame_extents;
    facts
}

fn scaled_windowing(origin: (i32, i32), steps: u8) -> Windowing {
    Windowing {
        scale: Quarter::new(steps),
        ..windowing(origin, vec![])
    }
}

#[test]
fn a_scaled_window_is_hit_in_window_coordinates_from_physical_points() {
    let origin = (60, 60);
    let point = (origin.0 + 300, origin.1 + 300);
    let mut scaled = World::new(
        scaled_facts(Some(rect(0, 0, 400, 300))),
        Some(scaled_windowing(origin, 8)),
    );
    reaching(&mut scaled);
    assert_eq!(test(&mut scaled, point), HitTestResult::ReachesTarget);
    assert_eq!(scaled.nodes.points.first(), Some(&(150, 150)));

    let mut unscaled = World::new(scaled_facts(None), Some(windowing(origin, vec![])));
    reaching(&mut unscaled);
    assert_eq!(test(&mut unscaled, point), HitTestResult::Unknown);
}

#[test]
fn a_scaled_window_refuses_a_point_beyond_the_scaled_target() {
    let origin = (60, 60);
    let mut world = World::new(
        scaled_facts(Some(rect(0, 0, 400, 300))),
        Some(scaled_windowing(origin, 8)),
    );
    reaching(&mut world);
    assert_eq!(
        test(&mut world, (origin.0 + 601, origin.1 + 300)),
        HitTestResult::Unknown
    );
    assert_eq!(
        test(&mut world, (origin.0 + 199, origin.1 + 300)),
        HitTestResult::Unknown
    );
}

#[test]
fn an_xwayland_window_is_never_proved_clear_of_native_windows_above_it() {
    let origin = (60, 60);
    let point = (origin.0 + 300, origin.1 + 300);
    let mut native = World::new(
        scaled_facts(Some(rect(0, 0, 400, 300))),
        Some(scaled_windowing(origin, 8)),
    );
    reaching(&mut native);
    assert_eq!(test(&mut native, point), HitTestResult::ReachesTarget);
    let mut xwayland = World::new(
        scaled_facts(Some(rect(0, 0, 400, 300))),
        Some(Windowing {
            xwayland: true,
            ..scaled_windowing(origin, 8)
        }),
    );
    reaching(&mut xwayland);
    assert_eq!(test(&mut xwayland, point), HitTestResult::Unknown);
}
