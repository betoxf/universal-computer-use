#[cfg(target_os = "macos")]
mod imp {
    use std::{cell::RefCell, collections::HashMap};

    use accessibility_sys::{
        kAXDescriptionAttribute, kAXEnabledAttribute, kAXPlaceholderValueAttribute,
        kAXPositionAttribute, kAXRoleAttribute, kAXSizeAttribute, kAXSubroleAttribute,
        kAXTitleAttribute, kAXTitleUIElementAttribute, kAXValueAttribute,
    };
    use agent_desktop_core::EvidenceRequirements;
    use core_foundation::{
        array::CFArray,
        base::{CFTypeRef, TCFType},
        string::{CFString, CFStringRef},
    };

    pub(crate) const NODE_ATTRIBUTE_COUNT: u64 = 23;
    const NAMES: [&str; NODE_ATTRIBUTE_COUNT as usize] = [
        kAXRoleAttribute,
        kAXTitleAttribute,
        kAXDescriptionAttribute,
        kAXValueAttribute,
        kAXEnabledAttribute,
        "AXFocused",
        "AXExpanded",
        "AXDisclosing",
        "AXSelected",
        "AXHidden",
        "AXElementBusy",
        "AXModal",
        "AXRequired",
        "AXIdentifier",
        "AXDOMIdentifier",
        "AXLabelValue",
        kAXPlaceholderValueAttribute,
        kAXTitleUIElementAttribute,
        kAXPositionAttribute,
        kAXSizeAttribute,
        "AXVerticalScrollBar",
        "AXHorizontalScrollBar",
        kAXSubroleAttribute,
    ];

    struct AttributeNames {
        _names: Vec<CFString>,
        arrays: RefCell<HashMap<u32, CFArray<CFStringRef>>>,
    }

    impl AttributeNames {
        fn new() -> Self {
            let names = NAMES
                .iter()
                .map(|attribute| CFString::new(attribute))
                .collect::<Vec<_>>();
            Self {
                _names: names,
                arrays: RefCell::new(HashMap::new()),
            }
        }

