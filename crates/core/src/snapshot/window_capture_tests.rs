use super::needs_whole_window;
use crate::locator::live_locator::{ObservationRoot, ObservedTree};
use crate::{AccessibilityNode, WindowInfo};

fn window() -> WindowInfo {
    WindowInfo {
        id: "w-1".into(),
        title: "Fixture".into(),
        app: "Fixture".into(),
        pid: crate::ProcessId::new(1),
        process_instance: Some("test-instance".into()),
        bounds: None,
        state: crate::WindowState::default(),
    }
}

fn node(role: &str, name: &str) -> AccessibilityNode {
    crate::adapter::minimal_accessibility_node(role, name)
}

fn tokened(role: &str, name: &str, token: &str) -> AccessibilityNode {
    let mut node = node(role, name);
    node.identity.retained_object = Some(format!("token:axtok1:{token}"));
    node
}

fn observed(root: AccessibilityNode) -> ObservedTree {
    let window = window();
    crate::adapter::observed_tree(&ObservationRoot::Window(&window), root)
        .expect("the fixture observes")
}

/// A window whose walk stopped at a container: the container keeps the count of
/// what it hid, so a shallow presentation can still offer it as a drill target.
fn cut_window(anchor: AccessibilityNode, ref_able: AccessibilityNode) -> AccessibilityNode {
    let mut hidden = node("group", "Hidden");
    hidden.children = vec![ref_able];
    let mut anchor = anchor;
    anchor.children_count = Some(1);
    anchor.children = Vec::new();
    let mut root = node("window", "Fixture");
    root.children = vec![anchor, hidden];
    root
}

#[test]
fn a_cut_capture_of_tokenless_refs_needs_the_whole_window() {
    let observed = observed(cut_window(node("group", "Sidebar"), node("button", "Save")));

    assert!(needs_whole_window(&observed));
}

#[test]
fn a_cut_capture_whose_refs_carry_tokens_needs_no_second_walk() {
    let observed = observed(cut_window(
        tokened("group", "Sidebar", "sidebar"),
        tokened("button", "Save", "save"),
    ));

    assert!(!needs_whole_window(&observed));
}

/// A cut boundary with nothing a later resolve could re-identify it by is not a
/// drill target, so it is not an entry the census would prove: the capture keeps
/// its single walk even though that boundary omits descendants.
#[test]
fn a_cut_boundary_that_cannot_anchor_a_drill_needs_no_second_walk() {
    let observed = observed(cut_window(
        node("group", ""),
        tokened("button", "Save", "save"),
    ));

    assert!(!needs_whole_window(&observed));
}

#[test]
fn a_capture_that_reached_the_whole_window_needs_no_second_walk() {
    let mut save = node("button", "Save");
    save.children = vec![node("group", "Icon")];
    let mut root = node("window", "Fixture");
    root.children = vec![save];

    assert!(!needs_whole_window(&observed(root)));
}

struct RowsAdapter(std::sync::Mutex<Vec<bool>>);

impl crate::adapter::ObservationOps for RowsAdapter {
    fn observe_tree(
        &self,
        root: ObservationRoot<'_>,
        request: &super::ObservationRequest,
    ) -> Result<ObservedTree, crate::AdapterError> {
        self.0
            .lock()
            .expect("the recorder is not poisoned")
            .push(request.observation_mode.visible_rows);
        crate::adapter::observed_tree(&root, node("window", "Fixture"))
    }

    fn list_windows(
        &self,
        _filter: &crate::adapter::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, crate::AdapterError> {
        Ok(vec![window()])
    }

    fn retains_element_tokens(&self) -> bool {
        true
    }
}

impl crate::adapter::ActionOps for RowsAdapter {}

impl crate::adapter::InputOps for RowsAdapter {}

impl crate::adapter::SystemOps for RowsAdapter {
    fn supported_surfaces(&self) -> Vec<crate::SnapshotSurface> {
        vec![crate::SnapshotSurface::Window]
    }
}

/// A wait counts and finds text over every row, as main did; only the snapshot
/// command trades off-screen rows for speed.
#[test]
fn only_the_snapshot_command_reads_visible_rows_alone() {
    let _home = crate::refs::refs_test_support::HomeGuard::new();
    let adapter = RowsAdapter(Default::default());
    let opts = super::TreeOptions::default();
    let deadline = crate::Deadline::standard().expect("a standard deadline");
    crate::snapshot::build(&adapter, &opts, None, Some("w-1"), deadline).expect("a wait observes");
    let target = crate::snapshot::SnapshotTarget {
        app_name: None,
        window_id: Some("w-1"),
        since: None,
    };
    crate::snapshot::run_with_context(&adapter, &opts, &target, &Default::default(), 2_000)
        .expect("a snapshot observes");

    assert_eq!(
        *adapter.0.lock().expect("the recorder is not poisoned"),
        vec![false, true]
    );
}

/// Answers every walk with a fixture tree and records the shallow and the
/// whole-window read it was asked for, told apart by the depth each requests.
/// The shallow answer is a window cut at its depth limit; the whole-window
/// answer is the same window read to the bottom.
struct WalkAdapter {
    walks: std::sync::Mutex<Vec<(u8, bool)>>,
    census_first: bool,
    tokened: bool,
}

impl WalkAdapter {
    fn new(census_first: bool, tokened: bool) -> Self {
        Self {
            walks: Default::default(),
            census_first,
            tokened,
        }
    }

