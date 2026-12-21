//! The Wayland delivery driver. It is the only caller of `WaylandSink`: it
//! journals every down edge, gates before every batch that presses or moves,
//! pauses between batches, and releases what the call holds when a batch fails.

use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::desktop_error::semantic_action_refusal;
use super::edge_plan::{keysym_batches, lead_batches};
use super::edge_report::{
    Progress, attempted, pointer_progress, shaped, types_keys, with_fields, with_progress,
};
use super::eis_sink::EisSink;
use super::layout::{refuse_unmapped, refuse_unreachable};
use super::remote_desktop::RemoteDesktop;
use super::sink::{Edge, Kept, PointerTarget, SessionSlot, SinkKind, SinkNeed, WaylandSink};
use super::virtual_devices::VirtualDevices;
use crate::input::deliver::{Delivery, Gate};
use crate::input::held_journal::HeldJournal;
use crate::input::held_journal::edges::EdgeLedger;
use crate::input::held_scope::{no_private_runtime, runtime_root};
use crate::input::held_sweep::reported;
use crate::input::keyboard::keysym_step::KeysymStep;

pub(super) const RECOVERY_BUDGET_MS: u64 = 1_000;

pub(super) static KEPT: SessionSlot<RemoteDesktop> = SessionSlot::new();

/// One flush of edges. The driver gates before it and pauses `settle` after it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Batch {
    pub(crate) edges: Vec<Edge>,
    pub(crate) settle: Duration,
}

impl Batch {
    pub(crate) fn of(edges: Vec<Edge>, settle: Duration) -> Self {
        Self { edges, settle }
    }
}

/// Ends the session an earlier delivery left open, before the process exits.
pub fn end_input_session() {
    KEPT.end();
}

fn settle(duration: Duration, deadline: Deadline) {
    if !duration.is_zero() {
        sleep(deadline.remaining().min(duration));
    }
}

fn release_held(sink: &mut dyn WaylandSink, ledger: &mut EdgeLedger) {
    let Ok(recovery) = Deadline::detached_after(RECOVERY_BUDGET_MS) else {
        return;
    };
    for batch in ledger.release_batches() {
        if sink.emit(&batch, recovery).is_err() {
            return;
        }
        batch.iter().for_each(|edge| ledger.end_up(edge));
    }
}

fn send_batch(
    sink: &mut dyn WaylandSink,
    batch: &Batch,
    ledger: &mut EdgeLedger,
    gate: Gate<'_>,
    deadline: Deadline,
    progress: &mut Progress,
) -> Result<(), AdapterError> {
    let releasing = batch.edges.iter().all(|edge| !edge.needs_gate());
    let budget = if releasing && !progress.keyboard {
        Deadline::detached_after(RECOVERY_BUDGET_MS).unwrap_or(deadline)
    } else {
        deadline
    };
    budget.ensure_remaining()?;
    if !releasing {
        gate()?;
    }
    for edge in &batch.edges {
        ledger.begin_down(edge)?;
    }
    sink.emit(&batch.edges, budget)
        .map_err(|error| attempted(error, progress))?;
    for edge in &batch.edges {
        progress.emitted |= !matches!(edge, Edge::Frame | Edge::Sync);
        progress.events += u32::from(edge.counts_as_event());
        ledger.end_up(edge);
    }
    Ok(())
}

