use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline};

use super::{Edge, Emitted, Kept, SessionSlot, SinkNeed, Taken, WaylandSink};
use crate::input::held_scope::HeldScope;

struct Counting(Arc<AtomicU32>);

impl WaylandSink for Counting {
    fn open(&mut self, _: &SinkNeed, _: Deadline) -> Result<HeldScope, AdapterError> {
        Ok(scope())
    }

    fn emit(&mut self, _: &[Edge], _: Deadline) -> Result<Emitted, AdapterError> {
        Ok(Emitted::Sent)
    }

    fn finish(&mut self, keep: bool, _: Deadline) -> Result<(), AdapterError> {
        if !keep {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

fn scope() -> HeldScope {
    HeldScope {
        transport: "t".into(),
        endpoint: "e".into(),
        peer: "p".into(),
        seat: "s".into(),
    }
}

fn kept(stops: &Arc<AtomicU32>) -> Kept<Counting> {
    Kept {
        sink: Counting(Arc::clone(stops)),
        scope: scope(),
    }
}

#[test]
fn a_recent_session_comes_back_once() {
    let stops = Arc::new(AtomicU32::new(0));
    let slot = SessionSlot::new();
    slot.put(kept(&stops));

    assert!(matches!(slot.pop(Duration::from_secs(5)), Taken::Fresh(_)));
    assert!(matches!(slot.pop(Duration::from_secs(5)), Taken::Empty));
}

#[test]
fn an_idle_session_comes_back_expired_and_take_stops_it() {
    let stops = Arc::new(AtomicU32::new(0));
    let slot = SessionSlot::new();
    slot.put(kept(&stops));
    std::thread::sleep(Duration::from_millis(30));
    assert!(matches!(
        slot.pop(Duration::from_millis(10)),
        Taken::Expired(_)
    ));

    slot.put(kept(&stops));
    assert!(slot.take().is_some());
    slot.put(kept(&stops));
    std::thread::sleep(Duration::from_millis(30));
    slot.end();
    assert_eq!(stops.load(Ordering::SeqCst), 1);
    assert!(matches!(slot.pop(Duration::ZERO), Taken::Empty));
}

#[test]
fn only_a_press_or_a_move_needs_the_gate_and_only_keys_and_buttons_count_as_events() {
    let key = |down| Edge::Key { keysym: 97, down };
    let button = |down| Edge::Button { code: 272, down };
    let motion = Edge::MotionRelative { dx: 1., dy: 0. };
    let axis = Edge::Axis { dx: 0., dy: 1. };
    assert!(key(true).needs_gate() && button(true).needs_gate());
    assert!(motion.needs_gate() && axis.needs_gate());
    assert!(!key(false).needs_gate() && !button(false).needs_gate());
    assert!(!Edge::Frame.needs_gate() && !Edge::Sync.needs_gate());
    assert!(key(false).counts_as_event() && button(true).counts_as_event());
    assert!(!motion.counts_as_event() && !Edge::Frame.counts_as_event());
}
