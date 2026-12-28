//! Safety property S4, stated before the fix: a popup is attributed to a
//! window only through an ownership edge to that window's client, or, where
//! the toolkit sets none, when it is the one popup of the process that has the
//! wanted geometry.
//!
//! Pre-fix counterexample: the popup of window B had the size of a popup that
//! window A's accessible frame described, and `unique_popup` handed it to A.

use super::{PopupOwner, owned_popup, scaled_popup};
use crate::system::x11::protocol::PopupWindow;
use crate::tree::Extents;

const A: u32 = 1;
const B: u32 = 2;

fn popup(id: u32, wide: bool, transient_for: Option<u32>) -> PopupWindow {
    PopupWindow {
        id,
        bounds: Extents {
            x: 0,
            y: 0,
            width: if wide { 120 } else { 80 },
            height: 40,
        },
        transient_for,
    }
}

fn unique_popup(matching: &[PopupWindow]) -> Option<PopupWindow> {
    (matching.len() == 1).then(|| matching[0])
}

type PopupSet = (&'static str, Vec<(bool, Option<u32>)>);

#[test]
fn every_owner_popup_set_and_edge_attributes_by_the_one_size_match() {
    let wanted = (120, 40);
    let sets: [PopupSet; 4] = [
        ("menu only", vec![(true, None)]),
        ("menu and another size", vec![(true, None), (false, None)]),
        ("menu and same size", vec![(true, None), (true, None)]),
        ("another size only", vec![(false, None)]),
    ];
    let owners = [
        PopupOwner::Client {
            id: A,
            sole_window: true,
        },
        PopupOwner::Client {
            id: A,
            sole_window: false,
        },
        PopupOwner::Client {
            id: B,
            sole_window: true,
        },
        PopupOwner::Unknown,
    ];
    for (name, set) in sets {
        for edge in [Some(A), Some(B), None] {
            for owner in owners {
                let all: Vec<PopupWindow> = set
                    .iter()
                    .enumerate()
                    .map(|(i, (wide, _))| popup(100 + i as u32, *wide, edge))
                    .collect();
                let matching: Vec<PopupWindow> = all
                    .iter()
                    .copied()
                    .filter(|p| (p.bounds.width, p.bounds.height) == wanted)
                    .collect();
                let one = matching.len() == 1;
                let allowed = match (owner, edge) {
                    (PopupOwner::Client { id, .. }, Some(e)) => e == id,
                    (
                        PopupOwner::Client {
                            sole_window: true, ..
                        },
                        None,
                    ) => true,
                    (PopupOwner::Unknown, None) => all.len() == 1,
                    _ => false,
                };
                let expected = (one && allowed).then(|| matching[0]);
                assert_eq!(
                    owned_popup(&matching, all.len(), owner),
                    expected,
                    "{name} {owner:?} {edge:?}"
                );
            }
        }
    }
}

#[test]
fn the_popup_of_window_b_is_not_attributed_to_window_a_by_size() {
    let b_popup = popup(100, true, Some(B));
    assert_eq!(unique_popup(&[b_popup]), Some(b_popup));
    assert_eq!(
        owned_popup(
            &[b_popup],
            1,
            PopupOwner::Client {
                id: A,
                sole_window: true
            }
        ),
        None
    );
    assert_eq!(
        owned_popup(
            &[b_popup],
            1,
            PopupOwner::Client {
                id: B,
                sole_window: true
            }
        ),
        Some(b_popup)
    );
}

#[test]
fn a_toolkit_without_an_edge_attributes_only_when_the_process_has_one_window() {
    let menu = popup(100, true, None);
    let tooltip = popup(101, false, None);
    let twin = popup(102, true, None);
    let matching = |all: &[PopupWindow]| -> Vec<PopupWindow> {
        all.iter()
            .copied()
            .filter(|p| p.bounds.width == 120)
            .collect()
    };
    let sole = PopupOwner::Client {
        id: A,
        sole_window: true,
    };
    let several = PopupOwner::Client {
        id: A,
        sole_window: false,
    };
    assert_eq!(
        owned_popup(&matching(&[menu, tooltip]), 2, sole),
        Some(menu)
    );
    assert_eq!(owned_popup(&matching(&[menu, tooltip]), 2, several), None);
    assert_eq!(
        owned_popup(&matching(&[menu, tooltip]), 2, PopupOwner::Unknown),
        None
    );
    assert_eq!(
        owned_popup(&matching(&[menu]), 1, PopupOwner::Unknown),
        Some(menu)
    );
    assert_eq!(owned_popup(&matching(&[menu, twin]), 2, sole), None);
    assert_eq!(owned_popup(&matching(&[tooltip]), 1, sole), None);
}

#[test]
fn a_scale_is_inferred_only_from_the_process_one_popup_without_an_edge() {
    let doubled = PopupWindow {
        bounds: Extents {
            x: 0,
            y: 0,
            width: 240,
            height: 80,
        },
        ..popup(100, true, None)
    };
    let tooltip = popup(101, false, None);
    let logical = (120, 40);
    assert!(scaled_popup(
        &[doubled],
        logical,
        PopupOwner::Client {
            id: A,
            sole_window: true
        }
    ));
    assert!(!scaled_popup(
        &[doubled, tooltip],
        logical,
        PopupOwner::Client {
            id: A,
            sole_window: true
        }
    ));
}

#[test]
fn a_popup_drawn_at_twice_the_logical_size_is_scaled_and_one_at_the_logical_size_is_not() {
    let logical = (120, 40);
    let doubled = PopupWindow {
        bounds: Extents {
            x: 0,
            y: 0,
            width: 240,
            height: 80,
        },
        ..popup(100, true, Some(A))
    };
    let same = popup(101, true, Some(A));
    assert!(scaled_popup(
        &[doubled],
        logical,
        PopupOwner::Client {
            id: A,
            sole_window: true
        }
    ));
    assert!(!scaled_popup(
        &[same],
        logical,
        PopupOwner::Client {
            id: A,
            sole_window: true
        }
    ));
    assert!(!scaled_popup(
        &[doubled],
        logical,
        PopupOwner::Client {
            id: B,
            sole_window: true
        }
    ));
    assert!(!scaled_popup(
        &[doubled, same],
        logical,
        PopupOwner::Client {
            id: A,
            sole_window: true
        }
    ));
}
