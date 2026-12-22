use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use super::*;
use crate::input::held_scope::HeldScope;
use crate::input::wayland::sink::{Edge, Emitted, SinkNeed, WaylandSink};

#[derive(Default)]
struct Log {
    opens: usize,
    emits: Vec<Vec<Edge>>,
    finishes: Vec<bool>,
    fail_first_emit: bool,
}

struct ScriptSink {
    log: Rc<RefCell<Log>>,
}

impl WaylandSink for ScriptSink {
    fn open(&mut self, _need: &SinkNeed, _deadline: Deadline) -> Result<HeldScope, AdapterError> {
        self.log.borrow_mut().opens += 1;
        Ok(HeldScope {
            transport: "test-wayland".to_owned(),
            endpoint: "test".to_owned(),
            peer: "0123456789abcdef0123456789abcdef:1:1".to_owned(),
            seat: "seat0".to_owned(),
        })
    }

    fn emit(&mut self, batch: &[Edge], _deadline: Deadline) -> Result<Emitted, AdapterError> {
        let mut log = self.log.borrow_mut();
        if log.fail_first_emit {
            log.fail_first_emit = false;
            return Err(AdapterError::new(ErrorCode::ActionFailed, "stale session")
                .with_disposition(DeliverySemantics::not_delivered()));
        }
        log.emits.push(batch.to_vec());
        Ok(Emitted::Sent)
    }

    fn finish(&mut self, keep: bool, _deadline: Deadline) -> Result<(), AdapterError> {
        self.log.borrow_mut().finishes.push(keep);
        Ok(())
    }
}

fn temp_root() -> Option<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ad-wayland-stream-test-{n}"));
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

#[test]
fn streaming_chunks_reuses_one_open_sink_without_inter_chunk_teardown() {
    let log = Rc::new(RefCell::new(Log::default()));
    thread_local! {
        static LOG: RefCell<Option<Rc<RefCell<Log>>>> = const { RefCell::new(None) };
    }
    LOG.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&log)));
    fn connect(_: Deadline) -> Result<ScriptSink, AdapterError> {
        let log = LOG.with(|slot| Rc::clone(slot.borrow().as_ref().expect("log")));
        Ok(ScriptSink { log })
    }

    let deadline = Deadline::detached_after(5_000).expect("deadline");
    let mut gate = || Ok(());
    let mut stream = StreamState::open(
        Route {
            connect,
            keeper: None,
            bootstrap: false,
            root: temp_root,
        },
        SinkNeed {
            keyboard: true,
            pointer_output: None,
            sole_output_size: None,
            keysyms: vec![0x61, 0x62],
        },
        &mut gate,
        deadline,
    )
    .expect("open stream");

    let chunk_a = [
        KeysymStep {
            keysym: 0x61,
            down: true,
        },
        KeysymStep {
            keysym: 0x61,
            down: false,
        },
    ];
    let chunk_b = [
        KeysymStep {
            keysym: 0x62,
            down: true,
        },
        KeysymStep {
            keysym: 0x62,
            down: false,
        },
    ];
    stream
        .send_chunk(&chunk_a, &mut gate, deadline)
        .expect("chunk a");
    stream
        .send_chunk(&chunk_b, &mut gate, deadline)
        .expect("chunk b");
    let delivery = stream.finish(true, false, deadline).expect("finish");

    let log = log.borrow();
    assert_eq!(log.opens, 1);
    assert_eq!(log.emits.len(), 4);
    assert_eq!(log.finishes, vec![false]);
    assert_eq!(delivery.delivered_events, 4);
}
