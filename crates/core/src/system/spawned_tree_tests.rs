use super::*;

const TREE: [(u32, u32); 6] = [(10, 1), (11, 10), (12, 11), (13, 10), (20, 1), (21, 20)];

fn starts(pid: u32) -> Option<u64> {
    Some(match pid {
        10 => 1_000,
        11 => 9_000,
        12 => 9_500,
        13 => 2_000,
        _ => 9_900,
    })
}

#[test]
fn the_children_and_grandchildren_started_after_the_capture_are_listed() {
    assert_eq!(spawned_descendants_of(10, 8_500, &TREE, starts), [11, 12]);
}

#[test]
fn an_older_child_is_walked_through_but_not_listed() {
    let tree = [(13, 10), (14, 13)];
    let started = |pid| Some(if pid == 14 { 9_000 } else { 100 });
    assert_eq!(spawned_descendants_of(10, 8_500, &tree, started), [14]);
}

#[test]
fn another_tree_and_a_root_with_no_children_list_nothing() {
    assert!(spawned_descendants_of(20, 99_999, &TREE, starts).is_empty());
    assert!(spawned_descendants_of(99, 0, &TREE, starts).is_empty());
}

#[test]
fn a_parent_cycle_ends() {
    let tree = [(11, 10), (10, 11)];
    assert_eq!(spawned_descendants_of(10, 0, &tree, |_| Some(5_000)), [11]);
}

#[test]
fn a_descendant_whose_start_cannot_be_read_is_not_listed() {
    assert!(spawned_descendants_of(10, 0, &TREE, |_| None).is_empty());
}

const ROOT: u32 = 100;
const UNRELATED: [(u32, u32); 2] = [(900, 1), (901, 900)];

#[derive(Clone)]
enum Shape {
    Leaf,
    One(Box<Shape>),
    Two(Box<Shape>, Box<Shape>),
}

fn trees(depth: u32) -> Vec<Shape> {
    if depth == 0 {
        return vec![Shape::Leaf];
    }
    let below = trees(depth - 1);
    let mut all = vec![Shape::Leaf];
    for one in &below {
        all.push(Shape::One(Box::new(one.clone())));
        for two in &below {
            all.push(Shape::Two(Box::new(one.clone()), Box::new(two.clone())));
        }
    }
    all
}

fn grow(shape: &Shape, parent: u32, next: &mut u32, edges: &mut Vec<(u32, u32)>) {
    let children: Vec<&Shape> = match shape {
        Shape::Leaf => Vec::new(),
        Shape::One(only) => vec![only],
        Shape::Two(left, right) => vec![left, right],
    };
    for child in children {
        let pid = *next;
        *next += 1;
        edges.push((pid, parent));
        grow(child, pid, next, edges);
    }
}

#[test]
fn every_tree_of_depth_three_and_fan_out_two_lists_exactly_its_descendants() {
    let all = trees(3);
    assert_eq!(all.len(), 183);
    for shape in &all {
        let mut edges = Vec::from(UNRELATED);
        let mut next = ROOT + 1;
        grow(shape, ROOT, &mut next, &mut edges);
        let mut listed = spawned_descendants_of(ROOT, 0, &edges, |_| Some(5_000));
        listed.sort_unstable();
        let expected: Vec<u32> = (ROOT + 1..next).collect();
        assert_eq!(listed, expected);
    }
}
