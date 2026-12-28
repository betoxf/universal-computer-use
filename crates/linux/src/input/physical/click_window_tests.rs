use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, MouseButton, Point};

use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::gesture::Gesture;
use crate::input::mouse::pointer_plan::plan_click;
use crate::input::physical::burst_gate::{BurstGate, split_at_move};
use crate::input::plan::Plan;

fn deadline() -> Deadline {
    Deadline::detached_after(30_000).expect("a deadline")
}

fn two_clicks_within(budget: Duration) -> (Vec<Plan>, Option<Duration>) {
    let plan = plan_click(
        &Keymap::default(),
        Point { x: 120.0, y: 210.0 },
        &MouseButton::Left,
        2,
        &[],
    )
    .unwrap();
    let mut gesture = Gesture::clicks(vec![plan]);
    gesture.press_budget = Some(budget);
    (split_at_move(gesture.plans), gesture.press_budget)
}

fn drive(
    plans: &[Plan],
    budget: Option<Duration>,
    gap: Duration,
    mut prove: impl FnMut(Deadline, usize) -> Result<(), AdapterError>,
) -> (usize, Result<(), AdapterError>) {
    let mut gate = BurstGate::new(plans, budget);
    let mut admitted = 0;
    for _ in plans {
        if let Err(error) = gate.admit(deadline(), &mut prove) {
            return (admitted, Err(error));
        }
        admitted += 1;
        std::thread::sleep(gap);
    }
    (admitted, Ok(()))
}

fn pressing_bursts(plans: &[Plan], admitted: usize) -> usize {
    plans[..admitted]
        .iter()
        .filter(|plan| {
            plan.steps
                .iter()
                .any(|step| matches!(step, crate::input::step::Step::Button { down: true, .. }))
        })
        .count()
}

#[test]
fn a_budget_spent_between_two_presses_stops_the_gesture_after_the_first() {
    let (plans, budget) = two_clicks_within(Duration::from_millis(5));
    let (admitted, outcome) = drive(&plans, budget, Duration::from_millis(20), |_, _| Ok(()));
    let error = outcome.expect_err("the hold and the gap outlast the budget");
    let observed = error.details.expect("window evidence");
    assert_eq!(observed["kind"], "multi_click_window");
    assert_eq!(observed["delivered_clicks"], 1);
    assert_eq!(pressing_bursts(&plans, admitted), 1);
}

#[test]
fn a_receiver_check_that_outlasts_the_budget_stops_the_gesture_after_the_first() {
    let (plans, budget) = two_clicks_within(Duration::from_millis(150));
    let mut proofs = 0;
    let (admitted, outcome) = drive(&plans, budget, Duration::ZERO, |check, _| {
        proofs += 1;
        if proofs == 3 {
            std::thread::sleep(Duration::from_millis(400));
        }
        if check.is_expired() {
            Err(check.timeout_error())
        } else {
            Ok(())
        }
    });
    let error = outcome.expect_err("the second check cannot finish inside the budget");
    let observed = error.details.expect("window evidence");
    assert_eq!(observed["kind"], "multi_click_window");
    assert_eq!(observed["delivered_clicks"], 1);
    assert_eq!(pressing_bursts(&plans, admitted), 1);
}

#[test]
fn a_check_inside_the_budget_lets_both_presses_through() {
    let (plans, budget) = two_clicks_within(Duration::from_millis(2_000));
    let mut proofs = 0;
    let (admitted, outcome) = drive(&plans, budget, Duration::ZERO, |_, _| {
        proofs += 1;
        if proofs == 3 {
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    });
    outcome.expect("the second check finished inside the budget");
    assert_eq!(pressing_bursts(&plans, admitted), 2);
}

#[test]
fn a_window_that_moves_between_two_bursts_refuses_the_second_burst() {
    use crate::input::physical::physical_aim::require_aimed_epoch;
    use crate::system::window::surface_share::{SurfaceScope, aimed_epoch, pin_aimed};
    use crate::tree::placement::transform::{Space, Transform};

    let aimed = Transform::at_for_test(8, (100, 100), Space::Window);
    let moved = Transform::at_for_test(8, (140, 100), Space::Window);
    let epoch = aimed.calibration().expect("calibrated").epoch();
    let _scope = SurfaceScope::open();
    pin_aimed(Some(epoch));
    let fresh = [aimed, moved];
    let (plans, budget) = two_clicks_within(Duration::from_secs(5));
    let (admitted, outcome) = drive(&plans, budget, Duration::ZERO, |_, index| {
        let result = require_aimed_epoch(aimed_epoch().as_ref(), Some(&fresh[index]));
        pin_aimed(None);
        pin_aimed(Some(epoch));
        result
    });
    let error = outcome.expect_err("the second burst is aimed through another epoch");
    assert_eq!(
        error.details.expect("details")["kind"],
        "pointer_target_not_visible"
    );
    assert_eq!(pressing_bursts(&plans, admitted), 0);
}
