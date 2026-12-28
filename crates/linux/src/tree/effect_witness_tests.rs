use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use zbus::zvariant::OwnedObjectPath;

use super::{frame_listed, may_own_popup, surfaces_of, target_witness};
use crate::system::bus::tests::connected;
use crate::tree::AtspiElement;
use crate::tree::test_support::helpers::{deadline, p2p_pair, read_of, words};
use crate::tree::vocabulary::role_numbers::{
    COMBO_BOX, LIST, MENU, MENU_ITEM, PUSH_BUTTON, TOGGLE_BUTTON,
};
use crate::tree::vocabulary::states::{
    ENABLED, EXPANDED, HAS_POPUP, SENSITIVE, SHOWING, StateBits, VISIBLE,
};
use crate::tree::{Field, ObservedRead, WalkedNode};

fn node(
    role: u32,
    states: &[u32],
    children: Vec<WalkedNode<ObservedRead>>,
) -> WalkedNode<ObservedRead> {
    let mut read = read_of(role, "n", &[]);
    read.node.traits.states = Field::Present(words(states));
    WalkedNode {
        payload: read,
        children,
        truncated: false,
        child_count: None,
        source_index: 0,
        in_web_document: false,
    }
}

#[test]
fn the_surfaces_of_a_target_are_the_popups_that_show_below_it() {
    let shown = || node(MENU, &[SHOWING], Vec::new());
    let hidden = || node(MENU, &[], Vec::new());
    assert_eq!(
        surfaces_of(&node(COMBO_BOX, &[], vec![shown(), shown()])),
        Some(2)
    );
    assert_eq!(surfaces_of(&node(COMBO_BOX, &[], vec![hidden()])), Some(0));
    assert_eq!(
        surfaces_of(&node(COMBO_BOX, &[EXPANDED], vec![hidden()])),
        Some(1)
    );
    let mut unread = node(COMBO_BOX, &[], Vec::new());
    unread.payload.node.traits.states = Field::Failed("gone".to_owned());
    assert_eq!(surfaces_of(&unread), None);
}

#[test]
fn a_popup_count_that_missed_a_menu_is_unknown() {
    let mut menu_unread = node(MENU, &[], Vec::new());
    menu_unread.payload.node.traits.states = Field::Failed("gone".to_owned());
    assert_eq!(surfaces_of(&node(COMBO_BOX, &[], vec![menu_unread])), None);

    let mut cut = node(COMBO_BOX, &[], vec![node(MENU, &[], Vec::new())]);
    cut.children[0].truncated = true;
    assert_eq!(surfaces_of(&cut), None);

    let mut rows_cut = node(COMBO_BOX, &[], vec![node(LIST, &[], Vec::new())]);
    rows_cut.children[0].truncated = true;
    assert_eq!(surfaces_of(&rows_cut), Some(0));
}

#[test]
fn a_frame_is_present_while_the_application_still_lists_it() {
    let frame = AtspiElement::new(":1.2", "/frame", 7);
    let listed = vec![
        (":1.2".to_owned(), "/other".to_owned()),
        (":1.2".to_owned(), "/frame".to_owned()),
    ];
    assert!(frame_listed(&listed, &frame));
    assert!(!frame_listed(&listed[..1], &frame));
    assert!(!frame_listed(
        &[(":1.3".to_owned(), "/frame".to_owned())],
        &frame
    ));
}

#[test]
fn a_combo_a_popup_or_expanded_element_or_a_button_with_children_is_searched_for_popups() {
    let none = words(&[]);
    let popup = words(&[HAS_POPUP]);
    let expanded = words(&[EXPANDED]);
    let never = || -> Option<bool> { panic!("only a button is asked for its children") };
    assert!(may_own_popup(
        Some(COMBO_BOX),
        &StateBits::new(&none),
        never
    ));
    assert!(may_own_popup(Some(LIST), &StateBits::new(&popup), never));
    assert!(may_own_popup(Some(LIST), &StateBits::new(&expanded), never));
    assert!(!may_own_popup(Some(LIST), &StateBits::new(&none), never));
    assert!(!may_own_popup(None, &StateBits::new(&none), never));
    assert!(may_own_popup(
        Some(PUSH_BUTTON),
        &StateBits::new(&none),
        || Some(true)
    ));
    assert!(may_own_popup(
        Some(TOGGLE_BUTTON),
        &StateBits::new(&none),
        || None
    ));
    assert!(!may_own_popup(
        Some(PUSH_BUTTON),
        &StateBits::new(&none),
        || Some(false)
    ));
}

#[test]
fn menu_items_that_show_straight_below_the_opener_are_one_popup() {
    let item = |states: &[u32]| node(MENU_ITEM, states, Vec::new());
    let opener = |states: &[u32]| {
        node(
            TOGGLE_BUTTON,
            &[],
            vec![item(states), item(states), item(states)],
        )
    };
    assert_eq!(surfaces_of(&opener(&[])), Some(0));
    assert_eq!(surfaces_of(&opener(&[SHOWING])), Some(1));
    let wrapped = node(
        TOGGLE_BUTTON,
        &[],
        vec![node(MENU, &[SHOWING], vec![item(&[SHOWING])])],
    );
    assert_eq!(surfaces_of(&wrapped), Some(1));
}

const OWNER: &str = "org.agentdesktop.PopupFixture";

struct Widget {
    role: u32,
    children: Vec<&'static str>,
    listings: Arc<AtomicUsize>,
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Widget {
    fn get_role(&self) -> u32 {
        self.role
    }

    fn get_state(&self) -> Vec<u32> {
        words(&[ENABLED, SENSITIVE, SHOWING, VISIBLE])
    }

    fn get_interfaces(&self) -> Vec<&str> {
        vec!["org.a11y.atspi.Accessible"]
    }

    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        self.listings.fetch_add(1, Ordering::SeqCst);
        self.children
            .iter()
            .map(|path| (OWNER.to_owned(), (*path).try_into().expect("a path")))
            .collect()
    }

    #[zbus(property)]
    fn child_count(&self) -> i32 {
        i32::try_from(self.children.len()).unwrap_or(i32::MAX)
    }
}

fn button_witness(children: &[&'static str]) -> (Option<u32>, usize) {
    let listings = Arc::new(AtomicUsize::new(0));
    let widget = |role, children: &[&'static str]| Widget {
        role,
        children: children.to_vec(),
        listings: listings.clone(),
    };
    let (button, item) = (widget(PUSH_BUTTON, children), widget(MENU_ITEM, &[]));
    let (client, _server) = p2p_pair(|builder| {
        builder
            .serve_at("/button", button)
            .expect("the button serves")
            .serve_at("/item", item)
            .expect("the item serves")
    });
    let bus = connected(client);
    let element = AtspiElement::new(OWNER, "/button", std::process::id());
    let witness = target_witness(&bus, &element, deadline(5_000)).expect("the witness reads");
    (witness.surfaces, listings.load(Ordering::SeqCst))
}

#[test]
fn a_childless_button_is_not_walked_and_items_below_a_button_are_its_popup() {
    assert_eq!(button_witness(&[]), (Some(0), 0));
    let (surfaces, listings) = button_witness(&["/item"]);
    assert_eq!(surfaces, Some(1));
    assert!(listings > 0, "the button with items below it was walked");
}
