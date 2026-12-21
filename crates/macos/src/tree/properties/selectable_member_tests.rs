use super::{Advertised, is_selectable_member};

struct Node {
    own_selected: Advertised,
    collection: Advertised,
}

fn chain(nodes: &[(Advertised, Advertised)]) -> Vec<Node> {
    nodes
        .iter()
        .map(|(own_selected, collection)| Node {
            own_selected: *own_selected,
            collection: *collection,
        })
        .collect()
}

fn verdict(nodes: &[Node]) -> bool {
    is_selectable_member(
        &0usize,
        |i| nodes[*i].own_selected,
        |i| nodes[*i].collection,
        |i| Ok((*i + 1 < nodes.len()).then_some(*i + 1)),
    )
}

use Advertised::{No, Unknown, Yes};

#[test]
fn an_icon_whose_collection_selects_three_levels_up_is_a_member() {
    let finder_icon_view = chain(&[(No, No), (No, No), (No, No), (No, Yes), (No, No)]);
    assert!(verdict(&finder_icon_view));
}

#[test]
fn an_element_advertising_selected_is_a_member_without_any_collection() {
    assert!(verdict(&chain(&[(Yes, No), (No, No)])));
}

#[test]
fn an_element_with_no_selection_anywhere_above_is_not_a_member() {
    assert!(!verdict(&chain(&[(No, No), (No, No), (No, No)])));
}

#[test]
fn a_collection_farther_than_the_ancestor_bound_is_not_reached() {
    let mut nodes = vec![(No, No); super::MAX_COLLECTION_ANCESTOR_DEPTH + 1];
    nodes.push((No, Yes));
    assert!(!verdict(&chain(&nodes)));
}

#[test]
fn an_unknown_read_counts_as_a_member() {
    assert!(verdict(&chain(&[(Unknown, No)])));
    assert!(verdict(&chain(&[(No, No), (No, Unknown)])));
    assert!(is_selectable_member(&0usize, |_| No, |_| No, |_| Err(())));
}
