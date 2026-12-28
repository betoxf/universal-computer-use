use super::{SettleState, SettleStep};
use std::time::Duration;

fn beat(state: &mut SettleState, probe: Option<usize>) -> Duration {
    match state.observe(probe) {
        SettleStep::ProbeAfter(delay) => delay,
        SettleStep::Ready => panic!("an unsettled surface must not settle: {probe:?}"),
    }
}

#[test]
fn an_unpopulated_surface_climbs_the_backoff_and_never_settles() {
    let mut state = SettleState::new();
    let expected = [15_u64, 25, 40, 60, 100, 100, 100];

    for milliseconds in expected {
        assert_eq!(beat(&mut state, None), Duration::from_millis(milliseconds));
    }
}

#[test]
fn a_populated_surface_settles_after_one_confirmation_at_the_same_count() {
    let mut state = SettleState::new();

    assert_eq!(beat(&mut state, Some(3)), Duration::from_millis(20));
    assert_eq!(state.observe(Some(3)), SettleStep::Ready);
}

#[test]
fn a_surface_still_growing_waits_until_its_count_stabilizes() {
    let mut state = SettleState::new();

    assert_eq!(beat(&mut state, Some(2)), Duration::from_millis(20));
    assert_eq!(beat(&mut state, Some(5)), Duration::from_millis(20));
    assert_eq!(beat(&mut state, Some(9)), Duration::from_millis(20));
    assert_eq!(state.observe(Some(9)), SettleStep::Ready);
}

#[test]
fn a_surface_that_shrinks_is_not_settled_by_its_previous_count() {
    let mut state = SettleState::new();

    assert_eq!(beat(&mut state, Some(5)), Duration::from_millis(20));
    assert_eq!(beat(&mut state, Some(3)), Duration::from_millis(20));
    assert_eq!(state.observe(Some(3)), SettleStep::Ready);
}

#[test]
fn a_probe_that_loses_the_surface_returns_to_the_backoff() {
    let mut state = SettleState::new();

    assert_eq!(beat(&mut state, Some(4)), Duration::from_millis(20));
    assert_eq!(beat(&mut state, None), Duration::from_millis(15));
    assert_eq!(beat(&mut state, None), Duration::from_millis(25));
    assert_eq!(beat(&mut state, Some(4)), Duration::from_millis(20));
    assert_eq!(state.observe(Some(4)), SettleStep::Ready);
}

#[test]
fn a_zero_child_counts_as_unpopulated() {
    let mut state = SettleState::new();

    assert_eq!(beat(&mut state, Some(0)), Duration::from_millis(15));
    assert_eq!(beat(&mut state, Some(0)), Duration::from_millis(25));
}
