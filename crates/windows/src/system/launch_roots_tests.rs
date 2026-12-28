use super::*;
use agent_desktop_core::ProcessId;
use std::collections::HashMap;

fn row(pid: u32, parent: u32) -> ProcessRow {
    ProcessRow {
        pid: ProcessId::new(pid),
        parent: ProcessId::new(parent),
        name: "app.exe".to_string(),
    }
}

fn clock(starts: &[(u32, u64)]) -> impl Fn(u32) -> Option<u64> {
    let map: HashMap<u32, u64> = starts.iter().copied().collect();
    move |pid| map.get(&pid).copied()
}

fn pids(rows: &[ProcessRow]) -> Vec<u32> {
    let mut pids: Vec<u32> = rows.iter().map(|row| row.pid.get()).collect();
    pids.sort_unstable();
    pids
}

#[test]
fn helpers_collapse_to_their_root_through_any_depth() {
    let rows = vec![row(10, 1), row(11, 10), row(12, 11)];
    let roots = same_image_roots(rows, clock(&[(10, 1), (11, 2), (12, 3)]));
    assert_eq!(pids(&roots), vec![10]);
}

#[test]
fn separate_roots_stay_separate() {
    let rows = vec![row(10, 1), row(20, 1), row(21, 20)];
    let roots = same_image_roots(rows, clock(&[(10, 1), (20, 2), (21, 3)]));
    assert_eq!(pids(&roots), vec![10, 20]);
}

#[test]
fn a_recycled_parent_pid_does_not_hide_a_root() {
    let rows = vec![row(10, 1), row(20, 10)];
    let roots = same_image_roots(rows, clock(&[(10, 50), (20, 5)]));
    assert_eq!(pids(&roots), vec![10, 20]);
}

#[test]
fn an_unreadable_start_keeps_the_row_a_root() {
    let rows = vec![row(10, 1), row(11, 10)];
    assert_eq!(
        pids(&same_image_roots(rows.clone(), clock(&[(10, 1)]))),
        vec![10, 11]
    );
    assert_eq!(
        pids(&same_image_roots(rows, clock(&[(11, 2)]))),
        vec![10, 11]
    );
}

#[test]
fn a_parent_cycle_hides_nothing() {
    let rows = vec![row(10, 11), row(11, 10)];
    let roots = same_image_roots(rows, clock(&[(10, 1), (11, 1)]));
    assert_eq!(pids(&roots), vec![10, 11]);
}

#[test]
fn every_parent_graph_of_four_processes_keeps_a_root_that_every_helper_reaches() {
    let nodes = [10u32, 11, 12, 13];
    let parent_choices = [1u32, 10, 11, 12, 13];
    let mut checked = 0usize;
    for a in parent_choices {
        for b in parent_choices {
            for c in parent_choices {
                for d in parent_choices {
                    let parents = [a, b, c, d];
                    for order in permutations() {
                        let rows: Vec<ProcessRow> = nodes
                            .iter()
                            .zip(parents)
                            .map(|(pid, parent)| row(*pid, parent))
                            .collect();
                        let starts: Vec<(u32, u64)> = nodes
                            .iter()
                            .zip(order)
                            .map(|(pid, rank)| (*pid, rank))
                            .collect();
                        let roots = same_image_roots(rows.clone(), clock(&starts));
                        assert!(!roots.is_empty());
                        assert!(roots.iter().all(|r| rows.iter().any(|x| x.pid == r.pid)));
                        let kept: HashSet<u32> = roots.iter().map(|r| r.pid.get()).collect();
                        if kept.len() < rows.len() {
                            for helper in rows.iter().filter(|r| !kept.contains(&r.pid.get())) {
                                assert!(
                                    reaches_a_root(helper, &rows, &kept),
                                    "{parents:?} {starts:?}"
                                );
                            }
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    assert_eq!(checked, 5usize.pow(4) * 24);
}

fn reaches_a_root(start: &ProcessRow, rows: &[ProcessRow], kept: &HashSet<u32>) -> bool {
    let mut current = start.clone();
    for _ in 0..rows.len() {
        if kept.contains(&current.pid.get()) {
            return true;
        }
        match rows.iter().find(|r| r.pid == current.parent) {
            Some(parent) => current = parent.clone(),
            None => return false,
        }
    }
    kept.contains(&current.pid.get())
}

fn permutations() -> Vec<[u64; 4]> {
    let mut all = Vec::new();
    for a in 1..=4u64 {
        for b in 1..=4u64 {
            for c in 1..=4u64 {
                for d in 1..=4u64 {
                    let set: HashSet<u64> = [a, b, c, d].into_iter().collect();
                    if set.len() == 4 {
                        all.push([a, b, c, d]);
                    }
                }
            }
        }
    }
    all
}