    fn recorded(&self) -> Vec<(u8, bool)> {
        self.walks
            .lock()
            .expect("the recorder is not poisoned")
            .clone()
    }

    fn entry(&self, role: &str, name: &str, token: &str) -> AccessibilityNode {
        if self.tokened {
            tokened(role, name, token)
        } else {
            node(role, name)
        }
    }

    fn window_tree(&self) -> AccessibilityNode {
        let mut root = cut_window(
            self.entry("group", "Sidebar", "sidebar"),
            self.entry("button", "Save", "save"),
        );
        if self.tokened {
            token(&mut root, "window");
            token(&mut root.children[1], "hidden");
        }
        root
    }
}

/// Stamps the element token a toolkit that keeps its paths issues on a fixture
/// node.
fn token(node: &mut AccessibilityNode, value: &str) {
    node.identity.retained_object = Some(format!("token:axtok1:{value}"));
}

impl crate::adapter::ObservationOps for WalkAdapter {
    fn observe_tree(
        &self,
        _root: ObservationRoot<'_>,
        request: &super::ObservationRequest,
    ) -> Result<ObservedTree, crate::AdapterError> {
        self.walks
            .lock()
            .expect("the recorder is not poisoned")
            .push((request.max_logical_depth, request.observation_mode.skeleton));
        let deep = request.max_logical_depth >= crate::refs::resolve_saved_ref::WHOLE_WINDOW_DEPTH;
        let root = if deep {
            let mut sidebar = self.entry("group", "Sidebar", "sidebar");
            sidebar.children = vec![self.entry("button", "Save", "save")];
            let mut window = node("window", "Fixture");
            window.children = vec![sidebar];
            if self.tokened {
                token(&mut window, "window");
            }
            window
        } else {
            self.window_tree()
        };
        crate::adapter::observed_tree(&ObservationRoot::Window(&window()), root)
    }

    fn list_windows(
        &self,
        _filter: &crate::adapter::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, crate::AdapterError> {
        Ok(vec![window()])
    }

    fn may_retain_element_tokens(&self) -> bool {
        !self.census_first
    }
}

impl crate::adapter::ActionOps for WalkAdapter {}

impl crate::adapter::InputOps for WalkAdapter {}

impl crate::adapter::SystemOps for WalkAdapter {
    fn supported_surfaces(&self) -> Vec<crate::SnapshotSurface> {
        vec![crate::SnapshotSurface::Window]
    }
}

fn skeleton_options() -> super::TreeOptions {
    super::TreeOptions {
        max_depth: 3,
        skeleton: true,
        ..super::TreeOptions::default()
    }
}

fn captured(adapter: &WalkAdapter) -> super::WindowCapture {
    let deadline = crate::Deadline::standard().expect("a standard deadline");
    super::capture_window(adapter, &skeleton_options(), &window(), deadline, false)
        .expect("the window captures")
}

/// The token scan that stands in for the presentation check reads the identity
/// the allocation records: a window whose every node carries a token cannot
/// present an entry the census would prove.
#[test]
fn a_cut_capture_of_tokened_nodes_carries_no_tokenless_node() {
    let mut root = cut_window(
        tokened("group", "Sidebar", "sidebar"),
        tokened("button", "Save", "save"),
    );
    token(&mut root, "window");
    token(&mut root.children[1], "hidden");
    let tokened_window = observed(root.clone());

    assert!(!super::carries_a_tokenless_node(&tokened_window));

    root.children[1].identity.retained_object = None;
    assert!(super::carries_a_tokenless_node(&observed(root)));
}

/// An adapter that may record tokens walks shallow first and keeps that one
/// walk when every entry it presents carries a token, so a skeleton capture of a
/// tokened window costs one depth-three read instead of a whole-window census.
#[test]
fn a_shallow_capture_whose_entries_all_carry_tokens_reads_the_window_once() {
    let adapter = WalkAdapter::new(false, true);
    let capture = captured(&adapter);

    assert_eq!(adapter.recorded(), vec![(3, true)]);
    assert!(capture.identity_unproven.is_none());
    assert!(!capture.observed.is_exhaustive());
}

/// The same shallow walk leaves an entry that cannot re-identify itself without
/// a token, so the capture reads the whole window and presents a cut of it.
#[test]
fn a_shallow_capture_whose_entries_lose_their_tokens_falls_back_to_the_census() {
    let adapter = WalkAdapter::new(false, false);
    let capture = captured(&adapter);

    assert_eq!(adapter.recorded(), vec![(3, true), (128, false)]);
    assert!(capture.identity_unproven.is_none());
    assert!(capture.observed.is_exhaustive());
}

/// A platform that never records a token cannot present a tokened entry, so its
/// census runs first and the shallow walk stays the fallback of a census that
/// fails: no capture pays for both walks in that order.
#[test]
fn an_adapter_that_never_records_tokens_reads_the_whole_window_first() {
    let adapter = WalkAdapter::new(true, false);
    let capture = captured(&adapter);

    assert_eq!(adapter.recorded(), vec![(128, false)]);
    assert!(capture.observed.is_exhaustive());
}
