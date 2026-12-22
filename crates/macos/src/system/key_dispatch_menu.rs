use agent_desktop_core::{AdapterError, Deadline, ErrorCode, KeyCombo, Modifier};
use std::collections::VecDeque;

use super::{element_attribute, read_error};
use crate::tree::AXElement;
use crate::tree::properties::ax_absence::is_absent_attribute_error;
use crate::tree::properties::menu_shortcut::{
    MODIFIER_CONTROL, MODIFIER_NO_COMMAND, MODIFIER_OPTION, MODIFIER_SHIFT, MenuShortcutRead,
    known_modifiers, read_menu_shortcut,
};

const MAX_MENU_NODES: usize = 2_048;
const MAX_MENU_CHILDREN: usize = 128;
const MAX_MENU_DEPTH: u8 = 8;

pub(super) fn try_menu_bar_shortcut(
    app: &AXElement,
    combo: &KeyCombo,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let Some(target_char) = single_uppercase_character(&combo.key) else {
        return Ok(false);
    };
    let Some(menu_bar) = element_attribute(app, "AXMenuBar", deadline)? else {
        return Ok(false);
    };
    let target_modifiers = combo_to_ax_modifiers(combo);
    let mut queue = VecDeque::from([(menu_bar, 0_u8)]);
    let mut visited = 0_usize;

    while let Some((element, depth)) = queue.pop_front() {
        deadline.ensure_remaining()?;
        visited += 1;
        if visited > MAX_MENU_NODES {
            return Err(incomplete_menu_error("node_limit"));
        }
        let read = read_menu_shortcut(&element, deadline);
        deadline.ensure_remaining()?;
        if shortcut_matches(read, &target_char, target_modifiers)? {
            return crate::actions::ax_helpers::try_ax_action_or_err(&element, "AXPress", deadline);
        }
        if depth >= MAX_MENU_DEPTH {
            if has_children(&element, deadline)? {
                return Err(incomplete_menu_error("depth_limit"));
            }
            continue;
        }
        let children = children(&element, deadline)?;
        queue.extend(
            children
                .into_iter()
                .map(|child| (child, depth.saturating_add(1))),
        );
    }
    Ok(false)
}

fn shortcut_matches(
    read: MenuShortcutRead,
    target_char: &str,
    target_modifiers: u32,
) -> Result<bool, AdapterError> {
    let cmd_char = match read.cmd_char {
        Ok(value) => Some(value),
        Err(error) if is_absent_attribute_error(error) => None,
        Err(error) => return Err(read_error("AXMenuItemCmdChar", error)),
    };
    if cmd_char.is_none_or(|value| value.to_uppercase() != target_char) {
        return Ok(false);
    }
    let modifiers = match read.modifiers {
        Ok(Some(value)) => Some(normalize_menu_modifiers(value)?),
        Ok(None) => return Err(malformed_menu_modifiers()),
        Err(error) if is_absent_modifier_error(error) => None,
        Err(error) => return Err(read_error("AXMenuItemCmdModifiers", error)),
    };
    Ok(modifiers == Some(target_modifiers))
}

fn is_absent_modifier_error(error: i32) -> bool {
    error == accessibility_sys::kAXErrorNoValue
        || error == accessibility_sys::kAXErrorAttributeUnsupported
}

fn children(element: &AXElement, deadline: Deadline) -> Result<Vec<AXElement>, AdapterError> {
    let read = crate::tree::query::child_read::read_attribute_children(
        element,
        "AXChildren",
        MAX_MENU_CHILDREN,
        deadline,
    );
    deadline.ensure_remaining()?;
    validate_menu_children(read)
}

fn has_children(element: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    let read =
        crate::tree::query::child_read::read_attribute_children(element, "AXChildren", 0, deadline);
    deadline.ensure_remaining()?;
    validate_child_status(&read)?;
    Ok(read.total_count > 0)
}

fn validate_menu_children(
    read: crate::tree::query::child_read::ChildRead,
) -> Result<Vec<AXElement>, AdapterError> {
    validate_child_status(&read)?;
    if !read.complete || read.truncated() {
        return Err(
            incomplete_menu_error("child_limit").with_details(serde_json::json!({
                "kind": "child_limit",
                "complete": false,
                "total_count": read.total_count,
                "loaded_count": read.elements.len(),
            })),
        );
    }
    Ok(read.elements)
}

fn validate_child_status(
    read: &crate::tree::query::child_read::ChildRead,
) -> Result<(), AdapterError> {
    if read.status.api_disabled {
        return Err(read_error(
            "AXChildren",
            accessibility_sys::kAXErrorAPIDisabled,
        ));
    }
    if read.status.invalid_element {
        return Err(read_error(
            "AXChildren",
            accessibility_sys::kAXErrorInvalidUIElement,
        ));
    }
    if read.status.health.cannot_complete > 0 || read.status.health.deadline_exhausted > 0 {
        return Err(read_error(
            "AXChildren",
            accessibility_sys::kAXErrorCannotComplete,
        ));
    }
    Ok(())
}

fn single_uppercase_character(key: &str) -> Option<String> {
    if let Some(symbol) = crate::input::keyboard::keyboard_map::punctuation(key) {
        return Some(symbol.to_string());
    }
    (key.chars().count() == 1).then(|| key.to_uppercase())
}

fn combo_to_ax_modifiers(combo: &KeyCombo) -> u32 {
    let mut encoded = if combo
        .modifiers
        .iter()
        .any(|modifier| modifier.generic() == Modifier::Meta)
    {
        0
    } else {
        MODIFIER_NO_COMMAND
    };
    encoded |= combo.modifiers.iter().fold(0, |modifiers, modifier| {
        modifiers
            | match modifier.generic() {
                Modifier::Shift => MODIFIER_SHIFT,
                Modifier::Alt => MODIFIER_OPTION,
                Modifier::Ctrl => MODIFIER_CONTROL,
                _ => 0,
            }
    });
    encoded
}

fn normalize_menu_modifiers(number: i64) -> Result<u32, AdapterError> {
    known_modifiers(number).ok_or_else(malformed_menu_modifiers)
}

fn malformed_menu_modifiers() -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "AXMenuItemCmdModifiers had an invalid value",
    )
    .with_details(serde_json::json!({
        "kind": "menu_modifier_value_invalid",
        "complete": false,
    }))
}

pub(super) fn is_bounded_menu_incomplete(error: &AdapterError) -> bool {
    error.code == ErrorCode::AppUnresponsive
        && error
            .details
            .as_ref()
            .and_then(|details| details.get("kind"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|kind| matches!(kind, "node_limit" | "child_limit" | "depth_limit"))
}

fn incomplete_menu_error(kind: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::AppUnresponsive,
        "Menu shortcut lookup exceeded its bounded accessibility search",
    )
    .with_details(serde_json::json!({ "kind": kind, "complete": false }))
}

#[cfg(test)]
#[path = "key_dispatch_menu_tests.rs"]
mod tests;
