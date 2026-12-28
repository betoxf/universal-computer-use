use std::time::Duration;

use super::*;

fn spent() -> Deadline {
    let deadline = Deadline::after(1).expect("deadline");
    std::thread::sleep(Duration::from_millis(5));
    deadline
}

#[test]
fn a_walk_the_deadline_cut_short_is_the_timeout_not_an_unknown_modal_state() {
    let error = cut_short(spent());
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.details.expect("details")["kind"], "deadline");
}

#[test]
fn a_walk_cut_short_with_budget_left_could_not_establish_the_modal_state() {
    let error = cut_short(Deadline::after(60_000).expect("deadline"));
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.details.expect("details")["cause"],
        "modal_state_unknown"
    );
}

#[test]
fn an_unanswered_read_is_the_timeout_only_once_the_deadline_has_passed() {
    let unanswered = || AdapterError::timeout("window did not answer");
    assert_eq!(unreadable(unanswered(), spent()).code, ErrorCode::Timeout);
    let live = unreadable(unanswered(), Deadline::after(60_000).expect("deadline"));
    assert_eq!(live.code, ErrorCode::ActionFailed);
    assert_eq!(
        live.details.expect("details")["cause"],
        "modal_state_unknown"
    );
}

mod modal_membership {
    use super::super::blocker;
    use crate::tree::test_support::helpers::{read_of, words};
    use crate::tree::vocabulary::role_numbers::{FRAME, MENU_ITEM, PANEL};
    use crate::tree::vocabulary::states::{MODAL, SHOWING};
    use crate::tree::{AtspiElement, Field, ObservedRead, WalkedNode};

    type Node = WalkedNode<ObservedRead>;

    fn node(role: u32, path: &str, bits: &[u32], children: Vec<Node>) -> Node {
        let mut read = read_of(role, "", &[]);
        read.node.element = AtspiElement::new(":1.2", path, 7);
        read.node.traits.states = Field::Present(words(bits));
        WalkedNode {
            payload: read,
            children,
            truncated: false,
            child_count: None,
            source_index: 0,
            in_web_document: false,
        }
    }

    fn element(path: &str) -> AtspiElement {
        AtspiElement::new(":1.2", path, 7)
    }

    fn tree_with_popover() -> Node {
        let item = node(MENU_ITEM, "/popover/item", &[SHOWING], Vec::new());
        let popover = node(PANEL, "/popover", &[SHOWING, MODAL], vec![item]);
        let outside = node(PANEL, "/body", &[SHOWING], Vec::new());
        node(FRAME, "/win", &[SHOWING], vec![popover, outside])
    }

    #[test]
    fn a_showing_modal_does_not_block_the_item_it_contains_though_its_owner_is_outside() {
        let tree = tree_with_popover();
        let item = element("/popover/item");
        let owner = element("/win");
        let found = blocker(&tree, &[&item, &owner]).expect("readable");
        assert_eq!(found, None);
    }

    #[test]
    fn a_showing_modal_still_blocks_a_target_outside_it() {
        let tree = tree_with_popover();
        let body = element("/body");
        let found = blocker(&tree, &[&body]).expect("readable");
        assert_eq!(found, Some(element("/popover")));
    }
}
