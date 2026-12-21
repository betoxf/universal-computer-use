use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use super::front_guard_machine::Ownership;
use super::front_process::FrontProcess;
use super::front_target::FrontTarget;
use super::front_view::FrontView;
use super::front_window::FrontWindow;
use crate::adapter::PlatformAdapter;

/// What the guard learns about the command's target while it runs, shared by
/// the watcher thread and the extension that follows the lease release: the
/// processes it has described, the process the command turned out to act on,
/// and the descendants the target has spawned since the capture.
pub(crate) struct FrontShared {
    target: FrontTarget,
    captured_ms: AtomicU64,
    processes: Mutex<HashMap<u32, Option<FrontProcess>>>,
    learned: OnceLock<u32>,
    attributing: AtomicBool,
    descendants: Mutex<Vec<u32>>,
}

impl FrontShared {
    pub(crate) fn new(target: FrontTarget) -> Self {
        Self {
            target,
            captured_ms: AtomicU64::new(0),
            processes: Mutex::new(HashMap::new()),
            learned: OnceLock::new(),
            attributing: AtomicBool::new(true),
            descendants: Mutex::new(Vec::new()),
        }
    }

    /// The process the command acts on: the one it named, or the one it
    /// turned out to launch.
    /// The process whose descendants the command may have spawned: the one it
    /// named, the one it turned out to launch, or for a launch not yet
    /// attributed to a process, this process, which starts what it launches.
    pub(crate) fn root(&self) -> Option<u32> {
        self.target
            .pid
            .or_else(|| self.learned.get().copied())
            .or_else(|| self.target.forwarded.then(std::process::id))
    }

    /// Lists the processes the root spawned since the capture and keeps them
    /// as the target's. Says whether any is still running.
    pub(crate) fn list_descendants(&self, adapter: &dyn PlatformAdapter) -> bool {
        let Some(root) = self.root() else {
            return false;
        };
        let spawned = adapter
            .spawned_descendants(root, self.captured_ms())
            .unwrap_or_default();
        let running = !spawned.is_empty();
        self.set_descendants(spawned);
        running
    }

    pub(crate) fn captured_ms(&self) -> u64 {
        self.captured_ms.load(Ordering::Relaxed)
    }

    pub(crate) fn set_captured_ms(&self, ms: u64) {
        self.captured_ms.store(ms, Ordering::Relaxed);
    }

    pub(crate) fn learn(&self, pid: u32) {
        let _ = self.learned.set(pid);
    }

    /// Ends the window in which the target could still claim a window it has
    /// not named. The command has returned: a launch that came back without
    /// naming the process it acted on cannot turn a window that was already
    /// open into its own, so such a window is the user's from here on.
    pub(crate) fn close_attribution(&self) {
        self.attributing.store(false, Ordering::Relaxed);
    }

    fn attribution_pending(&self) -> bool {
        self.target.is_launch()
            && self.learned.get().is_none()
            && self.attributing.load(Ordering::Relaxed)
    }

    pub(crate) fn set_descendants(&self, pids: Vec<u32>) {
        if let Ok(mut known) = self.descendants.lock() {
            *known = pids;
        }
    }

    pub(crate) fn owns_spawned(&self, pid: u32) -> bool {
        self.is_descendant(pid)
    }

    fn is_descendant(&self, pid: u32) -> bool {
        self.descendants
            .lock()
            .is_ok_and(|known| known.contains(&pid))
    }

    /// What `window` is to the target, for the front guard's one decision: the
    /// process the command named or learned, a process the target spawned after
    /// the capture, or what `FrontTarget::owns` says from the process's
    /// executable and start. A window the target could still turn out to own is
    /// `Unattributed`: a launch names the process it acted on only when it
    /// returns, and raising a window that instance already had is exactly what
    /// such a launch does before then.
    /// Reads the facts of the processes that own the front and the top window,
    /// once each, so a later `owns` needs no adapter.
    pub(crate) fn prefetch(&self, adapter: &dyn PlatformAdapter, view: &FrontView) {
        for window in [view.focused.as_ref(), view.top.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Ok(mut known) = self.processes.lock() {
                known
                    .entry(window.pid)
                    .or_insert_with(|| adapter.front_process(window.pid));
            }
        }
    }

    pub(crate) fn owns(&self, window: &FrontWindow, is_new: bool) -> Ownership {
        if self.learned.get() == Some(&window.pid) || self.is_descendant(window.pid) {
            return Ownership::Ours;
        }
        if self.target.owns(
            window,
            is_new,
            || {
                self.processes
                    .lock()
                    .map_or(None, |known| known.get(&window.pid).cloned().flatten())
            },
            self.captured_ms(),
        ) {
            return Ownership::Ours;
        }
        if self.attribution_pending() {
            return Ownership::Unattributed;
        }
        Ownership::NotOurs
    }
}
