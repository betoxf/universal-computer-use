use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::input::deliver::Delivery;
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::x11::seam_log_tests::{Logged, Recorded, roomy};
use crate::input::x11::wire_hooks_tests::{activate_on_focus_read, count_focus_reads};
use agent_desktop_core::{AdapterError, DeliverySemantics};

fn keys_for(client: Option<u32>) -> Vec<Plan> {
    vec![Plan {
        steps: vec![
            Step::Key {
                code: 38,
                down: true,
            },
            Step::Key {
                code: 38,
                down: false,
            },
        ],
        release_origin: None,
        receiver: client,
    }]
}

struct Windows {
    logged: Logged,
    client: u32,
    other: u32,
}

fn windows() -> Windows {
    let logged = Logged::start();
    let client = logged.seam.window(std::process::id());
    let other = logged.seam.window(std::process::id());
    logged.watch(client);
    logged.watch(other);
    Windows {
        logged,
        client,
        other,
    }
}

fn run(
    world: &Windows,
    plans: Vec<Plan>,
    hook: Option<crate::input::x11::xtest_sink::WireHook>,
) -> Result<Delivery, AdapterError> {
    world.logged.run(plans, &mut || Ok(()), roomy(), None, hook)
}

fn keys_seen(world: &Windows) -> bool {
    world
        .logged
        .events()
        .iter()
        .any(|event| matches!(event, Recorded::Key(38, _)))
}

#[test]
fn a_window_that_does_not_hold_the_focus_before_the_burst_gets_no_key() {
    let world = windows();
    world.logged.activate(world.other);

    let error = run(&world, keys_for(Some(world.client)), None).expect_err("another is active");

    assert_eq!(error.details.as_ref().unwrap()["check"], "window_active");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(!keys_seen(&world));
}

#[test]
fn a_focus_that_moves_away_after_the_burst_is_receiver_changed_and_uncertain() {
    let world = windows();
    world.logged.activate(world.client);
    let moves_away = activate_on_focus_read(&world.logged, 2, world.other);

    let error = run(&world, keys_for(Some(world.client)), Some(moves_away))
        .expect_err("the receiver changed");

    assert_eq!(error.details.as_ref().unwrap()["cause"], "receiver_changed");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    assert!(
        world
            .logged
            .events()
            .iter()
            .any(|event| matches!(event, Recorded::Key(38, true)))
    );
}

#[test]
fn a_window_that_keeps_the_focus_through_the_burst_is_delivered() {
    let world = windows();
    world.logged.activate(world.client);

    let delivery =
        run(&world, keys_for(Some(world.client)), None).expect("the window held the focus");

    assert_eq!(delivery.delivered_events, 2);
}

#[test]
fn a_plan_with_no_named_receiver_reads_no_focus() {
    let world = windows();
    let reads = Arc::new(AtomicU32::new(0));

    run(
        &world,
        keys_for(None),
        Some(count_focus_reads(Arc::clone(&reads))),
    )
    .expect("an app scoped burst");

    assert_eq!(reads.load(Ordering::SeqCst), 0);
}
