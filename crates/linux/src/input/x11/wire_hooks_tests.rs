//! Scripted wire faults for the sink: each hook fails, stalls, blocks or
//! changes the display at a counted request.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::seam_log_tests::{Logged, activate_window};
use super::sink_error::SinkError;
use super::xtest_sink::{Wire, WireHook, XtestSink};

pub(crate) fn fail_at(edge: u32) -> WireHook {
    fail_edges(&[edge])
}

pub(crate) fn fail_edges(edges: &[u32]) -> WireHook {
    let edges = edges.to_vec();
    let mut seen = 0;
    Box::new(move |kind, _| {
        if kind == Wire::Edge {
            seen += 1;
            if edges.contains(&seen) {
                return Err(SinkError::Request("injected failure".into()));
            }
        }
        Ok(())
    })
}

pub(crate) fn fail_every_read() -> WireHook {
    Box::new(|kind, _| match kind {
        Wire::Read => Err(SinkError::Closed),
        Wire::Edge | Wire::Focus => Ok(()),
    })
}

pub(crate) fn panic_at(edge: u32) -> WireHook {
    let mut seen = 0;
    Box::new(move |kind, _| {
        if kind == Wire::Edge {
            seen += 1;
            assert_ne!(seen, edge, "injected panic");
        }
        Ok(())
    })
}

pub(crate) fn stall_at(edge: u32, stall: Duration) -> WireHook {
    let mut seen = 0;
    Box::new(move |kind, _| {
        if kind == Wire::Edge {
            seen += 1;
            if seen == edge {
                std::thread::sleep(stall);
            }
        }
        Ok(())
    })
}

pub(crate) fn sever_before_edge(edge: u32) -> WireHook {
    let mut seen = 0;
    Box::new(move |kind, sink| {
        if kind == Wire::Edge {
            seen += 1;
            if seen == edge {
                sink.sever();
            }
        }
        Ok(())
    })
}

pub(crate) fn hold_before_first_read(
    bystander: XtestSink,
    keys: Vec<u8>,
    buttons: Vec<u8>,
) -> WireHook {
    let mut bystander = bystander;
    let mut done = false;
    Box::new(move |kind, _| {
        if kind == Wire::Read && !done {
            done = true;
            for code in &keys {
                bystander.key(*code, true)?;
            }
            for code in &buttons {
                bystander.button(*code, true)?;
            }
            bystander.round_trip()?;
        }
        Ok(())
    })
}

pub(crate) fn activate_on_focus_read(logged: &Logged, nth: u32, window: u32) -> WireHook {
    let (connection, _) = crate::system::x11::connect(logged.display()).expect("connects");
    let root = logged.seam.root;
    let mut seen = 0;
    Box::new(move |kind, _| {
        if kind == Wire::Focus {
            seen += 1;
            if seen == nth {
                activate_window(&connection, root, window);
            }
        }
        Ok(())
    })
}

pub(crate) fn count_focus_reads(counter: Arc<std::sync::atomic::AtomicU32>) -> WireHook {
    Box::new(move |kind, _| {
        if kind == Wire::Focus {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    })
}

pub(crate) fn block_at_first_edge() -> (
    WireHook,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (started, ready) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let mut pending = Some((started, wait));
    let hook: WireHook = Box::new(move |kind, _| {
        if kind == Wire::Edge
            && let Some((started, wait)) = pending.take()
        {
            started.send(()).expect("the test listens");
            wait.recv().expect("the test resumes");
        }
        Ok(())
    });
    (hook, ready, resume)
}
