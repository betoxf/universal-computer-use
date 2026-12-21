//! What a projected read counts as a native read failure. A field the read's
//! purpose never asked for was not read and did not fail, so it adds nothing
//! to the walk's read health and stays unknown in the evidence.

use agent_desktop_core::{LocatorField, LocatorStats};

use super::Projector;
use crate::tree::test_support::helpers::read_of;
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::{Field, WalkLimits};

fn projector(limits: &WalkLimits) -> Projector<'_> {
    Projector {
        limits,
        guid: "",
        stats: LocatorStats::default(),
        session: crate::system::display::session_capabilities::SessionCapabilities::current(),
        with_capabilities: true,
    }
}

#[test]
fn a_field_no_read_asked_for_is_unknown_and_counts_no_failure() {
    let limits = WalkLimits::default();
    let mut projector = projector(&limits);
    let mut read = read_of(PUSH_BUTTON, "Run", &["click"]);
    read.node.extents = Field::NotRequested;
    read.value.value = Field::NotRequested;
    let evidence = projector.evidence_of(&read, false);
    assert_eq!(evidence.ref_evidence.bounds, LocatorField::Unknown);
    assert_eq!(evidence.ref_evidence.window_bounds, LocatorField::Unknown);
    assert_eq!(evidence.value, LocatorField::Unknown);
    assert_eq!(projector.stats.reads.health.native_read_failures, 0);
}

#[test]
fn a_failed_read_still_counts_as_one_native_read_failure() {
    let limits = WalkLimits::default();
    let mut projector = projector(&limits);
    let mut read = read_of(PUSH_BUTTON, "Run", &["click"]);
    read.node.extents = Field::Failed("Component.GetExtents timed out".to_owned());
    read.value.value = Field::Failed("Text.GetText timed out".to_owned());
    let evidence = projector.evidence_of(&read, false);
    assert_eq!(evidence.ref_evidence.bounds, LocatorField::Unknown);
    assert_eq!(evidence.value, LocatorField::Unknown);
    assert_eq!(projector.stats.reads.health.native_read_failures, 2);
}
