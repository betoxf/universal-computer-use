use super::classify_surface;
use agent_desktop_core::SnapshotSurface::{Alert, Popover, Sheet};

#[test]
fn classifies_every_surface_kind() {
    let window = Some("AXWindow");
    let (yes, no) = (Some(true), Some(false));
    let cases = [
        (Some("AXSheet"), None, None, None, Some(Sheet)),
        (window, Some("AXSheet"), None, None, Some(Sheet)),
        (Some("AXPopover"), None, None, None, Some(Popover)),
        (window, Some("AXPopover"), None, None, Some(Popover)),
        (window, Some("AXAlert"), None, None, Some(Alert)),
        (window, Some("AXSystemDialog"), no, no, Some(Alert)),
        (window, Some("AXDialog"), yes, no, Some(Alert)),
        (window, Some("AXDialog"), yes, None, Some(Alert)),
        (window, Some("AXDialog"), no, no, None),
        (window, Some("AXDialog"), None, None, None),
        (window, Some("AXDialog"), yes, yes, None),
        (window, Some("AXStandardWindow"), None, None, None),
        (Some("AXButton"), None, None, None, None),
    ];
    for (role, subrole, modal, minimized, expected) in cases {
        assert_eq!(
            classify_surface(role, subrole, modal, minimized),
            expected,
            "{subrole:?}"
        );
    }
}
