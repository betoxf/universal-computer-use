use super::*;
use crate::{
    AppInfo, ErrorCode, ProcessId, RefMap, SnapshotOwner, WindowInfo, WindowState,
    adapter::minimal_accessibility_node, refs::refs_test_support::HomeGuard,
};

fn node(
    role: &str,
    name: &str,
    ref_id: Option<&str>,
    kids: Vec<AccessibilityNode>,
) -> AccessibilityNode {
    let mut node = minimal_accessibility_node(role, name);
    node.ref_id = ref_id.map(str::to_owned);
    node.children = kids;
    node
}

fn result(tree: AccessibilityNode, window_id: &str) -> SnapshotResult {
    SnapshotResult {
        tree,
        refmap: RefMap::new(),
        owner: SnapshotOwner::Window(WindowInfo {
            id: window_id.into(),
            title: "Doc".into(),
            app: "Fixture".into(),
            pid: ProcessId::new(1),
            process_instance: None,
            bounds: None,
            state: WindowState::default(),
        }),
        snapshot_id: None,
        complete: true,
        nodes_observed: 0,
        identity_unproven: None,
    }
}

fn opts() -> TreeOptions {
    crate::adapter::TreeOptions::default()
}

fn form(value: &str) -> AccessibilityNode {
    let mut field = node("textfield", "Name", Some("@e2"), vec![]);
    field.identity.value = Some(value.into());
    node(
        "window",
        "Doc",
        None,
        vec![node("button", "OK", Some("@e1"), vec![]), field],
    )
}

fn baseline_of(result: &SnapshotResult) -> Baseline {
    let bytes = Baseline::capture(result, &opts()).expect("baseline fits");
    let mut baseline: Baseline = serde_json::from_slice(&bytes).expect("baseline parses");
    baseline.snapshot_id = "sold".into();
    baseline
}

fn apply(baseline: &Baseline, live: &SnapshotResult) -> Result<Value, AppError> {
    baseline.check_scope(live, &opts())?;
    let mut body = json!({ "snapshot_id": "snew" });
    baseline.apply(live, &mut body);
    Ok(body)
}

#[test]
fn an_identical_tree_is_unchanged_and_carries_no_tree() {
    let old = result(form("a"), "w1");
    let body = apply(&baseline_of(&old), &result(form("a"), "w1")).unwrap();
    assert_eq!(body["unchanged"], true);
    assert!(body.get("tree").is_none() && body.get("delta").is_none());
}

#[test]
fn a_changed_and_an_added_node_are_each_reported_once() {
    let old = result(form("a"), "w1");
    let mut live = form("b");
    live.children
        .push(node("checkbox", "Agree", Some("@s9:e3"), vec![]));
    let body = apply(&baseline_of(&old), &result(live, "w1")).unwrap();
    let delta = &body["delta"];
    assert_eq!(delta["updated"].as_array().unwrap().len(), 1);
    assert_eq!(delta["updated"][0]["path"], "0.1");
    assert_eq!(delta["updated"][0]["value"], "b");
    assert_eq!(delta["added"].as_array().unwrap().len(), 1);
    assert_eq!(delta["added"][0]["ref_id"], "@s9:e3");
    assert_eq!(delta["removed"], json!([]));
    assert_eq!(body["since"], "sold");
    assert!(body.get("unchanged").is_none());
}

#[test]
fn a_removed_node_names_its_baseline_ref() {
    let old = result(form("a"), "w1");
    let mut live = form("a");
    live.children.truncate(1);
    let body = apply(&baseline_of(&old), &result(live, "w1")).unwrap();
    assert_eq!(body["delta"]["removed"][0]["ref_id"], "@sold:e2");
}

#[test]
fn an_incomplete_read_never_reports_a_removal_or_unchanged() {
    let old = result(form("a"), "w1");
    let mut live = result(node("window", "Doc", None, vec![]), "w1");
    live.complete = false;
    let body = apply(&baseline_of(&old), &live).unwrap();
    assert_eq!(body["delta"]["removed"], json!([]));
    assert!(body.get("unchanged").is_none());

    let mut partial = result(form("a"), "w1");
    partial.complete = false;
    let body = apply(&baseline_of(&partial), &result(form("a"), "w1")).unwrap();
    assert!(body.get("unchanged").is_none());
}

