use accessibility_sys::{
    kAXErrorAttributeUnsupported, kAXErrorFailure, kAXErrorNoValue, kAXErrorNotImplemented,
    kAXErrorSuccess,
};
use agent_desktop_core::Deadline;
use core_foundation::{base::TCFType, string::CFString};
use core_foundation_sys::base::{CFIndex, CFTypeRef};

use crate::tree::AXElement;
use crate::tree::properties::{ax_absence, ax_value, cf_type::created_cf_array};

pub(crate) struct PagedPrefix<T> {
    pub(crate) elements: Vec<T>,
    pub(crate) stalled: bool,
}

/// A page read that failed, carrying the native code and whether any element
/// had already been returned before the failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrefixReadError {
    pub(crate) error: i32,
    pub(crate) had_progress: bool,
}

pub(crate) fn read_paged_prefix<T>(
    requested: usize,
    page_size: usize,
    mut read_page: impl FnMut(usize, usize) -> Result<Vec<T>, i32>,
) -> Result<PagedPrefix<T>, PrefixReadError> {
    let mut elements = Vec::with_capacity(requested);
    while elements.len() < requested {
        let page_len = (requested - elements.len()).min(page_size);
        let had_progress = !elements.is_empty();
        let page = read_page(elements.len(), page_len).map_err(|error| PrefixReadError {
            error,
            had_progress,
        })?;
        if page.len() > page_len {
            return Err(PrefixReadError {
                error: i32::MIN,
                had_progress,
            });
        }
        let stalled = page.is_empty();
        elements.extend(page);
        if stalled {
            return Ok(PagedPrefix {
                elements,
                stalled: true,
            });
        }
    }
    Ok(PagedPrefix {
        elements,
        stalled: false,
    })
}

/// Atomic leaf controls whose `AXChildren` is not a UI subtree of their own.
pub(crate) fn is_leaf_children_read(attribute: &str, role: Option<&str>) -> bool {
    const LEAF_ROLES: [&str; 9] = [
        "AXTextField",
        "AXStaticText",
        "AXImage",
        "AXCheckBox",
        "AXRadioButton",
        "AXSlider",
        "AXProgressIndicator",
        "AXValueIndicator",
        "AXBusyIndicator",
    ];
    attribute == "AXChildren" && role.is_some_and(|role| LEAF_ROLES.contains(&role))
}

/// Whether an error proves the addressed child attribute absent. `kAXErrorFailure`
/// is AppKit's answer for an unsupported synthetic leaf, never for a container.
pub(crate) fn is_absent_for_read(attribute: &str, role: Option<&str>, error: i32) -> bool {
    error == kAXErrorAttributeUnsupported
        || error == kAXErrorNoValue
        || error == kAXErrorNotImplemented
        || (error == kAXErrorFailure && is_leaf_children_read(attribute, role))
}

/// Whether a single-child leaf `AXChildren` read failed as absent.
pub(crate) fn is_absent_leaf_prefix(
    attribute: &str,
    role: Option<&str>,
    count: usize,
    error: PrefixReadError,
) -> bool {
    count == 1
        && !error.had_progress
        && is_leaf_children_read(attribute, role)
        && ax_absence::is_absent_attribute_error(error.error)
}

/// Copies one native page of attribute values into retained elements.
#[cfg(target_os = "macos")]
pub(super) fn copy_page(
    element: &AXElement,
    attribute: &str,
    index: usize,
    max_values: usize,
    deadline: Deadline,
) -> Result<Vec<AXElement>, i32> {
    let attribute = CFString::new(attribute);
    let index = CFIndex::try_from(index).map_err(|_| i32::MIN)?;
    let max_values = CFIndex::try_from(max_values).map_err(|_| i32::MIN)?;
    let (error, result) = crate::tree::properties::ax_ipc::copy_attribute_values(
        element,
        attribute.as_concrete_TypeRef(),
        index,
        max_values,
        deadline,
    );
    if error != kAXErrorSuccess {
        if !result.is_null() {
            drop(created_cf_array(result as CFTypeRef));
        }
        return Err(error);
    }
    if result.is_null() {
        return Ok(Vec::new());
    }
    let Some(array) = created_cf_array(result as CFTypeRef) else {
        return Err(i32::MIN);
    };
    let expected = array.len() as usize;
    let elements = array
        .into_iter()
        .filter_map(|value| ax_value::retained_ax_element(&value))
        .collect::<Vec<_>>();
    if elements.len() != expected {
        return Err(i32::MIN);
    }
    Ok(elements)
}
