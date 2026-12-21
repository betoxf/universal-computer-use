use super::{PopupPosition, position_of};
use crate::tree::observe::node_evidence::{NodeEvidence, evidence_for};
use crate::tree::placement::Placement;
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::test_support::helpers::{read_of, rect};
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::{AtspiElement, Extents, Field, properties::absence::Liveness};

fn node(extents: Field<Extents>) -> NodeEvidence {
    let mut read = read_of(PUSH_BUTTON, "Wrap", &["click"]);
    read.node.extents = extents;
    let element = AtspiElement::new(":1.1", "/menu/wrap", 40);
    NodeEvidence {
        evidence: evidence_for(&read, &element, ""),
        read,
        liveness: Liveness::Alive,
    }
}

fn gtk4() -> ToolkitId {
    ToolkitId {
        name: Some("GTK".to_owned()),
        version: Some("4.14.5".to_owned()),
        ..Default::default()
    }
}

fn popup_placement() -> Placement {
    Placement {
        node: Some(rect(110, 220, 30, 20)),
        frame: Some(rect(100, 200, 400, 300)),
        toolkit: gtk4(),
        ..Placement::default()
    }
}

fn gtk4_node() -> NodeEvidence {
    node(Field::Present(rect(0, 0, 30, 20)))
}

fn position(node: &NodeEvidence, global: bool, placement: &Placement) -> PopupPosition {
    position_of(node, global, placement)
}

#[test]
fn an_item_of_a_popup_with_a_viewable_window_is_placed() {
    let mut placement = popup_placement();
    placement.popup_origin = Some((400, 400));
    assert_eq!(
        position(&gtk4_node(), false, &placement),
        PopupPosition::Placed
    );
}

#[test]
fn an_item_of_a_popup_that_no_viewable_window_answers_for_is_unmapped() {
    assert_eq!(
        position(&gtk4_node(), false, &popup_placement()),
        PopupPosition::Unmapped
    );
}

#[test]
fn a_popup_whose_place_was_not_read_is_not_called_closed() {
    for placement in [
        Placement {
            frame: None,
            ..popup_placement()
        },
        Placement {
            node: None,
            ..popup_placement()
        },
    ] {
        assert_eq!(
            position(&gtk4_node(), false, &placement),
            PopupPosition::Unplaceable
        );
    }
}

#[test]
fn a_session_that_cannot_place_popups_does_not_call_an_open_one_closed() {
    let placement = Placement {
        wayland_unplaced: true,
        ..popup_placement()
    };
    assert_eq!(
        position(&gtk4_node(), false, &placement),
        PopupPosition::Unplaceable
    );
}

#[test]
fn a_toolkit_with_global_positions_is_placed_by_its_own_extents() {
    let placed = node(Field::Present(rect(641, 401, 30, 20)));
    assert_eq!(
        position(&placed, true, &Placement::default()),
        PopupPosition::Placed
    );
    let off_screen = node(Field::Present(rect(i32::MIN, i32::MIN, 30, 20)));
    assert_eq!(
        position(&off_screen, true, &Placement::default()),
        PopupPosition::Unplaceable
    );
}
