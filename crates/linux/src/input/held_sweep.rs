use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent_desktop_core::{ActionResult, AdapterError, Deadline};
use serde_json::json;

use super::deliver::Delivery;
use super::held_journal::HeldJournal;
use super::held_journal::edges::has_dead_wayland_record;
use super::held_scope::{HeldScope, runtime_root};
use super::release_state::with_emergency_release;
use super::wayland::eis_sink::EisSink;
use super::wayland::remote_desktop::RemoteDesktop;
use super::wayland::sink::{SinkNeed, WaylandSink};
use super::wayland::virtual_devices::VirtualDevices;
use super::x11::worker_slot::{self, WorkerSlot};
use super::x11::xtest_sink::XtestSink;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Intent, Route, input_route};
use crate::system::{
    interaction::interaction_lease,
    x11::{self, PendingRead},
};

const SWEEP_BUDGET: Duration = Duration::from_millis(1_000);
const CUTOFF: Duration = Duration::from_millis(1_500);

static RELEASE_POSTED: AtomicBool = AtomicBool::new(false);

/// Notes that a release of input a dead call held was posted and answered.
/// The note lasts until the next delivery of this process reports it, so a
/// release posted by the sweep before a command's own input is reported by
/// that input. A long-lived FFI process reports it with its next delivery.
pub(crate) fn note_release_posted() {
    RELEASE_POSTED.store(true, Ordering::SeqCst);
}

fn take_release_posted() -> bool {
    RELEASE_POSTED.swap(false, Ordering::SeqCst)
}

/// Keeps the release a delivery reported for the result its caller builds,
/// when the caller does not return the delivery itself.
pub(crate) fn keep_reported(delivery: &Delivery) {
    if delivery.emergency_release_posted {
        note_release_posted();
    }
}

/// The result of an action with the release a delivery of the action
/// reported, or a release this process posted and has not reported yet.
pub(crate) fn with_release_details(result: ActionResult) -> ActionResult {
    if !take_release_posted() {
        return result;
    }
    let mut details = result.details.clone().unwrap_or_else(|| json!({}));
    if let Some(map) = details.as_object_mut() {
        map.insert("emergency_release_posted".into(), true.into());
        map.insert("emergency_release_acknowledged".into(), true.into());
    }
    result.with_details(details)
}

/// The outcome of a delivery with every release this process posted for a
/// dead call and has not reported yet: on the delivery, or on its error.
pub(crate) fn reported(outcome: Result<Delivery, AdapterError>) -> Result<Delivery, AdapterError> {
    let posted = take_release_posted();
    match outcome {
        Ok(delivery) => Ok(Delivery {
            emergency_release_posted: delivery.emergency_release_posted || posted,
            ..delivery
        }),
        Err(error) => {
            let stamped = error
                .details
                .as_ref()
                .is_some_and(|details| details.get("emergency_release_posted").is_some());
            Err(if posted && !stamped {
                with_emergency_release(error, true)
            } else {
                error
            })
        }
    }
}

/// Releases the keys and buttons a dead input call of this session left held.
/// A command that reads the desktop calls it through the permission report, so
/// a killed drag does not stay stuck until the next physical input. It reads
/// only local records unless a record of a dead process names the session's
/// transport, and connects only when one names the endpoint serving it now.
/// It ends by the `report` deadline. A record it cannot release or read stays
/// for the next physical input, which releases it or refuses with its cause.
pub(crate) fn sweep(report: Deadline) {
    if let Some(root) = runtime_root() {
        sweep_with(&SessionCapabilities::current(), root, report);
    }
}

pub(crate) fn sweep_with(caps: &SessionCapabilities, root: PathBuf, report: Deadline) {
    match caps.desktop() {
        DesktopTransport::X11Native(display) => sweep_x11(display.clone(), root, report),
        DesktopTransport::Wayland(_) => sweep_wayland(caps, root, report),
        DesktopTransport::BusOnly(_) => {}
    }
}

fn sweep_x11(display: String, root: PathBuf, report: Deadline) {
    let probe = HeldJournal::at(
        root.clone(),
        HeldScope::x11(&display, ""),
        std::process::id(),
    );
    if !probe.has_dead_record_on_endpoint() {
        return;
    }
    let deadline = report.capped(SWEEP_BUDGET);
    let Ok(pending) = start_sweep(deadline, worker_slot::shared(), move || {
        if let Ok(mut sink) = XtestSink::connect(&display, deadline, CUTOFF)
            && let Ok(scope) = sink.scope()
            && HeldJournal::at(root, scope, std::process::id()).release_readable_stale(&mut sink)
        {
            note_release_posted();
        }
    }) else {
        return;
    };
    let _ = pending.finish(deadline);
}

fn sweep_wayland(caps: &SessionCapabilities, root: PathBuf, report: Deadline) {
    if !has_dead_wayland_record(&root) {
        return;
    }
    let deadline = report.capped(SWEEP_BUDGET);
    match input_route(caps, Intent::Keyboard, deadline) {
        Ok(Route::MutterRemoteDesktop) => sweep_remote_desktop(root, report, deadline),
        Ok(Route::VirtualDevices) => {
            sweep_sink(&mut VirtualDevices::default(), root, report, deadline);
        }
        Ok(Route::PortalEis) => {
            if let Ok(mut sink) = EisSink::connect(deadline) {
                sweep_sink(&mut sink, root, report, deadline);
            }
        }
        _ => {}
    }
}

fn sweep_remote_desktop(root: PathBuf, report: Deadline, deadline: Deadline) {
    let Ok(mut sink) = RemoteDesktop::connect(deadline) else {
        return;
    };
    let serving = sink
        .scope()
        .map(|scope| HeldJournal::at(root.clone(), scope, std::process::id()));
    if serving.is_ok_and(|journal| journal.has_dead_record_on_endpoint()) {
        sweep_sink(&mut sink, root, report, deadline);
    } else {
        let _ = sink.finish(false, report.capped(SWEEP_BUDGET));
    }
}

fn sweep_sink(sink: &mut dyn WaylandSink, root: PathBuf, report: Deadline, deadline: Deadline) {
    let Ok(_lease) = interaction_lease::acquire(deadline) else {
        return;
    };
    let need = SinkNeed {
        keyboard: true,
        pointer_output: None,
        sole_output_size: None,
        keysyms: Vec::new(),
    };
    if let Ok(scope) = sink.open(&need, deadline) {
        HeldJournal::at(root, scope, std::process::id()).release_readable_edges(sink, deadline);
    }
    let _ = sink.finish(false, report.capped(SWEEP_BUDGET));
}

fn start_sweep(
    deadline: Deadline,
    slot: Arc<WorkerSlot>,
    sweep: impl FnOnce() + Send + 'static,
) -> Result<PendingRead<()>, AdapterError> {
    let lease = interaction_lease::acquire(deadline)?;
    let claim = slot.claim(deadline)?;
    Ok(x11::start(move || {
        let _lease = lease;
        let _claim = claim;
        sweep();
    }))
}

#[cfg(test)]
#[path = "held_sweep_tests.rs"]
pub(crate) mod tests;
