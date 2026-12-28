use super::{MAX_SCAN_NODES, StatusItemProbe, incomplete, scan};
use crate::tree::shell_surface::{MAX_GROUP_DEPTH, StatusItemPlacement};
use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use std::cell::Cell;

const BAR: usize = 0;

#[derive(Default)]
struct Reads {
    calls: Cell<usize>,
    widest: Cell<usize>,
}

fn scan_with(
    nodes: &[Vec<usize>],
    wrappers: &[usize],
    element: usize,
) -> (Result<StatusItemProbe, AdapterError>, Reads) {
    let reads = Reads::default();
    let probe = scan(
        &BAR,
        &element,
        &mut |node: &usize, limit: usize| {
            reads.calls.set(reads.calls.get() + 1);
            reads.widest.set(reads.widest.get().max(limit));
            Ok(nodes[*node].iter().copied().take(limit).collect())
        },
        &mut |node| Ok(wrappers.contains(node)),
        |left, right| left == right,
    );
    (probe, reads)
}

fn wrappers(groups: usize) -> Vec<Vec<usize>> {
    let mut nodes = vec![vec![1]];
    for level in 0..groups {
        nodes.push(vec![level + 2]);
    }
    nodes.push(Vec::new());
    nodes
}

#[test]
fn a_direct_child_of_the_bar_is_its_own_placement() {
    let nodes = vec![vec![1], Vec::new()];
    match scan_with(&nodes, &[], 1).0.unwrap() {
        StatusItemProbe::Found(placement) => {
            assert_eq!(placement, StatusItemPlacement::Direct);
        }
        _ => panic!("a child of the bar is direct"),
    }
}

#[test]
fn an_item_under_grouping_wrappers_is_grouped() {
    let nodes = wrappers(3);
    match scan_with(&nodes, &[1, 2, 3], 4).0.unwrap() {
        StatusItemProbe::Found(placement) => {
            assert_eq!(placement, StatusItemPlacement::Grouped);
        }
        _ => panic!("an item under wrappers is grouped"),
    }
}

#[test]
fn a_branch_that_is_not_a_wrapper_is_never_opened() {
    let nodes = vec![vec![1], vec![2], Vec::new()];
    assert!(matches!(
        scan_with(&nodes, &[], 2).0.unwrap(),
        StatusItemProbe::NotFound
    ));
}

#[test]
fn an_empty_bar_is_a_proven_absence() {
    let nodes = vec![Vec::new()];
    assert!(matches!(
        scan_with(&nodes, &[], 1).0.unwrap(),
        StatusItemProbe::NotFound
    ));
}

#[test]
fn a_wrapper_at_the_depth_cap_leaves_the_question_open() {
    let deep = wrappers(MAX_GROUP_DEPTH + 1);
    let deep_set = (1..=MAX_GROUP_DEPTH + 1).collect::<Vec<_>>();
    assert!(matches!(
        scan_with(&deep, &deep_set, 99).0.unwrap(),
        StatusItemProbe::Incomplete("depth")
    ));
    let within = wrappers(MAX_GROUP_DEPTH);
    let within_set = (1..=MAX_GROUP_DEPTH).collect::<Vec<_>>();
    assert!(matches!(
        scan_with(&within, &within_set, 99).0.unwrap(),
        StatusItemProbe::NotFound
    ));
}

#[test]
fn a_node_that_reappears_under_itself_is_a_cycle_and_not_an_answer() {
    let nodes = vec![vec![1], vec![1]];
    assert!(matches!(
        scan_with(&nodes, &[1], 9).0.unwrap(),
        StatusItemProbe::Incomplete("cycle")
    ));
}

#[test]
fn a_bar_that_does_not_fit_the_node_budget_is_never_read_whole() {
    let mut nodes = vec![(1..=4096).collect::<Vec<_>>()];
    nodes.extend(vec![Vec::new(); 4096]);
    let (probe, reads) = scan_with(&nodes, &[], 5000);
    assert!(matches!(
        probe.unwrap(),
        StatusItemProbe::Incomplete("node_budget")
    ));
    assert_eq!(
        reads.calls.get(),
        1,
        "one bounded fetch, never the whole bar"
    );
    assert_eq!(
        reads.widest.get(),
        MAX_SCAN_NODES + 1,
        "the fetch asks for one more than the budget can hold"
    );
}

#[test]
fn a_wrapper_that_does_not_fit_the_rest_of_the_budget_is_never_queued() {
    let mut nodes = vec![vec![1, 2], vec![], (2..=4096).collect::<Vec<_>>()];
    nodes.extend(vec![Vec::new(); 4096]);
    let (probe, reads) = scan_with(&nodes, &[2], 5000);
    assert!(matches!(
        probe.unwrap(),
        StatusItemProbe::Incomplete("node_budget")
    ));
    assert!(
        reads.calls.get() <= 3,
        "no branch is walked past the budget"
    );
    assert!(reads.widest.get() <= MAX_SCAN_NODES + 1);
}

#[test]
fn a_read_that_fails_is_never_an_absence() {
    let broken = scan(
        &BAR,
        &1,
        &mut |_, _| Err(incomplete("cannot_complete")),
        &mut |_| Ok(false),
        |left, right| left == right,
    )
    .unwrap_err();
    assert_eq!(broken.code, ErrorCode::AppUnresponsive);
    let unreadable_wrapper = scan(
        &BAR,
        &9,
        &mut |_, _| Ok(vec![1]),
        &mut |_| Err(incomplete("role_unknown")),
        |left, right| left == right,
    );
    assert!(unreadable_wrapper.is_err());
}

#[test]
fn only_a_proven_absence_reads_as_no_placement() {
    assert_eq!(
        StatusItemProbe::Found(StatusItemPlacement::Direct)
            .placement()
            .unwrap(),
        Some(StatusItemPlacement::Direct)
    );
    assert_eq!(StatusItemProbe::NotFound.placement().unwrap(), None);
    let refusal = StatusItemProbe::Incomplete("cycle")
        .placement()
        .unwrap_err();
    assert_eq!(refusal.code, ErrorCode::AppUnresponsive);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    let details = refusal.details.expect("details");
    assert_eq!(details["kind"], "status_item_scan");
    assert_eq!(details["scan"], "cycle");
    assert_eq!(details["complete"], false);
}
