use super::x11::xtest_sink::XtestSink;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::{Value, json};

use super::held_scope::{HeldInput, HeldScope, no_private_runtime, record_not_removed, unrecorded};
use super::held_sweep::note_release_posted;
use super::keyboard::keymap_edit::KeymapEdit;
use super::x11::sink_error::SinkError;
use crate::system::process::{liveness, process_facts};
use entry::StaleEntry;

const RECORD_EXTENSION: &str = "json";
const QUARANTINE_EXTENSION: &str = "unreadable";
const MAX_RECORD_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct HeldJournal {
    dir: PathBuf,
    scope: HeldScope,
    pid: u32,
    instance: String,
}

enum Record {
    Own(StaleEntry),
    Entry(StaleEntry),
    Forget(PathBuf),
    Unreadable(PathBuf),
}

fn process_is_alive(pid: u32, instance: &str) -> bool {
    if instance.is_empty() {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    matches!(
        liveness::identity(pid, instance),
        crate::system::process::identity::Identity::Same
            | crate::system::process::identity::Identity::Unreadable
    )
}

impl HeldJournal {
    /// The journal of this call on `scope`. With no runtime directory the call
    /// refuses: nothing could record what it holds.
    pub(crate) fn open(root: Option<&Path>, scope: HeldScope) -> Result<Self, AdapterError> {
        let dir = root.ok_or_else(no_private_runtime)?;
        Ok(Self::at(dir.to_path_buf(), scope, std::process::id()))
    }

    /// Writes the record empty, before any edge: every later edge is recorded
    /// before it goes out. A process identity that cannot be read, or a
    /// directory that cannot be written, refuses the call.
    pub(crate) fn arm(&self) -> Result<(), AdapterError> {
        self.write_held(&HeldInput::default(), &[])
            .map_err(|error| unrecorded(&error.to_string()))
    }

    pub(crate) fn at(dir: PathBuf, scope: HeldScope, pid: u32) -> Self {
        Self {
            dir,
            scope,
            pid,
            instance: process_facts::peer_instance(std::process::id()).unwrap_or_default(),
        }
    }

    fn own_path(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.pid))
    }

    pub(crate) fn record(&self, held: &HeldInput, remaps: &[KeymapEdit]) -> std::io::Result<()> {
        if held.keys.is_empty() && held.buttons.is_empty() && remaps.is_empty() {
            self.clear();
            return Ok(());
        }
        self.write_held(held, remaps)
    }

    fn write_held(&self, held: &HeldInput, remaps: &[KeymapEdit]) -> std::io::Result<()> {
        self.write([
            ("keys", json!(held.keys)),
            ("buttons", json!(held.buttons)),
            (
                "remaps",
                json!(
                    remaps
                        .iter()
                        .map(|edit| json!({ "keycode": edit.keycode, "keysyms": edit.keysyms }))
                        .collect::<Vec<_>>()
                ),
            ),
            ("keysyms", json!([])),
            ("evdev_buttons", json!([])),
        ])
    }

    fn write<const N: usize>(&self, lists: [(&str, Value); N]) -> std::io::Result<()> {
        let mut entry = json!({
            "scope": self.scope.to_json(),
            "pid": self.pid,
            "instance": self.instance,
        });
        if let Some(map) = entry.as_object_mut() {
            for (key, value) in lists {
                map.insert(key.to_owned(), value);
            }
        }
        self.store(entry)
    }

    fn store(&self, entry: Value) -> std::io::Result<()> {
        if self.instance.is_empty() {
            return Err(std::io::Error::other(
                "The input process identity could not be read",
            ));
        }
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let pending = self.dir.join(format!("{}.json.tmp", self.pid));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&pending)?;
        file.write_all(entry.to_string().as_bytes())?;
        drop(file);
        std::fs::rename(&pending, self.own_path())
    }

    pub(crate) fn clear(&self) {
        let _ = std::fs::remove_file(self.own_path());
    }

    fn classify(&self, path: PathBuf, alive: &dyn Fn(u32, &str) -> bool) -> Option<Record> {
        let (pid, parsed) = read_header(&path)?;
        let instance = parsed
            .as_ref()
            .and_then(|value| value["instance"].as_str())
            .unwrap_or_default();
        let shaped = parsed
            .as_ref()
            .is_some_and(|value| value["scope"].is_object() || value["display"].is_string());
        if shaped && instance.is_empty() {
            return Some(Record::Unreadable(path));
        }
        let own = pid == self.pid && !instance.is_empty() && instance == self.instance;
        if !own && alive(pid, instance) {
            return None;
        }
        let scope = parsed
            .as_ref()
            .and_then(|value| HeldScope::from_json(&value["scope"]));
        let (Some(value), Some(scope)) = (parsed, scope) else {
            return Some(Record::Unreadable(path));
        };
        if !scope.same_endpoint(&self.scope) {
            return scope.endpoint_gone().then_some(Record::Forget(path));
        }
        if scope != self.scope {
            return Some(Record::Forget(path));
        }
        let Some(entry) = StaleEntry::parse(&path, &value) else {
            return Some(Record::Unreadable(path));
        };
        Some(if own {
            Record::Own(entry)
        } else {
            Record::Entry(entry)
        })
    }

    fn scan(&self, alive: &dyn Fn(u32, &str) -> bool) -> Vec<Record> {
        let Ok(listing) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        listing
            .flatten()
            .filter_map(|file| self.classify(file.path(), alive))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn stale_entries(&self, alive: &dyn Fn(u32, &str) -> bool) -> Vec<StaleEntry> {
        self.scan(alive)
            .into_iter()
            .filter_map(|record| match record {
                Record::Entry(entry) => Some(entry),
                _ => None,
            })
            .collect()
    }

    /// Whether a dead process left a record on this endpoint, whoever served
    /// it then. Asked before connecting, with no proof of the server yet.
    pub(crate) fn has_dead_record_on_endpoint(&self) -> bool {
        self.has_dead_record(&|scope| scope.same_endpoint(&self.scope))
    }

    fn has_dead_record(&self, on: &dyn Fn(&HeldScope) -> bool) -> bool {
        let Ok(listing) = std::fs::read_dir(&self.dir) else {
            return false;
        };
        listing.flatten().any(|file| {
            let Some((pid, parsed)) = read_header(&file.path()) else {
                return false;
            };
            let instance = parsed
                .as_ref()
                .and_then(|value| value["instance"].as_str())
                .unwrap_or_default();
            let matching = parsed
                .as_ref()
                .and_then(|value| HeldScope::from_json(&value["scope"]))
                .is_some_and(|scope| on(&scope));
            matching && !process_is_alive(pid, instance)
        })
    }

    /// Releases the readable records of dead calls and says whether a release
    /// of something held was posted and answered.
    pub(crate) fn release_readable_stale(&self, sink: &mut XtestSink) -> bool {
        let mut posted = false;
        for record in self.scan(&process_is_alive) {
            match record {
                Record::Entry(entry) => {
                    if release_entry(sink, &entry).is_ok() {
                        posted |= entry.holds_anything();
                        let _ = remove_released(&entry.path);
                    }
                }
                Record::Forget(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Record::Own(_) | Record::Unreadable(_) => {}
            }
        }
        posted
    }

    /// Recovers pending input, including this process's previous call, while
    /// owning the worker slot. A release it posts is noted for the delivery
    /// that reports it.
    pub(crate) fn release_stale(&self, sink: &mut XtestSink) -> Result<bool, AdapterError> {
        self.release_stale_where(sink, &process_is_alive)
    }

    pub(crate) fn release_stale_where(
        &self,
        sink: &mut XtestSink,
        alive: &dyn Fn(u32, &str) -> bool,
    ) -> Result<bool, AdapterError> {
        let mut unreadable = 0_usize;
        let mut released = false;
        let mut recovered = Ok(());
        let mut removed = Ok(());
        for record in self.scan(alive) {
            match record {
                Record::Entry(entry) | Record::Own(entry) => {
                    let outcome = release_entry(sink, &entry);
                    if outcome.is_ok() {
                        if entry.holds_anything() {
                            released = true;
                            note_release_posted();
                        }
                        removed = removed.and(remove_released(&entry.path));
                    }
                    recovered = recovered.and(outcome);
                }
                Record::Forget(path) => {
                    let _ = std::fs::remove_file(path);
                }
                Record::Unreadable(path) => {
                    quarantine(&path);
                    unreadable += 1;
                }
            }
        }
        if unreadable > 0 {
            return Err(unreadable_record_refusal(unreadable));
        }
        recovered.map_err(|error| error.into_adapter()
            .with_suggestion("Check the held input and retry only after the display connection recovers")
            .with_details(json!({ "cause": "held_input_recovery_failed", "physical_delivery_started": false }))
            .with_disposition(DeliverySemantics::not_delivered()))?;
        removed.map(|()| released)
    }
}

/// Removes the record of a dead call once its release was answered. A record
/// that is already gone is what was asked for.
fn remove_released(path: &Path) -> Result<(), AdapterError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(record_not_removed(&error.to_string()))
        }
        _ => Ok(()),
    }
}

