use super::*;
use crate::{ProcessId, RefMap, SnapshotOwner, WindowInfo, adapter::minimal_accessibility_node};

fn result() -> snapshot::SnapshotResult {
    snapshot::SnapshotResult {
        tree: minimal_accessibility_node("window", "Doc"),
        refmap: RefMap::new(),
        owner: SnapshotOwner::Window(WindowInfo {
            id: "w-1".into(),
            title: "Doc".into(),
            app: "Fixture".into(),
            pid: ProcessId::new(1),
            process_instance: None,
            bounds: None,
            state: Default::default(),
        }),
        snapshot_id: None,
        complete: true,
        nodes_observed: 1,
        identity_unproven: None,
    }
}

#[test]
fn a_body_built_without_the_tree_never_serializes_it() {
    let without = snapshot_body(&result(), None, None, false).unwrap();
    assert!(without.get("tree").is_none());
    let with = snapshot_body(&result(), None, None, true).unwrap();
    assert!(with.get("tree").is_some());
}
