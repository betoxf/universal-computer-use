use super::*;

fn chain(element: u32, container: Option<u32>, open: &[u32]) -> bool {
    reaches_open_window(
        &element,
        container,
        |node| open.contains(node),
        |node| Ok((*node > 1).then(|| node - 1)),
    )
    .unwrap()
}

#[test]
fn an_open_window_element_that_reports_no_window_container_is_live() {
    assert!(chain(5, None, &[5]));
}

#[test]
fn a_closed_window_element_that_reports_no_window_container_is_not_live() {
    assert!(!chain(5, None, &[9]));
}

#[test]
fn a_child_is_live_when_its_container_or_an_ancestor_is_open() {
    assert!(chain(7, Some(5), &[5]));
    assert!(chain(7, Some(5), &[3]));
    assert!(!chain(7, Some(5), &[6]));
}

fn stages_open(listed: Vec<u32>, current: Vec<u32>, off_space: Vec<u32>, open: u32) -> bool {
    open_after_stages(
        listed,
        |windows| Ok(windows.contains(&open)),
        [&mut |_: &[u32]| Ok(current.clone()), &mut |_: &[u32]| {
            Ok(off_space.clone())
        }],
    )
    .unwrap()
}

#[test]
fn a_window_found_only_off_space_is_open_even_when_nothing_else_is_current() {
    assert!(stages_open(vec![1], vec![], vec![9], 9));
    assert!(stages_open(vec![], vec![], vec![9], 9));
    assert!(stages_open(vec![1], vec![9], vec![], 9));
    assert!(stages_open(vec![9], vec![], vec![], 9));
    assert!(!stages_open(vec![1], vec![2], vec![3], 9));
}
