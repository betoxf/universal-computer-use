use super::{EarlyStop, matches_needed};
use crate::EarlyStopProgress;
use crate::{
    IdentityPredicate, LocatorMaterialization, LocatorQuery, LocatorResolveRequest,
    LocatorSelection, ObservationSource, ObservedSubtree, ObservedTree, evaluate_locator_tree,
    locator::live_locator::{LocatorStats, test_support::evidence},
};

#[test]
fn only_a_bounded_selection_has_a_stop_count() {
    assert_eq!(matches_needed(LocatorSelection::First), Some(1));
    assert_eq!(matches_needed(LocatorSelection::Nth(2)), Some(3));
    assert_eq!(matches_needed(LocatorSelection::Limit(3)), Some(3));
    assert_eq!(matches_needed(LocatorSelection::Limit(0)), None);
    assert_eq!(matches_needed(LocatorSelection::All { limit: None }), None);
    assert_eq!(
        matches_needed(LocatorSelection::All { limit: Some(50) }),
        None
    );
    assert_eq!(matches_needed(LocatorSelection::Count), None);
    assert_eq!(matches_needed(LocatorSelection::Last), None);
    assert_eq!(matches_needed(LocatorSelection::Strict), None);
}

#[test]
fn a_query_that_reads_below_a_node_never_stops_the_walk() {
    let mut nested = button_query();
    nested.has_text = Some("x".into());
    assert!(EarlyStop::for_selection(&nested, LocatorSelection::First).is_none());
    let mut with_id = button_query();
    with_id.identity.native_id = Some("id".into());
    assert!(EarlyStop::for_selection(&with_id, LocatorSelection::First).is_none());
    assert!(EarlyStop::for_selection(&button_query(), LocatorSelection::First).is_some());
}

fn tokenized_button(id: usize) -> crate::LocatorEvidence {
    let mut item = evidence("button", None);
    item.identifiers = item.identifiers.with_element_token(&format!("tok-{id}"));
    item
}

#[test]
fn the_walk_stops_at_the_selected_match_and_not_before() {
    for (selection, needed) in [
        (LocatorSelection::First, 1),
        (LocatorSelection::Nth(1), 2),
        (LocatorSelection::Limit(3), 3),
    ] {
        let stop = EarlyStop::for_selection(&button_query(), selection).unwrap();
        let mut progress = EarlyStopProgress::default();
        for read in 1..=needed {
            assert!(
                !progress.stopped(),
                "{selection:?} stopped before read {read}"
            );
            progress.note(Some(&stop), &evidence("group", None));
            assert!(!progress.stopped());
            progress.note(Some(&stop), &tokenized_button(read as usize));
        }
        assert!(progress.stopped(), "{selection:?} must stop after {needed}");
    }
}

#[test]
fn a_tokenless_match_keeps_the_walk_running_for_a_full_capture_proof() {
    let first = EarlyStop::for_selection(&button_query(), LocatorSelection::First).unwrap();
    let mut progress = EarlyStopProgress::default();
    progress.note(Some(&first), &evidence("button", None));
    assert!(!progress.stopped());
    progress.note(Some(&first), &tokenized_button(1));
    assert!(!progress.stopped());

    let limit = EarlyStop::for_selection(&button_query(), LocatorSelection::Limit(2)).unwrap();
    let mut mixed = EarlyStopProgress::default();
    mixed.note(Some(&limit), &tokenized_button(1));
    assert!(!mixed.stopped());
    mixed.note(Some(&limit), &evidence("button", None));
    assert!(!mixed.stopped());
}

#[test]
fn an_unbounded_selection_never_stops() {
    assert!(
        EarlyStop::for_selection(&button_query(), LocatorSelection::All { limit: None }).is_none()
    );
    let mut progress = EarlyStopProgress::default();
    for _ in 0..100 {
        progress.note(None, &evidence("button", None));
    }
    assert!(!progress.stopped());
}

#[derive(Clone)]
struct Shape(Vec<Shape>);

fn shapes(height: u32) -> Vec<Shape> {
    if height == 1 {
        return vec![Shape(Vec::new())];
    }
    let below = shapes(height - 1);
    let mut all = vec![Shape(Vec::new())];
    for first in &below {
        all.push(Shape(vec![first.clone()]));
        for second in &below {
            all.push(Shape(vec![first.clone(), second.clone()]));
            for third in &below {
                all.push(Shape(vec![first.clone(), second.clone(), third.clone()]));
            }
        }
    }
    all
}

fn size(shape: &Shape) -> usize {
    1 + shape.0.iter().map(size).sum::<usize>()
}

struct Walk<'a> {
    stop: Option<&'a EarlyStop>,
    progress: EarlyStopProgress,
    matching: u64,
    next: usize,
}