        fn with_array<T>(&self, mask: u32, read: impl FnOnce(&CFArray<CFStringRef>) -> T) -> T {
            let mut arrays = self.arrays.borrow_mut();
            let array = arrays.entry(mask).or_insert_with(|| {
                let refs = self
                    ._names
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| mask & (1_u32 << index) != 0)
                    .map(|(_, attribute)| attribute.as_concrete_TypeRef())
                    .collect::<Vec<_>>();
                CFArray::from_copyable(&refs)
            });
            read(array)
        }
    }

    thread_local! {
        static ATTRIBUTE_NAMES: AttributeNames = AttributeNames::new();
    }

    pub(crate) fn copy_node_attribute_values(
        element: &crate::tree::AXElement,
        mask: u32,
        deadline: agent_desktop_core::Deadline,
    ) -> (i32, CFTypeRef) {
        ATTRIBUTE_NAMES.with(|names| {
            names.with_array(mask, |array| {
                crate::tree::properties::ax_ipc::copy_multiple_attribute_values(
                    element,
                    array.as_concrete_TypeRef(),
                    deadline,
                )
            })
        })
    }

    pub(crate) fn attribute_mask(requirements: EvidenceRequirements) -> u32 {
        use crate::tree::properties::node_attribute_status::{
            AX_DOM_IDENTIFIER, AX_IDENTIFIER, BUSY, DESCRIPTION, DISCLOSING, ENABLED, EXPANDED,
            FOCUSED, HIDDEN, HORIZONTAL_SCROLLBAR, LABEL, MODAL, PLACEHOLDER, POSITION, REQUIRED,
            ROLE, SELECTED, SIZE, SUBROLE, TITLE, TITLE_ELEMENT, VALUE, VERTICAL_SCROLLBAR,
            attribute_bit,
        };
        let mut mask = attribute_bit(ROLE) | attribute_bit(SUBROLE);
        if requirements.name || requirements.description {
            for index in [TITLE, DESCRIPTION, VALUE, LABEL, PLACEHOLDER, TITLE_ELEMENT] {
                mask |= attribute_bit(index);
            }
        }
        if requirements.value {
            mask |= attribute_bit(VALUE);
        }
        if requirements.identifiers {
            mask |= attribute_bit(AX_IDENTIFIER) | attribute_bit(AX_DOM_IDENTIFIER);
        }
        if requirements.states {
            for index in [
                VALUE, ENABLED, FOCUSED, EXPANDED, DISCLOSING, SELECTED, HIDDEN, BUSY, MODAL,
                REQUIRED, POSITION, SIZE,
            ] {
                mask |= attribute_bit(index);
            }
        }
        if requirements.ref_evidence.bounds {
            for index in [POSITION, SIZE] {
                mask |= attribute_bit(index);
            }
        }
        if requirements.ref_evidence.actions {
            for index in [VERTICAL_SCROLLBAR, HORIZONTAL_SCROLLBAR] {
                mask |= attribute_bit(index);
            }
        }
        mask
    }

    pub(crate) fn safe_attribute_mask(requirements: EvidenceRequirements) -> u32 {
        use crate::tree::properties::node_attribute_status::{VALUE, attribute_bit};
        attribute_mask(requirements) & !attribute_bit(VALUE)
    }

    /// How a caller treats roles known to carry no `AXValue`. Bulk traversal
    /// skips them to save a round trip per node; a single-element read keeps
    /// reading, because a custom control can publish a value under any role.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub(crate) enum ValueReadMode {
        RoleFiltered,
        Explicit,
    }

    /// Whether `AXValue` may be read. The secure-field and incomplete
    /// role/subrole guards apply in every mode, so a value is never read from a
    /// secure field or before the role and subrole are known.
    pub(crate) fn should_read_value(
        requirements: EvidenceRequirements,
        role: Option<&str>,
        subrole: Option<&str>,
        role_complete: bool,
        subrole_complete: bool,
        mode: ValueReadMode,
    ) -> bool {
        if !role_complete || !subrole_complete {
            return false;
        }
        let Some(role) = role else {
            return false;
        };
        if role == "AXSecureTextField" || subrole == Some("AXSecureTextField") {
            return false;
        }
        let wanted = requirements.value
            || (requirements.name && role == "AXStaticText")
            || (requirements.states && wants_state_value(role, subrole));
        if !wanted {
            return false;
        }
        match mode {
            ValueReadMode::Explicit => true,
            ValueReadMode::RoleFiltered => !is_non_value_role(
                crate::tree::roles::ax_role_and_subrole_to_str(role, subrole),
            ),
        }
    }

    /// Pure structural container, chrome, and landmark roles that never carry a
    /// scalar `AXValue`, so reading one is a wasted round trip. Generic groups,
    /// rows, cells, and treeitems are intentionally kept because SwiftUI,
    /// WebKit, and spreadsheet tables can surface values on them. Only a
    /// role-filtered read skips these; an explicit read still asks.
    fn is_non_value_role(canonical: &str) -> bool {
        matches!(
            canonical,
            "application"
                | "window"
                | "scrollarea"
                | "toolbar"
                | "menu"
                | "sheet"
                | "drawer"
                | "popover"
                | "webarea"
                | "image"
                | "link"
                | "list"
                | "table"
                | "outline"
                | "column"
                | "tablist"
                | "radiogroup"
                | "ruler"
                | "matte"
                | "layoutitem"
                | "banner"
                | "complementary"
                | "contentinfo"
                | "form"
                | "main"
                | "navigation"
                | "search"
                | "region"
                | "article"
                | "tabpanel"
                | "separator"
        )
    }

    fn wants_state_value(role: &str, subrole: Option<&str>) -> bool {
        let canonical = crate::tree::roles::ax_role_and_subrole_to_str(role, subrole);
        crate::tree::roles::is_toggleable_role(canonical) || canonical == "button"
    }

    pub(crate) fn requested_indices(mask: u32) -> impl Iterator<Item = usize> {
        (0..NODE_ATTRIBUTE_COUNT as usize).filter(move |index| mask & (1_u32 << index) != 0)
    }
}

#[cfg(test)]
pub(crate) use imp::NODE_ATTRIBUTE_COUNT;
#[cfg(target_os = "macos")]
#[cfg(test)]
pub(crate) use imp::attribute_mask;
pub(crate) use imp::{
    ValueReadMode, copy_node_attribute_values, requested_indices, safe_attribute_mask,
    should_read_value,
};

#[cfg(all(test, target_os = "macos"))]
#[path = "node_attribute_names_tests.rs"]
mod tests;