#[test]
fn another_window_or_option_set_is_an_argument_error() {
    let baseline = baseline_of(&result(form("a"), "w1"));
    let other_window = apply(&baseline, &result(form("a"), "w2"));
    let mut narrowed = opts();
    narrowed.interactive_only = true;
    let other_opts = baseline.check_scope(&result(form("a"), "w1"), &narrowed);
    for outcome in [other_window.map(|_| ()), other_opts] {
        match outcome {
            Err(AppError::Adapter(error)) => assert_eq!(error.code, ErrorCode::InvalidArgs),
            other => panic!("expected InvalidArgs, got {other:?}"),
        }
    }
}

#[test]
fn another_process_or_instance_is_an_argument_error_for_window_and_application_owners() {
    for application_owner in [false, true] {
        let make_result = |pid, instance: &str| {
            let mut snapshot = result(form("a"), "w1");
            snapshot.owner = if application_owner {
                SnapshotOwner::Application(AppInfo {
                    name: "Fixture".into(),
                    pid: ProcessId::new(pid),
                    bundle_id: None,
                    process_instance: Some(instance.into()),
                    presentation: None,
                    aliases: vec![],
                })
            } else {
                let SnapshotOwner::Window(mut window) = snapshot.owner else {
                    unreachable!()
                };
                window.pid = ProcessId::new(pid);
                window.process_instance = Some(instance.into());
                SnapshotOwner::Window(window)
            };
            snapshot
        };
        let baseline = baseline_of(&make_result(1, "first"));
        assert!(
            baseline
                .check_scope(&make_result(1, "first"), &opts())
                .is_ok()
        );
        for live in [make_result(2, "first"), make_result(1, "second")] {
            match baseline.check_scope(&live, &opts()) {
                Err(AppError::Adapter(error)) => assert_eq!(error.code, ErrorCode::InvalidArgs),
                other => panic!("expected InvalidArgs, got {other:?}"),
            }
        }
    }
}

#[test]
fn a_secure_value_is_neither_stored_nor_compared() {
    let secure_field = |value: &str| {
        let mut field = node("textfield", "Password", None, vec![]);
        field.identity.value = Some(value.into());
        field.presentation.states.push(state::SECURE.into());
        node("window", "Doc", None, vec![field])
    };
    let old = result(secure_field("hunter2-secret"), "w1");
    let bytes = Baseline::capture(&old, &opts()).unwrap();
    assert!(
        !String::from_utf8(bytes.clone())
            .unwrap()
            .contains("hunter2")
    );
    let baseline: Baseline = serde_json::from_slice(&bytes).unwrap();
    let body = apply(&baseline, &result(secure_field("changed"), "w1")).unwrap();
    assert_eq!(body["unchanged"], true);
}

#[test]
fn an_oversized_tree_saves_no_baseline() {
    let kids = (0..40_000)
        .map(|i| node("button", &format!("b{i}"), Some("@e1"), vec![]))
        .collect();
    let big = result(node("window", "Doc", None, kids), "w1");
    assert!(Baseline::capture(&big, &opts()).is_none());
}

#[test]
fn a_saved_baseline_loads_and_missing_ones_are_reported() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let live = result(form("a"), "w1");
    let bytes = Baseline::capture(&live, &opts());
    let with = store
        .save_new_snapshot_with_baseline(&live.refmap, bytes.as_deref(), false)
        .unwrap();
    let without = store.save_new_snapshot(&live.refmap).unwrap();
    assert!(Baseline::load(&store, &with).is_ok());
    match Baseline::load(&store, &without) {
        Err(AppError::Adapter(error)) => assert_eq!(error.code, ErrorCode::InvalidArgs),
        other => panic!("expected InvalidArgs, got {:?}", other.err()),
    }
    match Baseline::load(&store, "snosuchid") {
        Err(AppError::Adapter(error)) => assert_eq!(error.code, ErrorCode::SnapshotNotFound),
        other => panic!("expected SnapshotNotFound, got {:?}", other.err()),
    }
}

