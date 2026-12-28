//! A tree that a higher integrity level hides from this process.
//!
//! User Interface Privilege Isolation lets a medium-integrity client reach an
//! elevated window and read none of its children, with no UI Automation error.
//! A walk that visited only the root of such a process is a refusal, never a
//! complete empty tree.

use agent_desktop_core::{AdapterError, ErrorCode, ProcessId};

use crate::input::elevation::{current_process_integrity_rid, process_integrity_rid};

pub(crate) fn require_tree_readable(
    target: ProcessId,
    nodes_visited: u64,
) -> Result<(), AdapterError> {
    refuse_when_hidden(
        current_process_integrity_rid(),
        process_integrity_rid(target),
        nodes_visited,
    )
}

pub(crate) fn refuse_when_hidden(
    own_rid: Option<u32>,
    target_rid: Option<u32>,
    nodes_visited: u64,
) -> Result<(), AdapterError> {
    match (own_rid, target_rid) {
        (Some(own), Some(target)) if target > own && nodes_visited <= 1 => {
            Err(hidden_by_integrity())
        }
        _ => Ok(()),
    }
}

fn hidden_by_integrity() -> AdapterError {
    AdapterError::new(
        ErrorCode::PermDenied,
        "The target process runs at a higher integrity level than this process, so its accessibility tree is not readable",
    )
    .with_suggestion(
        "Run agent-desktop at the target's integrity level, or observe a window that does not cross the UIPI boundary",
    )
    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
}

#[cfg(test)]
#[path = "observe_integrity_tests.rs"]
mod tests;
