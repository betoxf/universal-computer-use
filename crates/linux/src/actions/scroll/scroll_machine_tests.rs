use std::time::Duration;

use agent_desktop_core::{AdapterError, ErrorCode};

use super::*;
use crate::actions::before_pointer;
use crate::actions::scroll::scroll_plan::{Axis, BarRange, MAX_WRITES};
use crate::tree::test_support::helpers::rect;

fn stale() -> AdapterError {
    AdapterError::stale_ref_because("Stored ref's element no longer exists")
}

fn cause(error: &AdapterError) -> String {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("cause"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A scripted application and a virtual clock. The machine asks, the world
/// answers from plain records, and a pause advances the clock, so a target
/// that arrives late is an observation sequence and costs no waiting.
struct World {
    now: Duration,
    lease: Duration,
    toolkit: &'static str,
    view: View,
    scroll_to_answer: bool,
    scroll_to_moves: bool,
    scroll_to_calls: usize,
    bar: BarFound,
    range: Option<BarRange>,
    geometry: Geometry,
    latency: Duration,
    writes: Vec<f64>,
    moves_on_write: bool,
    arrival: Option<Duration>,
    bar_axis: Option<Axis>,
    observe_error: bool,
    observe_stale: bool,
    observe_unknown: bool,
    view_stale: bool,
}

impl World {
    fn new(lease_ms: u64) -> Self {
        Self {
            now: Duration::ZERO,
            lease: Duration::from_millis(lease_ms),
            toolkit: "GTK",
            view: View {
                offscreen: Some(true),
                hidden: false,
                window_minimized: false,
                bounds_provable: true,
            },
            scroll_to_answer: false,
            scroll_to_moves: false,
            scroll_to_calls: 0,
            bar: BarFound::Found {
                extents: Some(rect(410, 0, 10, 420)),
            },
            range: Some(BarRange {
                min: 0.0,
                max: 10_482.0,
                current: 0.0,
            }),
            geometry: Geometry {
                target: Some(rect(2, 5526, 420, 22)),
                container: Some(rect(0, 0, 420, 420)),
                frame: Some(rect(0, 0, 420, 420)),
                neighbour: None,
            },
            latency: Duration::from_millis(600),
            writes: Vec::new(),
            moves_on_write: true,
            arrival: None,
            bar_axis: None,
            observe_error: false,
            observe_stale: false,
            observe_unknown: false,
            view_stale: false,
        }
    }

    fn lease_ms(&mut self, lease_ms: u64) {
        self.lease = Duration::from_millis(lease_ms);
    }

    fn arrives_in(&mut self, latency: Duration) {
        self.arrival = Some(self.now + latency);
    }

    fn answer(&mut self, request: Request) -> Reply {
        match request {
            Request::View if self.view_stale => Reply::Failed(stale()),
            Request::View => Reply::View(self.view),
            Request::Toolkit => Reply::Toolkit(ToolkitId {
                name: Some(self.toolkit.to_owned()),
                version: None,
                ..Default::default()
            }),
            Request::Geometry => Reply::Geometry(self.geometry),
            Request::Observe if self.observe_stale => Reply::Failed(stale()),
            Request::Observe if self.observe_error => {
                Reply::Failed(AdapterError::timeout("observation timed out"))
            }
            Request::Observe if self.observe_unknown => Reply::Observed(None),
            Request::Observe => {
                let landed = self.arrival.is_some_and(|at| self.now >= at);
                Reply::Observed(Some(!landed))
            }
            Request::ScrollTo => {
                self.scroll_to_calls += 1;
                if self.scroll_to_moves {
                    self.arrives_in(self.latency);
                }
                Reply::Scrolled(self.scroll_to_answer)
            }
            Request::FindBar(axis) => {
                if self.bar_axis.is_some_and(|only| only != axis) {
                    return Reply::Bar(BarFound::Missing { container: true });
                }
                Reply::Bar(self.bar)
            }
            Request::Range => Reply::Range(self.range),
            Request::Write(value) => {
                self.writes.push(value);
                if self.moves_on_write {
                    self.arrives_in(self.latency);
                }
                Reply::Written
            }
            Request::Pause(span) => {
                self.now += span;
                Reply::Paused
            }
            Request::Done(_) => Reply::Failed(AdapterError::internal("answered a finished scroll")),
        }
    }

    fn run(&mut self) -> Result<bool, AdapterError> {
        let mut machine = Scroller::new(self.lease);
        let mut reply = Reply::Start;
        loop {
            match machine.step(reply, self.now) {
                Request::Done(done) => return done,
                request => reply = self.answer(request),
            }
        }
    }
}

#[test]
fn a_write_realised_at_1_3_seconds_is_a_success_and_not_a_failure_at_0_6() {
    let mut port = World::new(5_000);
    port.latency = Duration::from_millis(1_300);
    port.run().expect("the target arrives within the window");
    assert_eq!(port.writes, vec![5_526.0]);
}

#[test]
fn scroll_to_returning_true_is_never_taken_for_the_target_arriving() {
    let mut port = World::new(10_000);
    port.toolkit = "Chromium";
    port.scroll_to_answer = true;
    port.scroll_to_moves = false;
    port.run().expect("the bar rung moves the target");
    assert_eq!(port.scroll_to_calls, 1);
    assert_eq!(port.writes.len(), 1);
}

#[test]
fn scroll_to_that_moves_the_target_needs_no_bar_write() {
    let mut port = World::new(10_000);
    port.toolkit = "Chromium";
    port.scroll_to_answer = true;
    port.scroll_to_moves = true;
    port.latency = Duration::from_millis(730);
    port.run().expect("scroll_to moves the target");
    assert!(port.writes.is_empty());
}

#[test]
fn scroll_to_answering_false_moves_on_to_the_bar() {
    let mut port = World::new(10_000);
    port.toolkit = "Chromium";
    port.run().expect("the bar moves the target");
    assert_eq!(port.scroll_to_calls, 1);
    assert_eq!(port.writes.len(), 1);
}

#[test]
fn gtk_skips_scroll_to_because_it_never_moves_anything_there() {
    let mut port = World::new(10_000);
    port.run().expect("the bar moves the target");
    assert_eq!(port.scroll_to_calls, 0);
}

#[test]
fn a_target_already_on_screen_with_provable_bounds_is_left_alone() {
    let mut port = World::new(5_000);
    port.view.offscreen = Some(false);
    assert!(!port.run().expect("nothing to do"));
    assert!(port.writes.is_empty());
    assert_eq!(port.scroll_to_calls, 0);
}

#[test]
fn an_on_screen_target_whose_bounds_are_withheld_is_refused_with_the_true_cause() {
    let mut port = World::new(5_000);
    port.view.offscreen = Some(false);
    port.view.bounds_provable = false;
    let error = port.run().expect_err("refused");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(cause(&error), "bounds_not_provable");
    assert!(port.writes.is_empty());
    assert_eq!(port.scroll_to_calls, 0);
}

#[test]
fn a_hidden_target_is_refused_without_a_write() {
    let mut port = World::new(5_000);
    port.view.offscreen = None;
    port.view.hidden = true;
    let error = port.run().expect_err("refused");
    assert_eq!(cause(&error), "target_hidden");
    assert!(port.writes.is_empty());
}

#[test]
fn a_bar_already_at_the_limit_writes_nothing_and_says_so() {
    let mut port = World::new(5_000);
    port.range = Some(BarRange {
        min: 0.0,
        max: 10_482.0,
        current: 10_482.0,
    });
    let error = port.run().expect_err("at the limit");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(cause(&error), "scroll_bar_at_limit");
    assert!(port.writes.is_empty());
}

#[test]
fn a_toolkit_that_moves_nothing_ends_in_an_honest_failure_naming_what_was_tried() {
    let mut port = World::new(10_000);
    port.toolkit = "Qt";
    port.bar = BarFound::Missing { container: true };
    let error = port.run().expect_err("nothing moves it");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(cause(&error), "no_scroll_bar");
    let details = error.details.expect("details");
    assert_eq!(details["physical_delivery_started"], false);
    assert_eq!(
        details["rungs_tried"],
        serde_json::json!(["scroll_to", "scroll_bar_value"])
    );
}

#[test]
fn no_container_and_no_scroll_to_is_not_supported_and_names_the_container() {
    let mut port = World::new(10_000);
    port.toolkit = "Chromium";
    port.bar = BarFound::Missing { container: false };
    let error = port.run().expect_err("no route");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause(&error), "no_scroll_container");
}

#[test]
fn a_gtk3_target_without_a_position_scrolls_forward_by_its_sibling_distance() {
    let mut port = World::new(10_000);
    port.geometry.target = None;
    port.geometry.neighbour = Some((250, rect(0, 60, 420, 40)));
    port.run().expect("the bar moves the target");
    assert_eq!(port.writes, vec![10_060.0]);
    let mut backward = World::new(10_000);
    backward.geometry.target = None;
    backward.geometry.neighbour = Some((-3, rect(0, 60, 420, 40)));
    backward.range = Some(BarRange {
        min: 0.0,
        max: 10_482.0,
        current: 5_000.0,
    });
    backward.run().expect("the bar moves the target");
    assert_eq!(backward.writes, vec![4_940.0]);
}

#[test]
fn a_target_with_neither_a_position_nor_a_sibling_cannot_be_aimed_at() {
    let mut port = World::new(10_000);
    port.geometry.target = None;
    let error = port.run().expect_err("cannot aim");
    assert_eq!(cause(&error), "target_position_unknown");
    assert!(port.writes.is_empty());
}

#[test]
fn a_write_that_never_lands_ends_inside_the_lease_and_not_realised() {
    let mut port = World::new(1_000);
    port.moves_on_write = false;
    let error = port.run().expect_err("never lands");
    assert_eq!(cause(&error), "target_not_realised");
    assert!(port.now <= Duration::from_millis(1_000));
}

#[test]
fn a_target_that_stays_off_after_each_write_is_rewritten_a_bounded_number_of_times() {
    let mut port = World::new(60_000);
    port.moves_on_write = false;
    let error = port.run().expect_err("never lands");
    assert_eq!(cause(&error), "target_not_realised");
    assert_eq!(port.writes.len(), MAX_WRITES);
}

#[test]
fn a_target_without_a_position_finds_the_horizontal_bar_when_no_vertical_one_moves() {
    let mut port = World::new(10_000);
    port.geometry.target = None;
    port.geometry.neighbour = Some((250, rect(60, 0, 80, 200)));
    port.bar_axis = Some(Axis::Horizontal);
    port.run().expect("the horizontal bar moves the target");
    assert_eq!(port.writes.len(), 1);
}

#[test]
fn a_target_in_a_minimized_window_gets_the_window_hidden_refusal_and_no_rung_runs() {
    let mut port = World::new(5_000);
    port.view.window_minimized = true;
    let error = port.run().expect_err("refused");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(cause(&error), "window_hidden");
    assert_eq!(port.scroll_to_calls, 0);
    assert!(port.writes.is_empty());
}

#[test]
fn the_watch_never_outlasts_the_lease() {
    let mut port = World::new(500);
    port.toolkit = "Chromium";
    port.scroll_to_answer = true;
    port.bar = BarFound::Missing { container: true };
    let error = port.run().expect_err("the target never arrives");
    assert_eq!(cause(&error), "target_not_realised");
    assert!(port.now <= Duration::from_millis(500));
}

#[test]
fn the_first_look_is_immediate_and_unknown_is_not_on_screen() {
    let mut port = World::new(5_000);
    port.toolkit = "Chromium";
    port.scroll_to_answer = true;
    port.scroll_to_moves = true;
    port.latency = Duration::ZERO;
    port.run().expect("the first look sees the target");
    assert_eq!(port.now, Duration::ZERO);
    let mut unknown = World::new(5_000);
    unknown.observe_unknown = true;
    let error = unknown
        .run()
        .expect_err("unknown never counts as on screen");
    assert_eq!(cause(&error), "target_not_realised");
}

#[test]
fn a_failed_look_ends_the_watch_with_its_error() {
    let mut port = World::new(5_000);
    port.observe_stale = true;
    assert_eq!(port.run().expect_err("gone").code, ErrorCode::StaleRef);
}

#[path = "scroll_machine_delivery_tests.rs"]
mod delivery;

#[path = "scroll_machine_unplaced_tests.rs"]
mod unplaced;

#[test]
fn a_reply_the_machine_did_not_ask_for_is_an_internal_error() {
    let mut machine = Scroller::new(Duration::from_secs(1));
    let Request::Done(Err(error)) = machine.step(Reply::Paused, Duration::ZERO) else {
        panic!("an unexpected reply ends the scroll");
    };
    assert_eq!(error.code, ErrorCode::Internal);
}