/// Sends every batch behind its gate and returns the events confirmed. A
/// failed batch releases what the call holds before the error returns.
pub(crate) fn drive(
    sink: &mut dyn WaylandSink,
    batches: &[Batch],
    ledger: &mut EdgeLedger,
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<u32, AdapterError> {
    let mut progress = Progress {
        keyboard: types_keys(batches),
        ..Progress::default()
    };
    for batch in batches {
        if let Err(error) = send_batch(sink, batch, ledger, &mut *gate, deadline, &mut progress) {
            release_held(sink, ledger);
            let unreleased = batch.edges.iter().any(Edge::is_release) && !ledger.is_clear();
            let error = shaped(error, &progress);
            return Err(if unreleased {
                with_fields(error, json!({ "physical_delivery_started": true }))
                    .with_disposition(DeliverySemantics::uncertain())
            } else {
                error
            });
        }
        settle(batch.settle, deadline);
    }
    Ok(progress.events)
}

/// Whether a call that sent nothing may start over; a consent refusal is terminal.
pub(super) fn retryable(error: &AdapterError) -> bool {
    error.disposition == DeliverySemantics::not_delivered() && error.code != ErrorCode::PolicyDenied
}

struct Call<'a> {
    need: &'a SinkNeed,
    plan: &'a [Batch],
    retains: bool,
    deadline: Deadline,
}

pub(crate) struct Keeper<S> {
    pub(super) take: fn() -> Option<Kept<S>>,
    pub(super) keep: fn(Kept<S>),
}

pub(crate) struct Route<S> {
    pub(crate) connect: fn(Deadline) -> Result<S, AdapterError>,
    pub(crate) keeper: Option<Keeper<S>>,
    pub(crate) bootstrap: bool,
    pub(crate) root: fn() -> Option<PathBuf>,
}

fn attempt<S: WaylandSink>(
    route: &Route<S>,
    kept: Option<Kept<S>>,
    call: &Call<'_>,
    gate: Gate<'_>,
) -> Result<Delivery, AdapterError> {
    let deadline = call.deadline;
    let root = (route.root)();
    let resumed = kept.is_some();
    let (mut sink, scope) = match kept {
        Some(kept) => (kept.sink, kept.scope),
        None => {
            if root.is_none() {
                return Err(no_private_runtime());
            }
            let mut sink = (route.connect)(deadline).map_err(|error| with_progress(error, 0))?;
            let need = SinkNeed {
                keysyms: call
                    .plan
                    .iter()
                    .flat_map(|batch| &batch.edges)
                    .filter_map(Edge::keysym)
                    .collect(),
                ..call.need.clone()
            };
            let scope = sink
                .open(&need, deadline)
                .map_err(|error| with_progress(error, 0))?;
            (sink, scope)
        }
    };
    let prepared = HeldJournal::open(root.as_deref(), scope.clone()).and_then(|journal| {
        let posted = !resumed && journal.release_stale_edges(&mut sink, deadline)?;
        journal.arm()?;
        Ok((journal, posted))
    });
    let (journal, posted) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if let Ok(recovery) = Deadline::detached_after(RECOVERY_BUDGET_MS) {
                let _ = sink.finish(false, recovery);
            }
            return Err(error);
        }
    };
    let mut ledger = EdgeLedger::new(journal);
    let has_keys = call
        .plan
        .iter()
        .flat_map(|batch| &batch.edges)
        .any(|edge| matches!(edge, Edge::Key { .. }));
    let lead = if resumed || !call.need.keyboard || !route.bootstrap || !has_keys {
        Vec::new()
    } else {
        lead_batches()
    };
    let plan: Vec<Batch> = lead.iter().chain(call.plan).cloned().collect();
    let outcome = drive(&mut sink, &plan, &mut ledger, gate, deadline);
    let keep = outcome.is_ok() && call.retains && route.keeper.is_some();
    let finished = Deadline::detached_after(RECOVERY_BUDGET_MS)
        .map_err(|error| with_progress(error, 0))
        .and_then(|recovery| sink.finish(keep, recovery));
    if !keep && finished.is_ok() {
        ledger.session_ended();
    }
    ledger.close();
    let delivered = outcome?;
    finished.map_err(|error| pointer_progress(error, DeliverySemantics::delivered_unverified()))?;
    if let (true, Some(keeper)) = (keep, &route.keeper) {
        (keeper.keep)(Kept { sink, scope });
    }
    Ok(Delivery {
        delivered_events: delivered.saturating_sub(lead.len() as u32),
        emergency_release_posted: posted,
    })
}

