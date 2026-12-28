use super::identity::is_gtk_switch;
use super::role_numbers::{LANDMARK, LIST, PUSH_BUTTON, TERMINAL, TEXT};
use super::states::{EDITABLE, FOCUSABLE, HAS_POPUP, READ_ONLY};
use crate::tree::interfaces::SELECTION_INTERFACE;
use crate::tree::properties::field::{AttributeRead, first_xml_role};
use crate::tree::{Field, NodeTraits};
use agent_desktop_core::{LocatorField, Role};

const LANDMARK_TOKENS: [&str; 7] = [
    "banner",
    "main",
    "navigation",
    "complementary",
    "contentinfo",
    "search",
    "form",
];

fn has_state(states: &Field<Vec<u32>>, bit: u32) -> bool {
    states.state_bits().is_some_and(|bits| bits.has(bit))
}

fn text_role(states: &Field<Vec<u32>>) -> Role {
    if has_state(states, EDITABLE) {
        Role::TextField
    } else {
        Role::Document
    }
}

fn terminal_role(states: &Field<Vec<u32>>) -> Role {
    if has_state(states, FOCUSABLE) && !has_state(states, READ_ONLY) {
        Role::TextField
    } else {
        Role::Document
    }
}

fn push_button_role(states: &Field<Vec<u32>>) -> Role {
    if has_state(states, HAS_POPUP) {
        Role::MenuButton
    } else {
        Role::Button
    }
}

fn list_role(interfaces: &Field<Vec<String>>) -> Role {
    let selectable = interfaces.lists(SELECTION_INTERFACE);
    if selectable {
        Role::ListBox
    } else {
        Role::List
    }
}

fn landmark_role(attributes: &AttributeRead) -> Role {
    match first_xml_role(attributes) {
        Some(token) if LANDMARK_TOKENS.contains(&token.as_str()) => Role::from_token(&token),
        _ => Role::Region,
    }
}

/// The canonical role for an AT-SPI role number. A refinement that depends
/// on another read falls back to the unrefined role when that read failed.
pub(crate) fn role_of(
    number: u32,
    states: &Field<Vec<u32>>,
    interfaces: &Field<Vec<String>>,
    attributes: &AttributeRead,
) -> Role {
    match number {
        TEXT => text_role(states),
        TERMINAL => terminal_role(states),
        PUSH_BUTTON => push_button_role(states),
        LIST => list_role(interfaces),
        LANDMARK => landmark_role(attributes),
        other => base_role(other),
    }
}

/// The role token of a node, or unknown when the role read failed. That is
/// not the canonical `unknown` role: it says nothing was read. A switch is a
/// `switch`, as on macOS and Windows: by its own role number where the bus
/// has one (at-spi2-core 2.56 and later), and by its GTK role name where an
/// older bus makes it a check box.
pub(crate) fn resolve_role(
    traits: &NodeTraits,
    attributes: &AttributeRead,
) -> LocatorField<String> {
    let Some(number) = traits.role.present() else {
        return LocatorField::Unknown;
    };
    let role = if is_gtk_switch(&traits.role, &traits.role_name, attributes) {
        Role::Switch
    } else {
        role_of(*number, &traits.states, &traits.interfaces, attributes)
    };
    LocatorField::Known(role.as_str().to_owned())
}

pub(crate) fn base_role(number: u32) -> Role {
    match number {
        1 | 29 | 81 | 116 | 119 | 120 | 125 | 126 | 127 => Role::StaticText,
        2 | 101 => Role::Alert,
        3 | 26 | 27 | 80 | 100 => Role::Image,
        5 | 9 | 14 | 17 | 20 | 21 | 24 | 25 | 28 | 30 | 39 | 46 | 53 | 68 | 71 | 72 | 77 | 78
        | 85 | 99 | 104 | 105 | 106 | 107 | 128 => Role::Group,
        7 => Role::Checkbox,
        8 | 35 | 45 | 59 => Role::MenuItem,
        10 | 57 => Role::Column,
        11 | 76 => Role::ComboBox,
        12 => Role::DateField,
        13 => Role::DockItem,
        15 | 51 => Role::Slider,
        16 | 19 | 22 | 36 => Role::Dialog,
        23 | 69 | 89 => Role::Window,
        31 | 121 => Role::List,
        32 => Role::Option,
        33 | 34 | 41 => Role::Menu,
        37 => Role::Tab,
        38 => Role::TabList,
        40 | 79 => Role::TextField,
        42 => Role::ProgressBar,
        43 => Role::Button,
        44 => Role::RadioButton,
        47 | 56 | 58 => Role::Cell,
        48 => Role::ScrollBar,
        49 => Role::ScrollArea,
        50 => Role::Separator,
        52 => Role::Incrementor,
        54 | 102 => Role::Status,
        55 => Role::Table,
        60 | 61 | 82 | 92 | 93 | 94 | 96 => Role::Document,
        62 | 130 => Role::Switch,
        63 => Role::Toolbar,
        64 => Role::Tooltip,
        65 | 66 => Role::Outline,
        73 => Role::Paragraph,
        74 => Role::Ruler,
        75 => Role::Application,
        83 => Role::Heading,
        84 => Role::Page,
        87 => Role::Form,
        88 => Role::Link,
        90 => Role::Row,
        91 => Role::TreeItem,
        95 => Role::WebArea,
        97 | 124 => Role::Note,
        98 => Role::ListBox,
        103 | 114 => Role::LevelIndicator,
        108 | 123 => Role::Definition,
        109 => Role::Article,
        110 => Role::Region,
        111 => Role::Log,
        112 => Role::Marquee,
        113 | 117 | 118 => Role::Math,
        115 => Role::Timer,
        122 => Role::Term,
        129 => Role::MenuButton,
        _ => Role::Unknown,
    }
}

#[cfg(test)]
#[path = "roles_tests.rs"]
mod roles_tests;
