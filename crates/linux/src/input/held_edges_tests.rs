use agent_desktop_core::{AdapterError, Deadline};

use super::{Edge, release_edges};
use crate::input::held_journal::HeldJournal;
use crate::input::held_scope::HeldScope;
use crate::input::wayland::sink::{Emitted, SinkNeed, WaylandSink};
use crate::system::test_support::scratch_dir::ScratchDir;

const DEAD_PID: u32 = 999_999_999;

fn scope() -> HeldScope {
    HeldScope {
        transport: "wayland-virtual".into(),
        endpoint: "e".into(),
        peer: "p".into(),
        seat: "s".into(),
    }
}

fn scratch(name: &str) -> ScratchDir {
    ScratchDir::new(name)
}

fn live() -> Deadline {
    Deadline::after(5_000).expect("a deadline")
}

struct Recording {
    batches: Vec<Vec<Edge>>,
    answer: Emitted,
}

impl WaylandSink for Recording {
    fn open(&mut self, _: &SinkNeed, _: Deadline) -> Result<HeldScope, AdapterError> {
        Ok(scope())
    }

    fn emit(&mut self, batch: &[Edge], _: Deadline) -> Result<Emitted, AdapterError> {
        self.batches.push(batch.to_vec());
        Ok(self.answer)
    }

    fn finish(&mut self, _: bool, _: Deadline) -> Result<(), AdapterError> {
        Ok(())
    }
}

fn left_by_a_dead_call(dir: &std::path::Path, keysyms: &[u32], buttons: &[u32]) {
    HeldJournal::at(dir.to_path_buf(), scope(), DEAD_PID)
        .record_edges(keysyms, buttons)
        .expect("the dead call's record");
}

#[test]
fn a_dead_calls_keys_and_buttons_are_released_through_the_sink_and_reported_when_sent() {
    let dir = scratch("sent");
    left_by_a_dead_call(dir.path(), &[0x61], &[272]);
    let mut sink = Recording {
        batches: Vec::new(),
        answer: Emitted::Sent,
    };
    let journal = HeldJournal::at(dir.path().to_path_buf(), scope(), std::process::id());
    let posted = journal.release_stale_edges(&mut sink, live()).unwrap();
    assert!(posted);
    assert_eq!(sink.batches, release_edges(&[0x61], &[272]));
    assert!(!dir.join(format!("{DEAD_PID}.json")).exists());
}

#[test]
fn a_release_the_sink_wrote_nothing_for_is_not_reported_as_posted() {
    let dir = scratch("clear");
    left_by_a_dead_call(dir.path(), &[0xffe3], &[]);
    let mut sink = Recording {
        batches: Vec::new(),
        answer: Emitted::AlreadyClear,
    };
    let journal = HeldJournal::at(dir.path().to_path_buf(), scope(), std::process::id());
    let posted = journal.release_stale_edges(&mut sink, live()).unwrap();
    assert!(
        !posted,
        "nothing was sent, so no emergency release happened"
    );
    assert!(!dir.join(format!("{DEAD_PID}.json")).exists());
}
