use super::cg_window::{
    WindowRecord, WindowRecordScope, ensure_before_deadline, window_records_until,
};
use crate::system::process::process_identity::PidOwnership;
use agent_desktop_core::{AdapterError, Deadline};

/// Reads each owner's identity and drops the records of owners that are gone
/// or whose identity libproc denies, so an unreadable neighbor never blocks a
/// readable window. A record kept always carries its instance. A scope that
/// names one pid or one window still fails on a denied owner, since the
/// caller asked for exactly that owner.
pub(crate) fn capture_process_instances(
    records: &mut Vec<WindowRecord>,
    deadline: Deadline,
    scope: WindowRecordScope<'_>,
) -> Result<(), AdapterError> {
    capture_process_instances_with(records, deadline, |pid| {
        admit_owner(
            crate::system::process::process_identity::classify_owner(pid)?,
            pid,
            scope,
        )
    })
}

fn admit_owner(
    ownership: PidOwnership,
    pid: i32,
    scope: WindowRecordScope<'_>,
) -> Result<PidOwnership, AdapterError> {
    match ownership {
        PidOwnership::Denied if scope.names_one_owner() => {
            Err(crate::system::process::process_identity::denied_owner_error(pid))
        }
        ownership => Ok(ownership),
    }
}

/// Window records for the pids an app name resolved to. When none survive, it
/// fails with the permission error if every live pid is denied, so an app
/// whose windows were all dropped is not reported as having none. Owners are
/// read again only for an empty result, never on the hot path.
pub(super) fn app_records_until(
    deadline: Deadline,
    pids: &rustc_hash::FxHashSet<i32>,
) -> Result<Vec<WindowRecord>, AdapterError> {
    let records = window_records_until(deadline, WindowRecordScope::Pids(pids))?;
    if records.is_empty() {
        require_readable_app_owner_with(
            pids,
            crate::system::process::process_identity::classify_owner,
        )?;
    }
    Ok(records)
}

fn require_readable_app_owner_with(
    pids: &rustc_hash::FxHashSet<i32>,
    mut resolve: impl FnMut(i32) -> Result<PidOwnership, AdapterError>,
) -> Result<(), AdapterError> {
    let mut sorted = pids.iter().copied().collect::<Vec<_>>();
    sorted.sort_unstable();
    let mut first_denied = None;
    for pid in sorted {
        match resolve(pid)? {
            PidOwnership::Denied => {
                first_denied.get_or_insert(pid);
            }
            PidOwnership::Owned(_) => return Ok(()),
            PidOwnership::Gone => {}
        }
    }
    first_denied.map_or(Ok(()), |pid| {
        Err(crate::system::process::process_identity::denied_owner_error(pid))
    })
}

pub(super) fn capture_process_instances_with(
    records: &mut Vec<WindowRecord>,
    deadline: Deadline,
    mut resolve: impl FnMut(i32) -> Result<PidOwnership, AdapterError>,
) -> Result<(), AdapterError> {
    let mut owners = std::collections::HashMap::<i32, Option<String>>::new();
    for mut record in std::mem::take(records) {
        ensure_before_deadline(deadline)?;
        let instance = match owners.entry(record.pid) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(match resolve(record.pid)? {
                    PidOwnership::Owned(instance) => Some(instance),
                    PidOwnership::Denied | PidOwnership::Gone => None,
                })
            }
        };
        if let Some(instance) = instance {
            record.process_instance = Some(instance.clone());
            records.push(record);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "cg_window_owner_tests.rs"]
mod tests;
