//! Replacing the text of a native edit control as an edit.
//!
//! `ValuePattern.SetValue` on a user32 Edit or RichEdit control is
//! `WM_SETTEXT`, which clears the control's modify flag and tells its owner
//! nothing, so a document the owner would prompt to save closes without a
//! prompt. Selecting all text and sending `EM_REPLACESEL` is an edit: it sets
//! the modify flag, records undo and sends `EN_CHANGE`. Both messages are sent
//! to the control window, so no focus moves.

const EDIT_TOKEN: &str = "edit";
const RICH_EDIT_PREFIX: &str = "richedit";

/// Whether a window class names a user32 Edit or RichEdit control, or a
/// toolkit superclass of one that keeps the class name as a dotted token.
pub(crate) fn is_native_edit_class(class: &str) -> bool {
    class.split('.').any(|token| {
        let token = token.to_ascii_lowercase();
        token == EDIT_TOKEN || token.starts_with(RICH_EDIT_PREFIX)
    })
}

#[cfg(target_os = "windows")]
mod imp {
    use super::is_native_edit_class;
    use crate::actions::native_message::send;
    use crate::actions::native_window::NativeWindow;
    use crate::tree::element::UIAElement;
    use crate::tree::properties::property_ids::TreeProperty;
    use crate::tree::properties::property_outcome::{PropertyOutcome, PropertyValue};
    use crate::tree::properties::read_one;
    use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

    const EM_SETSEL: u32 = 0x00B1;
    const EM_REPLACESEL: u32 = 0x00C2;
    const SELECT_ALL_END: isize = -1;
    const CAN_UNDO: usize = 1;

    /// The element's window when it is a native edit control of the element's
    /// verified process.
    pub(crate) fn native_edit(element: &UIAElement) -> Option<NativeWindow> {
        let hwnd: isize = element.0.get_native_window_handle().ok()?.into();
        let PropertyOutcome::Known(PropertyValue::Text(class)) =
            read_one(element, TreeProperty::ClassName)
        else {
            return None;
        };
        is_native_edit_class(&class)
            .then(|| NativeWindow::of(hwnd, element))
            .flatten()
    }

    /// Replaces all text with `value` as one undoable edit.
    pub(crate) fn replace_text(
        edit: &NativeWindow,
        value: &str,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        reject_nul(value)?;
        send(edit, EM_SETSEL, 0, SELECT_ALL_END, deadline)?;
        replace_selection(edit, value, deadline)
    }

    /// Inserts `text` at the caret, or over the selection, as one undoable
    /// edit.
    pub(crate) fn insert_text(
        edit: &NativeWindow,
        text: &str,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        reject_nul(text)?;
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        replace_selection(edit, &text, deadline)
    }

    fn reject_nul(text: &str) -> Result<(), AdapterError> {
        if text.contains('\0') {
            return Err(AdapterError::new(
                ErrorCode::InvalidArgs,
                "A native edit value cannot contain a NUL character",
            )
            .with_disposition(DeliverySemantics::not_delivered()));
        }
        Ok(())
    }

    fn replace_selection(
        edit: &NativeWindow,
        text: &str,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        send(
            edit,
            EM_REPLACESEL,
            CAN_UNDO,
            wide.as_ptr() as isize,
            deadline,
        )
        .map_err(crate::actions::chain::after_delivery)?;
        Ok(true)
    }
}

#[cfg(target_os = "windows")]
pub(crate) use imp::{insert_text, native_edit, replace_text};

#[cfg(test)]
#[path = "edit_replace_tests.rs"]
mod tests;
