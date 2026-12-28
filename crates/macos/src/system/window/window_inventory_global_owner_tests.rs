use super::*;
use crate::system::process::process_identity::PidOwnership;

/// The global list behind `screenshot --window-id` and the `snapshot
/// --window-id` fallback: one eligible owner is a process with a denied identity whose
/// identity libproc refuses. The readable window must still be listed.
#[test]
fn global_list_keeps_readable_windows_beside_a_foreign_owner() {
    let owners = owners(&[(10, 100.0), (418, 200.0)], Some(10));
    let all = [record(10, 1, "Target"), record(418, 2, "VM")];
    let tokens: FxHashMap<i32, String> = all
        .iter()
        .map(|r| (r.pid, r.process_instance.clone().unwrap()))
        .collect();

    let windows = capture_global_with(
        false,
        || Ok(owners.clone()),
        |pids| {
            let mut records: Vec<_> = all
                .iter()
                .filter(|r| pids.contains(&r.pid))
                .cloned()
                .collect();
            crate::system::window::cg_window_owner::capture_process_instances_with(
                &mut records,
                Deadline::after(1000).unwrap(),
                |pid| {
                    Ok(if pid == 418 {
                        PidOwnership::Denied
                    } else {
                        PidOwnership::Owned(tokens[&pid].clone())
                    })
                },
            )?;
            Ok(records)
        },
        |_| Ok(ax_state(Some((Some("Target".into()), Some(1))))),
    )
    .unwrap();

    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].id, "w-1");
}
