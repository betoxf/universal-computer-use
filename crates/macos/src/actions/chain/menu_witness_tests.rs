use agent_desktop_core::{DeliveryObservation, DeliveryOutcome};

use super::{MenuOpener, opens_menu, settle_by_menu_witness, witness_reading};

const SENT: DeliveryOutcome = DeliveryOutcome::Delivered(DeliveryObservation::Unverified);
const SEEN: DeliveryOutcome = DeliveryOutcome::Delivered(DeliveryObservation::Verified);
const NOTHING: DeliveryOutcome = DeliveryOutcome::NotDelivered;

#[test]
fn only_menu_openers_use_the_menu_witness() {
    for (role, child_menu, expected) in [
        (Some("AXMenuItem"), false, None),
        (Some("AXMenuItem"), true, Some(MenuOpener::SubmenuItem)),
        (Some("AXMenuBarItem"), false, Some(MenuOpener::MenuBarItem)),
        (Some("AXButton"), true, None),
        (None, true, None),
    ] {
        let witness = opens_menu(role, || child_menu);
        assert_eq!(witness, expected);
        let probed = std::cell::Cell::new(false);
        let outcome = if witness.is_some() {
            settle_by_menu_witness(SENT, || {
                probed.set(true);
                Some(false)
            })
        } else {
            SENT
        };
        assert_eq!(outcome, if expected.is_some() { NOTHING } else { SENT });
        assert_eq!(probed.get(), expected.is_some());
    }
}

#[test]
fn submenu_witness_ignores_open_parent_menu() {
    let probed = std::cell::Cell::new(false);
    let settled = settle_by_menu_witness(SENT, || {
        witness_reading(Some(false), MenuOpener::SubmenuItem, || {
            probed.set(true);
            true
        })
    });
    assert_eq!(settled, NOTHING);
    assert!(!probed.get());

    let settled = settle_by_menu_witness(SENT, || {
        witness_reading(Some(false), MenuOpener::MenuBarItem, || {
            probed.set(true);
            true
        })
    });
    assert_eq!(settled, SEEN);
    assert!(probed.get());
}

#[test]
fn menu_witness_settles_every_outcome_and_witness_pair() {
    let unread = DeliveryOutcome::Delivered(DeliveryObservation::Unread);
    for (outcome, witness, expected, probed) in [
        (SENT, Some(true), SEEN, true),
        (SENT, Some(false), NOTHING, true),
        (SENT, None, SENT, true),
        (SEEN, Some(true), SEEN, false),
        (SEEN, Some(false), SEEN, false),
        (NOTHING, Some(true), NOTHING, false),
        (NOTHING, Some(false), NOTHING, false),
        (unread, Some(true), unread, false),
        (unread, Some(false), unread, false),
        (
            DeliveryOutcome::Satisfied,
            Some(false),
            DeliveryOutcome::Satisfied,
            false,
        ),
    ] {
        let asked = std::cell::Cell::new(false);
        let settled = settle_by_menu_witness(outcome, || {
            asked.set(true);
            witness
        });
        assert_eq!(settled, expected, "{outcome:?} witness {witness:?}");
        assert_eq!(asked.get(), probed, "{outcome:?} witness {witness:?}");
    }
}
