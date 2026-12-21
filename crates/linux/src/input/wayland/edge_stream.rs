//! Persistent Wayland keyboard stream over `WaylandSink`: opens one session
//! (Mutter RemoteDesktop, wlroots VirtualDevices, or Portal EIS), validates all
//! upfront keysyms before sending, streams echo chunks without inter-chunk
//! drains, and closes cleanly once at the end.

use std::thread::sleep;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};

use super::edge_plan::{DRAIN, keysym_stream_batches, lead_batches};
use super::edge_report::{pointer_progress, with_progress};
use super::edge_send::{KEPT, Keeper, RECOVERY_BUDGET_MS, Route, drive, retryable};
use super::eis_sink::EisSink;
use super::layout::{refuse_unmapped, refuse_unreachable};
use super::remote_desktop::RemoteDesktop;
use super::sink::{Kept, SinkKind, SinkNeed, WaylandSink};
use super::virtual_devices::VirtualDevices;
use crate::input::deliver::{Delivery, Gate};
use crate::input::held_journal::HeldJournal;
use crate::input::held_journal::edges::EdgeLedger;
use crate::input::held_scope::{HeldScope, no_private_runtime, runtime_root};
use crate::input::held_sweep::reported;
use crate::input::keyboard::keysym_step::KeysymStep;

pub(crate) enum WaylandStream {
    RemoteDesktop(Box<StreamState<RemoteDesktop>>),
    VirtualDevices(Box<StreamState<VirtualDevices>>),
    PortalEis(Box<StreamState<EisSink>>),
}

impl WaylandStream {
    /// Validates every upfront keysym and opens one compositor keyboard
    /// session for the whole echo-paced typing call.
    pub(crate) fn open(
        kind: SinkKind,
        upfront: &[KeysymStep],
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        match kind {
            SinkKind::RemoteDesktop => refuse_unreachable(upfront)?,
            SinkKind::VirtualDevices => refuse_unmapped(upfront)?,
            SinkKind::PortalEis => {}
        }
        let need = SinkNeed {
            keyboard: true,
            pointer_output: None,
            sole_output_size: None,
            keysyms: upfront.iter().map(|step| step.keysym).collect(),
        };
        match kind {
            SinkKind::RemoteDesktop => StreamState::open(
                Route {
                    connect: RemoteDesktop::connect,
                    keeper: Some(Keeper {
                        take: || KEPT.take(),
                        keep: |kept| KEPT.keep(kept),
                    }),
                    bootstrap: true,
                    root: runtime_root,
                },
                need,
                gate,
                deadline,
            )
            .map(Box::new)
            .map(Self::RemoteDesktop),
            SinkKind::VirtualDevices => StreamState::open(
                Route {
                    connect: |_| Ok(VirtualDevices::default()),
                    keeper: None,
                    bootstrap: false,
                    root: runtime_root,
                },
                need,
                gate,
                deadline,
            )
            .map(Box::new)
            .map(Self::VirtualDevices),
            SinkKind::PortalEis => StreamState::open(
                Route {
                    connect: EisSink::connect,
                    keeper: None,
                    bootstrap: false,
                    root: runtime_root,
                },
                need,
                gate,
                deadline,
            )
            .map(Box::new)
            .map(Self::PortalEis),
        }
    }

    pub(crate) fn send_chunk(
        &mut self,
        keys: &[KeysymStep],
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        match self {
            Self::RemoteDesktop(stream) => stream.send_chunk(keys, gate, deadline),
            Self::VirtualDevices(stream) => stream.send_chunk(keys, gate, deadline),
            Self::PortalEis(stream) => stream.send_chunk(keys, gate, deadline),
        }
    }

    pub(crate) fn finish(
        &mut self,
        keep: bool,
        drain: bool,
        deadline: Deadline,
    ) -> Result<Delivery, AdapterError> {
        match self {
            Self::RemoteDesktop(stream) => stream.finish(keep, drain, deadline),
            Self::VirtualDevices(stream) => stream.finish(keep, drain, deadline),
            Self::PortalEis(stream) => stream.finish(keep, drain, deadline),
        }
    }
}

pub(crate) struct StreamState<S: WaylandSink> {
    route: Route<S>,
    need: SinkNeed,
    sink: Option<S>,
    scope: Option<HeldScope>,
    ledger: Option<EdgeLedger>,
    reused: bool,
    retried: bool,
    delivered: u32,
    lead: u32,
    posted: bool,
    finished: bool,
}

impl<S: WaylandSink> StreamState<S> {
    pub(crate) fn open(
        route: Route<S>,
        need: SinkNeed,
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let mut stream = Self {
            route,
            need,
            sink: None,
            scope: None,
            ledger: None,
            reused: false,
            retried: false,
            delivered: 0,
            lead: 0,
            posted: false,
            finished: false,
        };
        let kept = stream
            .route
            .keeper
            .as_ref()
            .and_then(|keeper| (keeper.take)());
        stream.open_session(kept, gate, deadline)?;
        Ok(stream)
    }

