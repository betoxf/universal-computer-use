use agent_desktop_core::LiveElement;

use super::{closed_qt_item, entry_showing, mark_reachable, reachable_while_closed};
use crate::tree::element::ancestry;
use crate::tree::live_read::live_project::live_element;
use crate::tree::observe::node_evidence::evidence_for;
use crate::tree::placement::Placement;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::test_support::helpers::{read_of, words};
use crate::tree::vocabulary::role_numbers::{MENU_BAR, MENU_ITEM, POPUP_MENU};
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};
use crate::tree::{AtspiElement, Field, ObservedRead};

fn closed_item() -> AtspiElement {
    let mut bar = AtspiElement::new(":1.1", "/bar", 1);
    bar.set_ancestry(ancestry::of_root(&AtspiElement::new(":1.1", "/frame", 1)));
    let mut entry = AtspiElement::new(":1.1", "/entry", 1);
    entry.set_ancestry(ancestry::child(&bar, Some(MENU_BAR)));
    let mut menu = AtspiElement::new(":1.1", "/menu", 1);
    menu.set_ancestry(ancestry::child(&entry, Some(MENU_ITEM)));
    let mut item = AtspiElement::new(":1.1", "/item", 1);
    item.set_ancestry(ancestry::child(&menu, Some(POPUP_MENU)));
    item
}

fn item_read(bits: &[u32]) -> ObservedRead {
    let mut read = read_of(MENU_ITEM, "Show Path in Titlebar", &["Press"]);
    read.node.traits.states = Field::Present(words(bits));
    read
}

fn entry_read(showing: bool) -> ObservedRead {
    let bits: &[u32] = if showing { &[SHOWING, VISIBLE] } else { &[] };
    let mut read = read_of(MENU_ITEM, "Settings", &["ShowMenu"]);
    read.node.traits.states = Field::Present(words(bits));
    read
}

fn toolkit(name: &str) -> ToolkitId {
    ToolkitId {
        name: Some(name.to_owned()),
        version: Some("5.15.13".to_owned()),
        ..Default::default()
    }
}

fn project(entry_showing: bool, item_bits: &[u32], toolkit_name: &str) -> LiveElement {
    let element = closed_item();
    let read = item_read(item_bits);
    let evidence = evidence_for(&read, &element, "");
    let mut live = live_element(&read, &evidence, &Placement::default(), true).unwrap();
    let entry = entry_read(entry_showing);
    if reachable_while_closed(&read, &toolkit(toolkit_name), Some(&entry)) {
        mark_reachable(&mut live);
    }
    live
}

#[test]
fn only_a_closed_qt_item_under_a_showing_menu_bar_entry_reads_reachable() {
    let rows: [(bool, &[u32], &str, Option<bool>); 4] = [
        (true, &[], "Qt", Some(false)),
        (false, &[], "Qt", None),
        (true, &[], "GTK", None),
        (true, &[SHOWING, VISIBLE], "Qt", None),
    ];
    for (entry_showing, item_bits, toolkit, hidden) in rows {
        let live = project(entry_showing, item_bits, toolkit);
        assert_eq!(
            live.state.hidden, hidden,
            "{entry_showing} {item_bits:?} {toolkit}"
        );
        assert_eq!(live.state.offscreen, None);
    }
    let closed = project(true, &[], "Qt");
    assert!(closed.state.states.iter().any(|token| token == "hidden"));
}

#[test]
fn an_entry_that_was_not_read_proves_nothing_and_the_two_halves_are_each_needed() {
    let read = item_read(&[]);
    assert!(closed_qt_item(&read, &toolkit("Qt")));
    assert!(!closed_qt_item(&read, &toolkit("GTK")));
    assert!(!reachable_while_closed(&read, &toolkit("Qt"), None));
    assert!(entry_showing(&entry_read(true)));
    assert!(!entry_showing(&entry_read(false)));
}
