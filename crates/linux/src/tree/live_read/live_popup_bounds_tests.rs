use agent_desktop_core::Rect;

use super::live_judge::bounds_projection;
use super::live_project::live_state;
use crate::system::x11::protocol::WindowX11State;
use crate::tree::element::ancestry;
use crate::tree::observe::node_evidence::NodeEvidence;
use crate::tree::observe::node_evidence::evidence_for;
use crate::tree::placement::Placement;
use crate::tree::properties::absence::Liveness;
use crate::tree::test_support::helpers::{read_of, rect, words};
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::{AtspiElement, Field, live_read::live_offscreen::select_frame_origin};

fn node() -> NodeEvidence {
    let mut read = read_of(PUSH_BUTTON, "Open", &["click"]);
    read.node.extents = Field::Present(rect(0, 0, 30, 20));
    NodeEvidence {
        evidence: evidence_for(&read, &menu_element(), ""),
        read,
        liveness: Liveness::Alive,
    }
}

/// The placement of a popup item as the placement read builds it: the popup
/// origin from the candidates when they name exactly one, and the managed
/// window only when no popup origin applies. Returns how often the managed
/// window was read.
fn placement_of(
    popup_candidates: &[(i32, i32)],
    managed: Option<WindowX11State>,
) -> (Placement, usize) {
    let frame = rect(100, 200, 400, 300);
    let managed_reads = std::cell::Cell::new(0);
    let (popup_origin, x11) = select_frame_origin(
        true,
        Some(frame),
        |_| (popup_candidates.len() == 1).then(|| popup_candidates[0]),
        || {
            managed_reads.set(managed_reads.get() + 1);
            managed
        },
    );
    (
        Placement {
            node: Some(rect(110, 220, 30, 20)),
            frame: Some(frame),
            toolkit: gtk4(),
            popup_origin,
            x11,
            ..Placement::default()
        },
        managed_reads.get(),
    )
}

fn gtk4() -> crate::tree::properties::toolkit_id::ToolkitId {
    crate::tree::properties::toolkit_id::ToolkitId {
        name: Some("GTK".to_owned()),
        version: Some("4.14.5".to_owned()),
        ..Default::default()
    }
}

fn menu_element() -> AtspiElement {
    let mut element = AtspiElement::new(":1.1", "/menu/open", 40);
    element.set_ancestry(ancestry::of_root(&AtspiElement::new(":1.1", "/menu", 40)));
    element.set_menu_owner(&AtspiElement::new(":1.1", "/window", 40));
    element
}

fn managed_decoy() -> WindowX11State {
    WindowX11State {
        client_id: 99,
        hidden: false,
        client_origin: (5, 7),
        shadow: (0, 0, 0, 0),
    }
}

#[test]
fn bounds_via_uses_the_unique_popup_origin_and_never_the_managed_decoy() {
    let (placed, managed_reads) = placement_of(&[(500, 600)], Some(managed_decoy()));
    let bounds = bounds_projection(&node().read, &placed, false).expect("matched popup has bounds");

    assert_eq!(
        bounds,
        Rect {
            x: 510.0,
            y: 620.0,
            width: 30.0,
            height: 20.0
        }
    );
    assert_eq!(managed_reads, 0);
}

#[test]
fn an_absent_or_ambiguous_popup_origin_produces_no_bounds_without_fallback() {
    for popup_candidates in [vec![], vec![(500, 600), (700, 800)]] {
        let (placed, managed_reads) = placement_of(&popup_candidates, Some(managed_decoy()));
        assert!(bounds_projection(&node().read, &placed, false).is_none());
        assert_eq!(managed_reads, 0);
    }
}

#[test]
fn ordinary_frames_keep_the_managed_window_origin() {
    let managed = managed_decoy();
    let mut popup_asked = false;
    let (popup, x11) = select_frame_origin(
        false,
        Some(rect(100, 200, 400, 300)),
        |_| {
            popup_asked = true;
            Some((500, 600))
        },
        || Some(managed),
    );
    assert_eq!(popup, None);
    assert_eq!(x11, Some(managed));
    assert!(!popup_asked);
}

#[test]
fn a_viewable_popup_is_known_not_minimized() {
    let mut read = read_of(PUSH_BUTTON, "Open", &["click"]);
    read.node.traits.states = Field::Present(words(&[8, 25]));
    let (placement, _) = placement_of(&[(500, 600)], None);
    assert_eq!(
        live_state(
            &read,
            &evidence_for(&read, &AtspiElement::new(":1.1", "/menu/open", 40), ""),
            &placement
        )
        .expect("state")
        .offscreen,
        Some(false)
    );
}