impl Walk<'_> {
    fn visit(&mut self, shape: &Shape) -> ObservedSubtree {
        let index = self.next;
        self.next += 1;
        let role = if self.matching >> index & 1 == 1 {
            "button"
        } else {
            "group"
        };
        let mut node_evidence = evidence(role, None);
        if role == "button" {
            node_evidence.identifiers = node_evidence
                .identifiers
                .with_element_token(&format!("tok-{index}"));
        }
        self.progress.note(self.stop, &node_evidence);
        let mut children = Vec::new();
        let mut complete = true;
        for (child_index, child) in shape.0.iter().enumerate() {
            if self.progress.stopped() {
                complete = false;
                self.next += size_of_rest(&shape.0[child_index..]);
                break;
            }
            let subtree = self.visit(child);
            complete &= subtree.is_complete();
            children.push(
                subtree
                    .with_source_child_index(child_index)
                    .with_predecessors_complete(true),
            );
        }
        ObservedSubtree::new(node_evidence, children, complete, None)
    }
}

fn size_of_rest(rest: &[Shape]) -> usize {
    rest.iter().map(size).sum()
}

fn observe(shape: &Shape, matching: u64, stop: Option<&EarlyStop>) -> ObservedTree {
    let mut walk = Walk {
        stop,
        progress: EarlyStopProgress::default(),
        matching,
        next: 0,
    };
    let root = walk.visit(shape);
    let complete = root.is_complete();
    ObservedTree::from_roots(
        vec![root],
        ObservationSource::Window {
            window: crate::locator::live_locator::test_support::window(),
            surface: crate::SnapshotSurface::Window,
            renderer_accessibility_forced: false,
        },
        LocatorStats::default(),
        complete,
    )
    .unwrap()
}

fn request(selection: LocatorSelection) -> LocatorResolveRequest {
    LocatorResolveRequest {
        selection,
        deadline: crate::Deadline::after(5_000).unwrap(),
        max_raw_depth: 50,
        surface: None,
        materialization: LocatorMaterialization::None,
    }
}

/// Property: for every tree of height at most 3 with fan-out at most 3, every
/// choice of matching nodes and every bounded selection, a walk that stops
/// early selects the same nodes as a walk of the whole tree, and it is
/// authoritative whenever the whole tree holds enough matches.
#[test]
fn an_early_stopped_selection_equals_the_full_walk_for_every_small_tree() {
    let selections = [
        LocatorSelection::First,
        LocatorSelection::Nth(0),
        LocatorSelection::Nth(1),
        LocatorSelection::Nth(2),
        LocatorSelection::Limit(1),
        LocatorSelection::Limit(2),
        LocatorSelection::Limit(3),
    ];
    let mut cases = 0u64;
    for shape in shapes(3) {
        for matching in 0..(1u64 << size(&shape)) {
            for selection in selections {
                let stop = EarlyStop::for_selection(&button_query(), selection).unwrap();
                let full = evaluate_locator_tree(
                    observe(&shape, matching, None),
                    &button_query(),
                    &request(selection),
                )
                .unwrap();
                let early = evaluate_locator_tree(
                    observe(&shape, matching, Some(&stop)),
                    &button_query(),
                    &request(selection),
                )
                .unwrap();
                let orders = |resolution: &crate::LocatorResolution| {
                    resolution
                        .matches
                        .iter()
                        .map(|found| found.document_order)
                        .collect::<Vec<_>>()
                };
                let needed = matches_needed(selection).unwrap() as usize;
                let available = matching.count_ones() as usize;
                if available >= needed {
                    assert!(early.meta.selection_complete, "{selection:?} {matching:b}");
                }
                if early.meta.selection_complete {
                    assert_eq!(orders(&early), orders(&full), "{selection:?} {matching:b}");
                }
                cases += 1;
            }
        }
    }
    assert!(cases > 100_000, "enumerated {cases} cases");
}

#[test]
fn a_match_whose_earlier_sibling_is_unread_is_not_authoritative() {
    let shape = Shape(vec![Shape(vec![Shape(Vec::new())]), Shape(Vec::new())]);
    let mut tree = observe(&shape, 0b1000, None);
    tree.nodes[1].completeness.subtree_complete = false;
    tree.nodes[0].completeness.subtree_complete = false;
    tree.structurally_complete = false;
    let resolution =
        evaluate_locator_tree(tree, &button_query(), &request(LocatorSelection::First)).unwrap();
    assert!(!resolution.meta.selection_complete);
}

#[test]
fn a_limit_that_stopped_early_reports_truncated() {
    let shape = Shape(vec![
        Shape(Vec::new()),
        Shape(Vec::new()),
        Shape(Vec::new()),
    ]);
    let stop = EarlyStop::for_selection(&button_query(), LocatorSelection::Limit(2)).unwrap();
    let resolution = evaluate_locator_tree(
        observe(&shape, 0b1110, Some(&stop)),
        &button_query(),
        &request(LocatorSelection::Limit(2)),
    )
    .unwrap();
    assert_eq!(resolution.matches.len(), 2);
    assert!(resolution.meta.truncated);
    assert!(!resolution.meta.complete);
    assert!(resolution.meta.selection_complete);
}

fn button_query() -> LocatorQuery {
    LocatorQuery {
        identity: IdentityPredicate {
            role: Some("button".into()),
            ..Default::default()
        },
        ..Default::default()
    }
}
