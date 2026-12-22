use crate::tree::AtspiElement;
use crate::tree::element::ancestry::{child, of_root};
use crate::tree::test_support::helpers::read_of;
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::{ObservedRead, WalkLimits};

use super::project_node;

fn under_frame(name: &str) -> ObservedRead {
    let mut frame = AtspiElement::new(":1.1", "/frame", 7);
    frame.set_ancestry(of_root(&frame));
    let mut read = read_of(PUSH_BUTTON, name, &[]);
    read.node.element = AtspiElement::new(":1.1", "/frame/button", 7);
    read.node.element.set_ancestry(child(&frame, None));
    read
}

#[test]
fn every_node_walked_from_its_frame_carries_its_element_token_named_or_not() {
    for name in ["Save", ""] {
        let evidence = project_node(&under_frame(name), false, &WalkLimits::default(), "g");
        let token = evidence.identifiers.retained_object().expect("a token");
        assert!(token.starts_with("token:atspi1:g|7|:1.1|"));
        assert!(token.ends_with("|/|frame,frame/button"));
    }
}

fn popup_walk() -> crate::tree::Walk<ObservedRead> {
    let node = |path: &str, children| crate::tree::WalkedNode {
        payload: {
            let mut read = read_of(PUSH_BUTTON, "Open", &[]);
            read.node.element = AtspiElement::new(":1.1", path, 1);
            read
        },
        children,
        truncated: false,
        child_count: None,
        source_index: 0,
        in_web_document: false,
    };
    crate::tree::Walk {
        root: node("/popup", vec![node("/popup/item", Vec::new())]),
        complete: true,
        node_count: 2,
        max_depth: 1,
        counts: crate::tree::WalkCounts::default(),
    }
}

#[test]
fn every_node_of_an_open_menu_carries_the_stamp_of_that_menu_and_no_other() {
    use crate::tree::menu::menu_context::MenuContext;
    use crate::tree::test_support::helpers::ref_entry;

    let menu = MenuContext::test("/popup", 10);
    let other = MenuContext::test("/popup", 11);
    let limits = WalkLimits::default();
    let (subtree, stats) = super::super::project_with(popup_walk(), &limits, Some(&menu), None, "");
    let window = super::window();
    let root = agent_desktop_core::ObservationRoot::Window(&window);
    let tree = agent_desktop_core::ObservedTree::from_roots(
        vec![subtree],
        agent_desktop_core::ObservationSource::from_root(
            &root,
            agent_desktop_core::SnapshotSurface::Window,
        ),
        stats,
        true,
    )
    .expect("a projected walk builds a tree")
    .into_accessibility_tree()
    .expect("one root projects");
    for (node, path) in [(&tree, "/popup"), (&tree.children[0], "/popup/item")] {
        let token = node.identity.retained_object.as_deref().expect("a stamp");
        assert_eq!(
            token,
            menu.encode(&AtspiElement::new(":1.1", path, 1).object_identity())
        );
        let mut entry = ref_entry("menuitem");
        entry.identity.retained_object = Some(token.to_owned());
        assert!(
            menu.entry_for(&entry).is_some(),
            "{path} answers to its own menu"
        );
        assert!(
            other.entry_for(&entry).is_none(),
            "{path} must not answer to another menu"
        );
    }
}
