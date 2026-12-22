//! Which of the running processes of one program are separate applications.
//!
//! A multi-process program runs its main process and its helpers from the
//! same executable. Only the main process is the application a launch can
//! attach to; the helpers belong to it.

use std::collections::HashSet;

use super::super::process_identity::ProcessIdentity;
use super::super::process_table::ProcessRow;

/// When the process at `pid` started, in milliseconds since the Unix epoch.
pub(super) fn started_ms_of(pid: u32) -> Option<u64> {
    ProcessIdentity::capture(agent_desktop_core::ProcessId::new(pid))
        .ok()
        .flatten()
        .map(ProcessIdentity::started_unix_ms)
}

/// The rows that are not helpers of another row in the set.
///
/// A row is a helper when its parent is another row of the set and that
/// parent started no later than the row: a parent that started later is a
/// recycled pid, not the process that created the row. A row whose start or
/// whose parent's start cannot be read stays a root, so that an unreadable
/// process makes a launch ask for a choice rather than guess. If every row
/// would count as a helper the set is returned unchanged, because a root
/// that cannot be found must not hide every candidate.
pub(super) fn same_image_roots(
    rows: Vec<ProcessRow>,
    started_ms: impl Fn(u32) -> Option<u64>,
) -> Vec<ProcessRow> {
    let members: HashSet<u32> = rows.iter().map(|row| row.pid.get()).collect();
    let is_helper = |row: &ProcessRow| {
        let parent = row.parent.get();
        if parent == row.pid.get() || !members.contains(&parent) {
            return false;
        }
        matches!(
            (started_ms(parent), started_ms(row.pid.get())),
            (Some(parent_start), Some(own_start)) if parent_start <= own_start
        )
    };
    let roots: Vec<ProcessRow> = rows.iter().filter(|row| !is_helper(row)).cloned().collect();
    if roots.is_empty() { rows } else { roots }
}

#[cfg(test)]
#[path = "launch_roots_tests.rs"]
mod tests;
