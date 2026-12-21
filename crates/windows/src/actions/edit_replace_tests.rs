use super::is_native_edit_class;

#[test]
fn user32_edit_and_rich_edit_classes_are_native_edits() {
    for class in [
        "Edit",
        "RICHEDIT50W",
        "RichEdit20W",
        "WindowsForms10.EDIT.app.0.141b42a_r6_ad1",
        "WindowsForms10.RichEdit20W.app.0.141b42a_r6_ad1",
    ] {
        assert!(is_native_edit_class(class), "{class}");
    }
}

#[test]
fn other_classes_are_not_native_edits() {
    for class in [
        "",
        "Button",
        "ComboBox",
        "Editor",
        "TextBlock",
        "Chrome_RenderWidgetHostHWND",
        "ComboLBox",
    ] {
        assert!(!is_native_edit_class(class), "{class}");
    }
}
