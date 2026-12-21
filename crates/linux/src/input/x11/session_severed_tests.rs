use std::time::Duration;

use agent_desktop_core::Deadline;

use super::{CallEnv, run_journaled};
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::x11::seam_log_tests::scratch_root;
use crate::input::x11::wire_hooks_tests::sever_before_edge;
use crate::input::x11::xtest_sink::XtestSink;
use crate::system::x11::seam::Seam;

#[test]
fn a_connection_lost_after_the_first_key_edge_is_unknown_delivery_with_one_connection_tried() {
    let seam = Seam::start();
    let display = seam.server.display.clone();
    let deadline = Deadline::after(15_000).expect("a deadline");
    let plan = Plan {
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
        receiver: None,
    };
    let opened = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counter = std::sync::Arc::clone(&opened);

    let error = run_journaled(
        move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            XtestSink::connect(&display, deadline, Duration::from_secs(30))
                .map(|sink| sink.on_wire(sever_before_edge(2)))
        },
        vec![plan],
        &mut || Ok(()),
        CallEnv {
            deadline,
            journal_root: Some(scratch_root()),
            slot: std::sync::Arc::default(),
            release_on_signal: false,
            lease: None,
        },
    )
    .expect_err("the connection was cut");

    assert_ne!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        true
    );
    assert_eq!(opened.load(std::sync::atomic::Ordering::SeqCst), 1);
}
