use agent_desktop_core::refs::ref_identity::identity_match;
use agent_desktop_core::{IdentityMatch, LiveElement, LocatorField};

use super::live_judge::retain_menu_object;
use super::live_project::live_element;
use crate::tree::AtspiElement;
use crate::tree::element::ancestry;
use crate::tree::menu::menu_context::MenuContext;
use crate::tree::observe::node_evidence::{NodeEvidence, evidence_for};
use crate::tree::placement::Placement;
use crate::tree::properties::absence::Liveness;
use crate::tree::test_support::helpers::read_of;
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;

fn menu_element(path: &str) -> AtspiElement {
    let mut element = AtspiElement::new(":1.1", path, 40);
    element.set_ancestry(ancestry::of_root(&AtspiElement::new(":1.1", "/menu", 40)));
    element.set_menu_owner(&AtspiElement::new(":1.1", "/window", 40));
    element
}

fn window_element() -> AtspiElement {
    let mut element = AtspiElement::new(":1.1", "/menu/open", 40);
    element.set_ancestry(ancestry::of_root(&AtspiElement::new(
        ":1.1",
        "/menu/open",
        40,
    )));
    element
}

fn live_of(element: &AtspiElement) -> LiveElement {
    let read = read_of(PUSH_BUTTON, "Open", &["click"]);
    let node = NodeEvidence {
        evidence: evidence_for(&read, element, ""),
        read,
        liveness: Liveness::Alive,
    };
    live_element(&node.read, &node.evidence, &Placement::default(), true).expect("live menu item")
}

fn menu_ref(context: &MenuContext) -> agent_desktop_core::RefEntry {
    let mut entry = crate::tree::test_support::helpers::ref_entry("button");
    entry.identity.retained_object = Some(context.encode(":1.1/menu/open"));
    entry
}

fn verdict(entry: &agent_desktop_core::RefEntry, live: &LiveElement) -> IdentityMatch {
    assert_eq!(entry.identity.role, live.state.role);
    let value = live
        .state
        .value
        .clone()
        .map_or(LocatorField::Absent, LocatorField::Known);
    identity_match(
        entry,
        &live.identity.name,
        &value,
        &live.identity.description,
        &live.identity.identifiers,
    )
}

fn read_in(element: &AtspiElement, context: Option<MenuContext>) -> LiveElement {
    retain_menu_object(live_of(element), element, context)
}

#[test]
fn menu_live_identity_uses_the_fresh_context_and_actual_live_object_path() {
    let captured = MenuContext::test("/menu", 42);
    let live = read_in(&menu_element("/menu/open"), Some(captured.clone()));
    let token = live
        .identity
        .identifiers
        .retained_object()
        .expect("a menu item reports the popup it was read in");
    let (context, object) = MenuContext::decode(token).expect("a popup context token");
    assert!(
        captured.matches(&context),
        "the context read now, not the stored one"
    );
    assert_eq!(object, ":1.1/menu/open");
    assert_eq!(token, captured.encode(":1.1/menu/open"));
    assert_eq!(
        verdict(&menu_ref(&captured), &live),
        IdentityMatch::NoMatch,
        "a popup context and an object path are a place, never the element's identity"
    );
}

#[test]
fn a_changed_incomplete_or_unavailable_menu_context_changes_the_transport_token_only() {
    let captured = MenuContext::test("/menu", 42);
    let captured_token = captured.encode(":1.1/menu/open");
    let unchanged = read_in(&menu_element("/menu/open"), Some(captured.clone()));
    assert_eq!(
        unchanged.identity.identifiers.retained_object(),
        Some(captured_token.as_str())
    );
    assert_eq!(
        verdict(&menu_ref(&captured), &unchanged),
        IdentityMatch::NoMatch,
        "the predicate never separated the popups, so only the token can"
    );
    for current in [
        Some(MenuContext::test("/replacement", 42)),
        Some(MenuContext::test_incomplete("/menu", 42)),
        None,
    ] {
        let live = read_in(&menu_element("/menu/open"), current);
        assert_ne!(
            live.identity.identifiers.retained_object(),
            Some(captured_token.as_str()),
            "the popup context read now is the transport evidence"
        );
        assert_eq!(verdict(&menu_ref(&captured), &live), IdentityMatch::NoMatch);
    }
}

#[test]
fn a_changed_live_object_path_changes_the_transport_token_under_the_same_context() {
    let captured = MenuContext::test("/menu", 42);
    let captured_token = captured.encode(":1.1/menu/open");
    let unchanged = read_in(&menu_element("/menu/open"), Some(captured.clone()));
    assert_eq!(
        unchanged.identity.identifiers.retained_object(),
        Some(captured_token.as_str())
    );
    let moved = read_in(&menu_element("/menu/replacement"), Some(captured.clone()));
    assert_ne!(
        moved.identity.identifiers.retained_object(),
        Some(captured_token.as_str()),
        "the object path read now is the transport evidence"
    );
    assert_eq!(
        verdict(&menu_ref(&captured), &moved),
        IdentityMatch::NoMatch
    );
}

#[test]
fn only_a_menu_target_asks_for_the_popup_context_and_an_ordinary_window_keeps_raw_identity() {
    assert!(menu_element("/menu/open").is_menu_target());
    let window = window_element();
    assert!(!window.is_menu_target());
    assert_eq!(
        live_of(&window).identity.identifiers.retained_object(),
        None
    );
}
