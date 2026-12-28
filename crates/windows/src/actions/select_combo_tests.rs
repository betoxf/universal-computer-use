use super::{MAX_COMBO_CLIMB, climb_to_owner, combo_has_strings, index_or_fall_through};
use agent_desktop_core::{AdapterError, ErrorCode};

#[test]
fn only_an_owner_drawn_combo_without_the_has_strings_style_lacks_item_names() {
    assert!(combo_has_strings(0x0003));
    assert!(combo_has_strings(0x0200 | 0x0003));
    assert!(combo_has_strings(0x0010 | 0x0200 | 0x0003));
    assert!(!combo_has_strings(0x0010 | 0x0003));
    assert!(!combo_has_strings(0x0020 | 0x0003));
}

#[test]
fn a_name_the_search_misses_falls_through_while_other_failures_stay_failures() {
    assert_eq!(index_or_fall_through(Ok(3)).unwrap(), Some(3));
    let missing = AdapterError::new(ErrorCode::ElementNotFound, "no item");
    assert_eq!(index_or_fall_through(Err(missing)).unwrap(), None);
    let ambiguous = AdapterError::ambiguous_target("two items");
    assert_eq!(
        index_or_fall_through(Err(ambiguous)).unwrap_err().code,
        ErrorCode::AmbiguousTarget
    );
    let hung = AdapterError::new(ErrorCode::AppUnresponsive, "hung");
    assert_eq!(
        index_or_fall_through(Err(hung)).unwrap_err().code,
        ErrorCode::AppUnresponsive
    );
}

fn parent_in(chain: &'static [(&'static str, bool)]) -> impl Fn(&usize) -> Option<usize> {
    move |index| (*index < chain.len()).then_some(*index + 1)
}

#[test]
fn a_list_item_reaches_the_combo_two_levels_up_through_its_list() {
    let chain: &'static [(&str, bool)] = &[("list", false), ("combo", true), ("dialog", false)];
    let owner = climb_to_owner(
        0,
        parent_in(chain),
        |node| chain[*node - 1].1,
        MAX_COMBO_CLIMB,
    );
    assert_eq!(owner, Some(2));
}

#[test]
fn a_combo_beyond_the_climb_limit_or_above_the_root_is_not_an_owner() {
    let far: &'static [(&str, bool)] = &[("a", false), ("b", false), ("c", false), ("combo", true)];
    assert_eq!(
        climb_to_owner(0, parent_in(far), |n| far[*n - 1].1, MAX_COMBO_CLIMB),
        None
    );
    assert_eq!(
        climb_to_owner(0, |_: &usize| None, |_| true, MAX_COMBO_CLIMB),
        None
    );
}