fn run<S: WaylandSink>(
    route: &Route<S>,
    call: &Call<'_>,
    gate: Gate<'_>,
) -> Result<Delivery, AdapterError> {
    let kept = route
        .keeper
        .as_ref()
        .filter(|_| call.retains)
        .and_then(|keeper| (keeper.take)());
    let reused = kept.is_some();
    let mut outcome = attempt(route, kept, call, &mut *gate);
    if reused && outcome.as_ref().is_err_and(retryable) {
        outcome = attempt(route, None, call, gate);
    }
    reported(outcome)
}

fn run_on(kind: SinkKind, call: &Call<'_>, gate: Gate<'_>) -> Result<Delivery, AdapterError> {
    match kind {
        SinkKind::RemoteDesktop => run(
            &Route {
                connect: RemoteDesktop::connect,
                keeper: Some(Keeper {
                    take: || KEPT.take(),
                    keep: |kept| KEPT.keep(kept),
                }),
                bootstrap: true,
                root: runtime_root,
            },
            call,
            gate,
        ),
        SinkKind::VirtualDevices => run(
            &Route {
                connect: |_| Ok(VirtualDevices::default()),
                keeper: None,
                bootstrap: false,
                root: runtime_root,
            },
            call,
            gate,
        ),
        SinkKind::PortalEis => run(
            &Route {
                connect: EisSink::connect,
                keeper: None,
                bootstrap: false,
                root: runtime_root,
            },
            call,
            gate,
        ),
    }
}

pub(crate) fn send_chunks(
    chunks: &[Vec<KeysymStep>],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    send_chunks_via(SinkKind::RemoteDesktop, chunks, gate, deadline)
}

pub(crate) fn send_chunks_via(
    kind: SinkKind,
    chunks: &[Vec<KeysymStep>],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    for chunk in chunks {
        match kind {
            SinkKind::RemoteDesktop => refuse_unreachable(chunk)?,
            SinkKind::VirtualDevices => refuse_unmapped(chunk)?,
            SinkKind::PortalEis => {}
        }
    }
    let plan = keysym_batches(chunks);
    if plan.is_empty() {
        return Ok(Delivery {
            delivered_events: 0,
            emergency_release_posted: false,
        });
    }
    let need = SinkNeed {
        keyboard: true,
        pointer_output: None,
        sole_output_size: None,
        keysyms: Vec::new(),
    };
    let call = Call {
        need: &need,
        plan: &plan,
        retains: true,
        deadline,
    };
    run_on(kind, &call, gate)
}

#[cfg(test)]
pub(crate) fn send_batches_over<S: WaylandSink>(
    route: &Route<S>,
    need: &SinkNeed,
    plan: &[Batch],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    let call = Call {
        need,
        plan,
        retains: false,
        deadline,
    };
    run(route, &call, gate)
}

/// Sends pointer batches on a session of their own that ends with the call.
pub(crate) fn send_pointer(
    kind: SinkKind,
    target: PointerTarget,
    plan: &[Batch],
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    let need = SinkNeed {
        keyboard: plan
            .iter()
            .flat_map(|batch| &batch.edges)
            .any(|edge| matches!(edge, Edge::Key { .. })),
        pointer_output: Some(target.output),
        sole_output_size: target.sole_output_size,
        keysyms: Vec::new(),
    };
    let call = Call {
        need: &need,
        plan,
        retains: false,
        deadline,
    };
    run_on(kind, &call, gate)
}

pub(crate) fn pointer_refusal(what: &'static str) -> AdapterError {
    semantic_action_refusal(format!(
        "{what} is not available through the compositor on Wayland"
    ))
    .with_details(json!({
        "cause": "wayland_session",
        "physical_delivery_started": false,
    }))
}

#[cfg(test)]
#[path = "edge_send_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "edge_send_pointer_tests.rs"]
mod pointer_tests;

#[cfg(test)]
#[path = "edge_send_replay_tests.rs"]
mod replay_tests;

#[cfg(test)]
#[path = "edge_send_sweep_tests.rs"]
mod sweep_tests;
