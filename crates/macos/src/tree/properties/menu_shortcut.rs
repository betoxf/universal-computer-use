//! A menu item's keyboard shortcut, read once for every consumer.
//!
//! `AXMenuItemCmdChar` is the character, `AXMenuItemCmdVirtualKey` the key code
//! for items with no printable character, and `AXMenuItemCmdModifiers` the
//! `AXMenuItemModifiers` mask from HIServices `AXAttributeConstants.h`: zero
//! means Command alone, and bit 3 means no Command at all.

use agent_desktop_core::Deadline;

pub(crate) const MODIFIER_SHIFT: u32 = 1 << 0;
pub(crate) const MODIFIER_OPTION: u32 = 1 << 1;
pub(crate) const MODIFIER_CONTROL: u32 = 1 << 2;
pub(crate) const MODIFIER_NO_COMMAND: u32 = 1 << 3;

const NAMED_KEYS: &str = "return escape tab space delete forwarddelete home end pageup pagedown \
     left right down up f1 f2 f3 f4 f5 f6 f7 f8 f9 f10 f11 f12";

/// What one batched read of the shortcut attributes found, attribute by
/// attribute. Each field is the decoded value or the `AXError` that attribute
/// answered, and a failure of the whole batch is that error in every field.
/// The reader applies no policy: each consumer decides which errors mean
/// "absent".
#[derive(Debug, PartialEq)]
pub(crate) struct MenuShortcutRead {
    pub(crate) cmd_char: Result<String, i32>,
    /// `Ok(None)` is a value that is not an integer.
    pub(crate) modifiers: Result<Option<i64>, i32>,
    pub(crate) virtual_key: Result<Option<i64>, i32>,
}

impl MenuShortcutRead {
    /// Resolves absent modifiers to the default and leaves unknown values unset.
    pub(crate) fn lenient(self) -> MenuShortcut {
        let modifiers = match self.modifiers {
            Ok(mask) => mask,
            Err(error)
                if error != accessibility_sys::kAXErrorFailure
                    && crate::tree::properties::ax_absence::is_absent_attribute_error(error) =>
            {
                Some(0)
            }
            Err(_) => None,
        };
        MenuShortcut {
            cmd_char: self.cmd_char.ok(),
            modifiers,
            virtual_key: self.virtual_key.ok().flatten(),
        }
    }
}

/// The attributes of one menu item as the snapshot reports them.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct MenuShortcut {
    pub(crate) cmd_char: Option<String>,
    pub(crate) modifiers: Option<i64>,
    pub(crate) virtual_key: Option<i64>,
}

impl MenuShortcut {
    /// The chord in the vocabulary `press` parses, or `None` when the item
    /// binds nothing `press` can send. A virtual key that has a layout
    /// independent name wins over the character, because AppKit reports
    /// control or private use glyphs beside those keys. A modifier bit outside
    /// the four documented ones makes the chord unsendable, so it is omitted
    /// instead of reported with a modifier dropped.
    pub(crate) fn chord(&self) -> Option<String> {
        let modifiers = known_modifiers(self.modifiers?)?;
        let key = self
            .virtual_key
            .and_then(named_key)
            .map(str::to_owned)
            .or_else(|| self.cmd_char.as_deref().and_then(char_key))?;
        let held = [
            (MODIFIER_CONTROL, "ctrl"),
            (MODIFIER_OPTION, "alt"),
            (MODIFIER_SHIFT, "shift"),
        ];
        let mut parts: Vec<&str> = held
            .iter()
            .filter(|(bit, _)| modifiers & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        if modifiers & MODIFIER_NO_COMMAND == 0 {
            parts.push("cmd");
        }
        parts.push(&key);
        Some(parts.join("+"))
    }
}

/// The mask when it holds only the four documented bits.
pub(crate) fn known_modifiers(mask: i64) -> Option<u32> {
    let known = MODIFIER_SHIFT | MODIFIER_OPTION | MODIFIER_CONTROL | MODIFIER_NO_COMMAND;
    u32::try_from(mask).ok().filter(|mask| mask & !known == 0)
}

fn named_key(code: i64) -> Option<&'static str> {
    let code = u16::try_from(code).ok()?;
    NAMED_KEYS.split_whitespace().find(|name| {
        crate::input::keyboard::keyboard_map::key_name_to_code(name).ok() == Some(code)
    })
}

fn char_key(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return None;
    };
    match ch {
        'a'..='z' | 'A'..='Z' => Some(ch.to_ascii_lowercase().to_string()),
        '0'..='9' => Some(ch.to_string()),
        ' ' => Some("space".to_owned()),
        '\t' => Some("tab".to_owned()),
        '\r' | '\u{3}' => Some("return".to_owned()),
        '\u{8}' | '\u{7f}' => Some("delete".to_owned()),
        '\u{1b}' => Some("escape".to_owned()),
        _ => crate::input::keyboard::keyboard_map::punctuation(&ch.to_string())
            .map(|symbol| symbol.to_string()),
    }
}

/// Reads the shortcut attributes in one batched accessibility call.
pub(crate) fn read_menu_shortcut(
    element: &crate::tree::AXElement,
    deadline: Deadline,
) -> MenuShortcutRead {
    use crate::tree::properties::cf_type::{borrowed_cf_number, created_cf_array};
    use crate::tree::properties::{ax_ipc, node_attribute_decode, text_attributes};
    use accessibility_sys::{kAXErrorFailure, kAXErrorNoValue, kAXErrorSuccess};
    use core_foundation::{base::TCFType, string::CFString};

    let names = [
        CFString::new("AXMenuItemCmdChar"),
        CFString::new("AXMenuItemCmdModifiers"),
        CFString::new("AXMenuItemCmdVirtualKey"),
    ];
    let refs: Vec<_> = names.iter().map(TCFType::as_concrete_TypeRef).collect();
    let array = core_foundation::array::CFArray::from_copyable(&refs);
    let (error, values) =
        ax_ipc::copy_multiple_attribute_values(element, array.as_concrete_TypeRef(), deadline);
    let failed = |error| MenuShortcutRead {
        cmd_char: Err(error),
        modifiers: Err(error),
        virtual_key: Err(error),
    };
    if error != kAXErrorSuccess {
        return failed(error);
    }
    let Some(values) = created_cf_array(values).filter(|values| values.len() == 3) else {
        return failed(kAXErrorFailure);
    };
    let mut items = values.iter();
    let (Some(char_item), Some(modifier_item), Some(key_item)) =
        (items.next(), items.next(), items.next())
    else {
        return failed(kAXErrorFailure);
    };
    let integer = |item: &core_foundation::base::CFType| {
        if node_attribute_decode::is_null(item) {
            Err(kAXErrorNoValue)
        } else {
            match node_attribute_decode::slot_error(item) {
                Some(error) => Err(error),
                None => Ok(borrowed_cf_number(item.as_CFTypeRef()).and_then(|n| n.to_i64())),
            }
        }
    };
    MenuShortcutRead {
        cmd_char: if node_attribute_decode::is_null(&char_item) {
            Err(kAXErrorNoValue)
        } else {
            match node_attribute_decode::slot_error(&char_item) {
                Some(error) => Err(error),
                None => text_attributes::decode_complete_string(&char_item),
            }
        },
        modifiers: integer(&modifier_item),
        virtual_key: integer(&key_item),
    }
}

#[cfg(test)]
#[path = "menu_shortcut_tests.rs"]
mod tests;
