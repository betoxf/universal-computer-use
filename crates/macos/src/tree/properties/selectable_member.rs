//! Whether an element is a member of a selectable collection, decided from
//! what the platform advertises and never from a role or an application.

pub(crate) const MAX_COLLECTION_ANCESTOR_DEPTH: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Advertised {
    Yes,
    No,
    Unknown,
}

/// A member advertises `AXSelected`, settable or not, or sits below an element
/// that advertises a selection attribute. A read that cannot complete counts
/// as a member, so an unknown never authorizes an action that opens.
pub(crate) fn is_selectable_member<T>(
    start: &T,
    advertises_own_selected: impl Fn(&T) -> Advertised,
    advertises_collection_selection: impl Fn(&T) -> Advertised,
    parent: impl Fn(&T) -> Result<Option<T>, ()>,
) -> bool {
    match advertises_own_selected(start) {
        Advertised::No => {}
        Advertised::Yes | Advertised::Unknown => return true,
    }
    let mut current = match parent(start) {
        Ok(next) => next,
        Err(()) => return true,
    };
    for _ in 0..MAX_COLLECTION_ANCESTOR_DEPTH {
        let Some(ancestor) = current else {
            return false;
        };
        match advertises_collection_selection(&ancestor) {
            Advertised::No => {}
            Advertised::Yes | Advertised::Unknown => return true,
        }
        current = match parent(&ancestor) {
            Ok(next) => next,
            Err(()) => return true,
        };
    }
    false
}

#[cfg(target_os = "macos")]
mod live {
    use agent_desktop_core::Deadline;

    use super::{Advertised, is_selectable_member};
    use crate::actions::select::container_select::{SELECTED, SELECTION_ATTRIBUTES};
    use crate::tree::AXElement;
    use crate::tree::properties::attributes::{copy_bool_attr_result, copy_element_attr_result};

    pub(crate) fn element_is_selectable_member(element: &AXElement, deadline: Deadline) -> bool {
        is_selectable_member(
            element,
            |el| presence(copy_bool_attr_result(el, SELECTED, deadline).map(|v| v.is_some())),
            |el| collection_presence(el, deadline),
            |el| copy_element_attr_result(el, "AXParent", deadline).map_err(|_| ()),
        )
    }

    fn collection_presence(element: &AXElement, deadline: Deadline) -> Advertised {
        let mut unknown = false;
        for attribute in SELECTION_ATTRIBUTES {
            match crate::tree::properties::attributes::copy_ax_array_prefix_result(
                element, attribute, 1, deadline,
            ) {
                Ok(Some(_)) => return Advertised::Yes,
                Ok(None) => {}
                Err(_) => unknown = true,
            }
        }
        if unknown {
            Advertised::Unknown
        } else {
            Advertised::No
        }
    }

    fn presence(read: Result<bool, i32>) -> Advertised {
        match read {
            Ok(true) => Advertised::Yes,
            Ok(false) => Advertised::No,
            Err(_) => Advertised::Unknown,
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use live::element_is_selectable_member;

#[cfg(test)]
#[path = "selectable_member_tests.rs"]
mod tests;