/// A record read without following a symlink and only up to a size no real
/// record reaches; anything else reads as unreadable.
fn read_header(path: &Path) -> Option<(u32, Option<Value>)> {
    if path.extension()?.to_str()? != RECORD_EXTENSION {
        return None;
    }
    let pid = path.file_stem()?.to_str()?.parse().ok()?;
    Some((pid, read_record(path)))
}

fn read_record(path: &Path) -> Option<Value> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn release_entry(sink: &mut XtestSink, entry: &StaleEntry) -> Result<(), SinkError> {
    let mut recovered = Ok(());
    for code in &entry.buttons {
        recovered = recovered.and(sink.button(*code, false));
    }
    for code in &entry.keys {
        recovered = recovered.and(sink.key(*code, false));
    }
    for edit in &entry.remaps {
        recovered = recovered.and(sink.edit_keymap(edit));
    }
    recovered.and(sink.round_trip())
}

fn quarantine(path: &Path) {
    if std::fs::rename(path, path.with_extension(QUARANTINE_EXTENSION)).is_err() {
        let _ = std::fs::remove_file(path);
    }
}

fn unreadable_record_refusal(count: usize) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "A dead input call left a record of held input that cannot be read, so no input was sent",
    )
    .with_suggestion(
        "Check that no key or mouse button is stuck, release it by hand if it is, then retry",
    )
    .with_details(json!({
        "cause": "held_input_record_unreadable",
        "unreadable_records": count,
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

#[path = "held_journal_entry.rs"]
mod entry;

#[path = "held_edges.rs"]
pub(crate) mod edges;

#[cfg(test)]
#[path = "held_journal_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "held_journal_x11_tests.rs"]
mod x11_tests;

#[cfg(test)]
#[path = "held_journal_file_tests.rs"]
mod file_tests;

#[cfg(test)]
#[path = "held_journal_release_tests.rs"]
mod release_tests;
