use super::*;
use crate::refs::refs_store::RefStore;
use crate::refs::refs_test_support::HomeGuard;
use crate::storage::private_file_ops::{PrivateFileOps, with_test_ops_override};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn mapped(refs: usize) -> RefMap {
    let mut map = RefMap::new();
    for _ in 0..refs {
        map.allocate(crate::refs::tests::entry("button", Some("OK")));
    }
    map
}

fn load_outcomes() -> Vec<(&'static str, Result<RefMap, AppError>)> {
    vec![
        ("loaded", Ok(mapped(2))),
        (
            "pruned",
            Err(AppError::Adapter(crate::AdapterError::snapshot_not_found(
                "s",
            ))),
        ),
        (
            "corrupt_json",
            Err(AppError::Json(
                serde_json::from_str::<RefMap>("{").unwrap_err(),
            )),
        ),
        (
            "unreadable",
            Err(AppError::Io(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            ))),
        ),
    ]
}

#[test]
fn every_pointer_and_load_outcome_has_exactly_one_state() {
    for pointer in [None, Some("snap-a".to_string())] {
        for (label, outcome) in load_outcomes() {
            let result = classify_latest(pointer.clone(), |_| outcome);
            match (pointer.as_deref(), label, result) {
                (None, _, Ok(Some(LatestSnapshot::Absent))) => {}
                (Some("snap-a"), "loaded", Ok(Some(state))) => {
                    assert_eq!(state.snapshot_id(), Some("snap-a"));
                    assert_eq!(state.ref_count(), Some(2));
                }
                (Some(_), "pruned", Ok(None)) => {}
                (Some(_), "corrupt_json", Err(AppError::Json(_))) => {}
                (Some(_), "unreadable", Err(AppError::Io(_))) => {}
                (pointer, label, _) => panic!("wrong state for {pointer:?} and {label}"),
            }
        }
    }
}

#[test]
fn a_present_latest_snapshot_reports_its_id_and_ref_count() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let id = store.save_new_snapshot(&mapped(3)).unwrap();

    let latest = store.read_latest_snapshot().unwrap();

    assert_eq!(latest.snapshot_id(), Some(id.as_str()));
    assert_eq!(latest.ref_count(), Some(3));
}

struct StalePointerOnce {
    stale: String,
    reads: AtomicUsize,
}

impl PrivateFileOps for StalePointerOnce {
    fn read_private_bounded(&self, path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
        let is_pointer = path.file_name().is_some_and(|n| n == "latest_snapshot_id");
        if is_pointer && self.reads.fetch_add(1, Ordering::Relaxed) == 0 {
            return Ok(self.stale.clone().into_bytes());
        }
        crate::storage::private_file::read_private_bounded_portable(path, max_bytes)
    }
}

#[test]
fn a_snapshot_pruned_by_a_newer_save_is_read_again_from_the_moved_pointer() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let current = store.save_new_snapshot(&mapped(5)).unwrap();
    let ops = StalePointerOnce {
        stale: "sstalepruned".into(),
        reads: AtomicUsize::new(0),
    };

    let latest = with_test_ops_override(Rc::new(ops), || store.read_latest_snapshot().unwrap());

    assert_eq!(latest.snapshot_id(), Some(current.as_str()));
    assert_eq!(latest.ref_count(), Some(5));
}
