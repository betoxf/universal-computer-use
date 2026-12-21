use super::reads_in_popup;
use crate::tree::properties::toolkit_trust::ToolkitKind;

#[test]
fn every_toolkit_and_evidence_combination_reads_in_the_right_window() {
    let kinds = [
        ToolkitKind::Gtk3,
        ToolkitKind::Gtk4,
        ToolkitKind::Qt,
        ToolkitKind::Chromium,
        ToolkitKind::Other,
    ];
    for kind in kinds {
        for frame_is_menu in [false, true] {
            for own_popup_window in [false, true] {
                let expected = match kind {
                    ToolkitKind::Gtk4 => frame_is_menu,
                    ToolkitKind::Gtk3 => own_popup_window,
                    _ => false,
                };
                assert_eq!(
                    reads_in_popup(kind, frame_is_menu, own_popup_window),
                    expected,
                    "{kind:?} menu frame {frame_is_menu} popup window {own_popup_window}"
                );
            }
        }
    }
}

#[test]
fn a_gtk3_menu_opened_by_a_button_reads_in_its_own_popup_window() {
    assert!(reads_in_popup(ToolkitKind::Gtk3, false, true));
    assert!(!reads_in_popup(ToolkitKind::Gtk3, true, false));
}