#[test]
fn rewriting_a_snapshot_invalidates_its_baseline() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let mut live = result(form("a"), "w1");
    let root = crate::adapter::minimal_ref_entry("button", Some("OK"));
    let root_ref = live.refmap.allocate(root.clone());
    let bytes = Baseline::capture(&live, &opts()).unwrap();

    for drill in [true, false] {
        let snapshot_id = store
            .save_new_snapshot_with_baseline(&live.refmap, Some(&bytes), false)
            .unwrap();
        assert!(Baseline::load(&store, &snapshot_id).is_ok());
        if drill {
            store
                .update_existing_snapshot(&snapshot_id, &root_ref, &root, |map| {
                    map.allocate(crate::adapter::minimal_ref_entry("button", Some("New")));
                    Ok(())
                })
                .unwrap();
        } else {
            store.save_snapshot(&snapshot_id, &live.refmap).unwrap();
        }
        match Baseline::load(&store, &snapshot_id) {
            Err(AppError::Adapter(error)) => {
                assert_eq!(error.code, ErrorCode::InvalidArgs);
                assert!(error.message.contains("has no baseline to compare against"));
            }
            other => panic!("expected InvalidArgs, got {:?}", other.err()),
        }
    }
}

struct FailingCacheWrite;

impl crate::PrivateFileOps for FailingCacheWrite {
    fn write_cache_atomic(&self, _path: &std::path::Path, _bytes: &[u8]) -> std::io::Result<()> {
        Err(std::io::Error::other("disk full"))
    }
}

#[test]
fn a_failed_baseline_write_still_saves_the_snapshot_without_a_baseline() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let live = result(form("a"), "w1");
    let bytes = Baseline::capture(&live, &opts());
    let saved = crate::storage::private_file_ops::with_test_ops_override(
        std::rc::Rc::new(FailingCacheWrite),
        || store.save_new_snapshot_with_baseline(&live.refmap, bytes.as_deref(), false),
    )
    .unwrap();
    assert!(store.active_snapshot_dir(&saved).is_ok());
    assert_eq!(
        store.latest_snapshot_id().unwrap().as_deref(),
        Some(&*saved)
    );
    assert!(
        !store
            .active_snapshot_dir(&saved)
            .unwrap()
            .join(BASELINE_FILE)
            .exists()
    );
}

#[test]
fn capture_stops_recording_nodes_once_the_budget_is_spent() {
    let kids = (0..100)
        .map(|i| node("button", &format!("b{i}"), None, vec![]))
        .collect();
    let tree = node("window", "Doc", None, kids);
    let (mut nodes, mut budget) = (Vec::new(), 5 * NODE_OVERHEAD);
    assert!(nodes_of(&tree, "0", &mut budget, &mut nodes).is_none());
    assert!(nodes.len() < 6);
}

struct OneWindow;

impl crate::adapter::ObservationOps for OneWindow {
    fn observe_tree(
        &self,
        root: crate::locator::live_locator::ObservationRoot<'_>,
        _request: &crate::locator::live_locator::ObservationRequest,
    ) -> Result<crate::locator::live_locator::ObservedTree, crate::AdapterError> {
        crate::adapter::observed_tree(&root, form("a"))
    }

    fn list_windows(
        &self,
        _filter: &crate::adapter::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, crate::AdapterError> {
        let SnapshotOwner::Window(window) = result(form("a"), "w-1").owner else {
            unreachable!()
        };
        Ok(vec![window])
    }
}

impl crate::adapter::ActionOps for OneWindow {}
impl crate::adapter::InputOps for OneWindow {}
impl crate::adapter::SystemOps for OneWindow {}

#[test]
fn a_scope_mismatch_fails_before_anything_is_saved() {
    let _home = HomeGuard::new();
    let store = RefStore::new().unwrap();
    let other = baseline_of(&result(form("a"), "another-window"));
    let target = crate::snapshot::SnapshotTarget {
        app_name: Some("Fixture"),
        window_id: None,
        since: Some(&other),
    };
    let context = crate::CommandContext::default();
    let failed = crate::snapshot::run_with_context(&OneWindow, &opts(), &target, &context, 1_000);
    match failed {
        Err(AppError::Adapter(error)) => assert_eq!(error.code, ErrorCode::InvalidArgs),
        other => panic!("expected InvalidArgs, got {:?}", other.map(|_| ())),
    }
    assert_eq!(store.latest_snapshot_id().unwrap(), None);

    let same = baseline_of(&result(form("a"), "w-1"));
    let target = crate::snapshot::SnapshotTarget {
        since: Some(&same),
        ..target
    };
    let saved = crate::snapshot::run_with_context(&OneWindow, &opts(), &target, &context, 1_000);
    assert!(saved.is_ok() && store.latest_snapshot_id().unwrap().is_some());
}