    fn open_session(
        &mut self,
        kept: Option<Kept<S>>,
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        let root = (self.route.root)();
        let resumed = kept.is_some();
        let (mut sink, scope) = match kept {
            Some(kept) => (kept.sink, kept.scope),
            None => {
                if root.is_none() {
                    return Err(no_private_runtime());
                }
                let mut sink =
                    (self.route.connect)(deadline).map_err(|error| with_progress(error, 0))?;
                let scope = sink
                    .open(&self.need, deadline)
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
        let mut lead = 0;
        if !resumed && self.route.bootstrap {
            let lead_plan = lead_batches();
            match drive(&mut sink, &lead_plan, &mut ledger, gate, deadline) {
                Ok(count) => lead = count,
                Err(error) => {
                    if let Ok(recovery) = Deadline::detached_after(RECOVERY_BUDGET_MS)
                        && sink.finish(false, recovery).is_ok()
                    {
                        ledger.session_ended();
                    }
                    ledger.close();
                    return Err(error);
                }
            }
        }
        self.sink = Some(sink);
        self.scope = Some(scope);
        self.ledger = Some(ledger);
        self.reused = resumed;
        self.lead = lead;
        self.delivered = lead;
        self.posted |= posted;
        Ok(())
    }

    fn close_discarded(&mut self) {
        if let Some(mut sink) = self.sink.take() {
            let stopped = Deadline::detached_after(RECOVERY_BUDGET_MS)
                .ok()
                .and_then(|recovery| sink.finish(false, recovery).ok())
                .is_some();
            if let Some(mut ledger) = self.ledger.take() {
                if stopped {
                    ledger.session_ended();
                }
                ledger.close();
            }
        } else if let Some(ledger) = self.ledger.take() {
            ledger.close();
        }
        self.scope = None;
    }

    fn can_retry(&self, error: &AdapterError) -> bool {
        self.reused && !self.retried && self.delivered == 0 && retryable(error)
    }

    pub(crate) fn send_chunk(
        &mut self,
        keys: &[KeysymStep],
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        let batches = keysym_stream_batches(keys);
        if batches.is_empty() {
            return Ok(());
        }
        let outcome = {
            let Some(sink) = self.sink.as_mut() else {
                return Err(AdapterError::internal(
                    "The Wayland typing session is closed",
                ));
            };
            let Some(ledger) = self.ledger.as_mut() else {
                return Err(AdapterError::internal("The Wayland edge ledger is closed"));
            };
            drive(sink, &batches, ledger, &mut *gate, deadline)
        };
        match outcome {
            Ok(count) => {
                self.delivered += count;
                Ok(())
            }
            Err(error) if self.can_retry(&error) => {
                self.retried = true;
                self.close_discarded();
                self.open_session(None, &mut *gate, deadline)?;
                let delivered = self.delivered;
                let Some(sink) = self.sink.as_mut() else {
                    return Err(AdapterError::internal(
                        "The Wayland typing session is closed",
                    ));
                };
                let Some(ledger) = self.ledger.as_mut() else {
                    return Err(AdapterError::internal("The Wayland edge ledger is closed"));
                };
                let count = drive(sink, &batches, ledger, gate, deadline)
                    .map_err(|error| stamped(error, delivered))?;
                self.delivered += count;
                Ok(())
            }
            Err(error) => Err(stamped(error, self.delivered)),
        }
    }

    pub(crate) fn finish(
        &mut self,
        keep: bool,
        drain: bool,
        deadline: Deadline,
    ) -> Result<Delivery, AdapterError> {
        if self.finished {
            return Ok(Delivery {
                delivered_events: 0,
                emergency_release_posted: false,
            });
        }
        self.finished = true;
        if drain && self.delivered > self.lead {
            sleep(deadline.remaining().min(DRAIN));
        }
        let Some(mut sink) = self.sink.take() else {
            return Ok(Delivery {
                delivered_events: self.delivered.saturating_sub(self.lead),
                emergency_release_posted: self.posted,
            });
        };
        let scope = self.scope.take();
        let mut ledger = self.ledger.take();
        let keep_session = keep && self.route.keeper.is_some();
        let finished = Deadline::detached_after(RECOVERY_BUDGET_MS)
            .map_err(|error| with_progress(error, self.delivered))
            .and_then(|recovery| sink.finish(keep_session, recovery));
        if !keep_session
            && finished.is_ok()
            && let Some(ledger) = ledger.as_mut()
        {
            ledger.session_ended();
        }
        if let Some(ledger) = ledger {
            ledger.close();
        }
        let outcome = match finished {
            Ok(()) => {
                if let (true, Some(keeper), Some(scope)) = (keep_session, &self.route.keeper, scope)
                {
                    (keeper.keep)(Kept { sink, scope });
                }
                Ok(Delivery {
                    delivered_events: self.delivered.saturating_sub(self.lead),
                    emergency_release_posted: self.posted,
                })
            }
            Err(error) => Err(pointer_progress(
                error,
                DeliverySemantics::delivered_unverified(),
            )),
        };
        reported(outcome)
    }
}

/// The error of a send widened by what the stream has already confirmed, the
/// retry's own bootstrap edges included, so a refusal says what went out
/// instead of that nothing did.
fn stamped(error: AdapterError, delivered: u32) -> AdapterError {
    if delivered == 0 {
        return error;
    }
    let chunk_events = error
        .details
        .as_ref()
        .and_then(|details| details.get("delivered_events"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|count| u32::try_from(count).ok())
        .unwrap_or(0);
    with_progress(error, delivered.saturating_add(chunk_events))
}

impl<S: WaylandSink> Drop for StreamState<S> {
    fn drop(&mut self) {
        if !self.finished {
            self.finished = true;
            self.close_discarded();
        }
    }
}

#[cfg(test)]
#[path = "edge_stream_tests.rs"]
mod tests;
