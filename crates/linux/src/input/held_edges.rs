//! Held keysyms and evdev buttons of a Wayland sink: the ledger one call keeps
//! before every down edge, and the sweep of what a dead call left.

use std::path::PathBuf;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};
use serde_json::json;

use super::{HeldJournal, Record, StaleEntry, process_is_alive, quarantine};
use crate::input::held_scope::unrecorded;
use crate::input::held_sweep::note_release_posted;
use crate::input::wayland::sink::{Edge, Emitted, WaylandSink};

/// The edges that release what is held: key ups newest first, then every
/// button up behind a zero motion and a frame each (P6-H8 to P6-H10).
pub(crate) fn release_edges(keysyms: &[u32], buttons: &[u32]) -> Vec<Vec<Edge>> {
    let mut batches: Vec<Vec<Edge>> = keysyms
        .iter()
        .rev()
        .map(|keysym| {
            vec![Edge::Key {
                keysym: *keysym,
                down: false,
            }]
        })
        .collect();
    if !buttons.is_empty() {
        batches.push(vec![Edge::MotionRelative { dx: 0.0, dy: 0.0 }, Edge::Frame]);
    }
    batches.extend(buttons.iter().rev().map(|code| {
        vec![
            Edge::Button {
                code: *code,
                down: false,
            },
            Edge::Frame,
        ]
    }));
    batches
}

/// What one call holds down right now. A down edge is written to the record
/// before it goes out; an up edge leaves it after the up was confirmed.
pub(crate) struct EdgeLedger {
    journal: HeldJournal,
    keysyms: Vec<u32>,
    buttons: Vec<u32>,
}

impl EdgeLedger {
    pub(crate) fn new(journal: HeldJournal) -> Self {
        Self {
            journal,
            keysyms: Vec::new(),
            buttons: Vec::new(),
        }
    }

    fn store(&self) -> std::io::Result<()> {
        self.journal.record_edges(&self.keysyms, &self.buttons)
    }

    pub(crate) fn begin_down(&mut self, edge: &Edge) -> Result<(), AdapterError> {
        match edge {
            Edge::Key { keysym, down: true } => self.keysyms.push(*keysym),
            Edge::Button { code, down: true } => self.buttons.push(*code),
            _ => return Ok(()),
        }
        self.store().map_err(|error| unrecorded(&error.to_string()))
    }

    pub(crate) fn end_up(&mut self, edge: &Edge) {
        match edge {
            Edge::Key {
                keysym,
                down: false,
            } => remove_last(&mut self.keysyms, *keysym),
            Edge::Button { code, down: false } => remove_last(&mut self.buttons, *code),
            _ => return,
        }
        let _ = self.store();
    }

    pub(crate) fn release_batches(&self) -> Vec<Vec<Edge>> {
        release_edges(&self.keysyms, &self.buttons)
    }

    pub(crate) fn is_clear(&self) -> bool {
        self.keysyms.is_empty() && self.buttons.is_empty()
    }

    /// The compositor released every key when it ended the session (P6-20,
    /// P6-21), so the keys are no longer held.
    pub(crate) fn session_ended(&mut self) {
        self.keysyms.clear();
        let _ = self.store();
    }

    pub(crate) fn close(&self) {
        if self.is_clear() {
            self.journal.clear();
        }
    }
}

fn remove_last(held: &mut Vec<u32>, code: u32) {
    if let Some(at) = held.iter().rposition(|held| *held == code) {
        held.remove(at);
    }
}

/// Whether a dead process left a record on a Wayland input service, whichever
/// compositor served it then. Asked before connecting.
pub(crate) fn has_dead_wayland_record(dir: &std::path::Path) -> bool {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return false;
    };
    listing.flatten().any(|file| {
        let path = file.path();
        let pid = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.parse::<u32>().ok());
        let parsed: Option<serde_json::Value> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let wayland = parsed
            .as_ref()
            .and_then(|value| crate::input::held_scope::HeldScope::from_json(&value["scope"]))
            .is_some_and(|scope| scope.transport != "x11");
        let instance = parsed
            .as_ref()
            .and_then(|value| value["instance"].as_str())
            .unwrap_or_default();
        wayland
            && path.extension().and_then(|ext| ext.to_str()) == Some("json")
            && pid.is_some_and(|pid| !process_is_alive(pid, instance))
    })
}

impl HeldJournal {
    pub(crate) fn record_edges(&self, keysyms: &[u32], buttons: &[u32]) -> std::io::Result<()> {
        if keysyms.is_empty() && buttons.is_empty() {
            self.clear();
            return Ok(());
        }
        self.write([
            ("keys", json!([])),
            ("buttons", json!([])),
            ("remaps", json!([])),
            ("keysyms", json!(keysyms)),
            ("evdev_buttons", json!(buttons)),
        ])
    }

    /// Releases what a dead call of this endpoint left held, through a sink
    /// that was just opened. A record is forgotten once its releases were
    /// answered; a compositor that holds nothing for the new session answers
    /// `AlreadyClear`, and that is not retried. A record that does not read is
    /// set aside and the call is refused.
    pub(crate) fn release_stale_edges(
        &self,
        sink: &mut dyn WaylandSink,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        let (posted, unreadable) = self.release_dead_edges(sink, deadline)?;
        if unreadable.is_empty() {
            return Ok(posted);
        }
        unreadable.iter().for_each(|path| quarantine(path));
        Err(super::unreadable_record_refusal(unreadable.len()))
    }

    /// The read-only sweep: releases the records that read, and leaves a
    /// record that does not read or whose release fails for the next physical
    /// input, which releases it or refuses with its cause.
    pub(crate) fn release_readable_edges(&self, sink: &mut dyn WaylandSink, deadline: Deadline) {
        let _ = self.release_dead_edges(sink, deadline);
    }

    fn release_dead_edges(
        &self,
        sink: &mut dyn WaylandSink,
        deadline: Deadline,
    ) -> Result<(bool, Vec<PathBuf>), AdapterError> {
        let mut posted = false;
        let mut unreadable = Vec::new();
        for record in self.scan(&process_is_alive) {
            match record {
                Record::Entry(entry) | Record::Own(entry) => {
                    posted |= release_entry(sink, &entry, deadline)?;
                    super::remove_released(&entry.path)?;
                }
                Record::Forget(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Record::Unreadable(path) => unreadable.push(path),
            }
        }
        Ok((posted, unreadable))
    }
}

fn release_entry(
    sink: &mut dyn WaylandSink,
    entry: &StaleEntry,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let mut posted = false;
    for batch in release_edges(&entry.keysyms, &entry.evdev_buttons) {
        match sink.emit(&batch, deadline) {
            Ok(Emitted::Sent) => {
                posted = true;
                note_release_posted();
            }
            Ok(Emitted::AlreadyClear) => {}
            Err(error) => {
                return Err(error
                    .with_details(json!({
                        "cause": "held_input_recovery_failed",
                        "physical_delivery_started": false,
                    }))
                    .with_disposition(DeliverySemantics::not_delivered()));
            }
        }
    }
    Ok(posted)
}

#[cfg(test)]
#[path = "held_edges_tests.rs"]
mod tests;
