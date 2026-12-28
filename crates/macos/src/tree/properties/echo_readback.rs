//! Reads a text field's value and UTF-16 selection for echo typing.

use std::ops::Range;

use accessibility_sys::{AXValueGetTypeID, AXValueGetValue, kAXValueTypeCFRange};
use agent_desktop_core::typing::{FieldObservation, FieldSnapshot};
use agent_desktop_core::{Deadline, ObservationBudget};
use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType};
use core_foundation::string::CFString;
use core_foundation_sys::base::CFRange;

use crate::tree::AXElement;
use crate::tree::observation_usage::ObservationUsage;
use crate::tree::properties::{
    ax_absence, ax_ipc, bounded_string::BoundedString, cf_type::created_cf_array,
    node_attribute_decode,
};

const ROLE: &str = "AXRole";
const SUBROLE: &str = "AXSubrole";
const VALUE: &str = "AXValue";
const SELECTION: &str = "AXSelectedTextRange";

/// A field whose role and subrole let echo typing read its value this run.
pub(crate) struct ReadableProbe;

impl ReadableProbe {
    /// Decides once per run whether the field can echo. A secure field, or one
    /// whose role cannot be read, answers `None` before any value read.
    pub(crate) fn prepare(element: &AXElement, deadline: Deadline) -> Option<Self> {
        let (role, subrole) = read_role_and_subrole(element, deadline)?;
        readable_role(role, subrole).then_some(Self)
    }

    /// Reads the value and selection in one AX call.
    pub(crate) fn observe(&self, element: &AXElement, deadline: Deadline) -> FieldObservation {
        match read(element, deadline) {
            Ok(Some(snapshot)) => FieldObservation::Readable(snapshot),
            Ok(None) => FieldObservation::Unavailable,
            Err(_) => FieldObservation::Failed,
        }
    }
}

fn read_role_and_subrole(
    element: &AXElement,
    deadline: Deadline,
) -> Option<(Option<String>, Option<String>)> {
    let names = [CFString::new(ROLE), CFString::new(SUBROLE)];
    let refs = names
        .iter()
        .map(|name| name.as_concrete_TypeRef())
        .collect::<Vec<_>>();
    let attributes = CFArray::from_copyable(&refs);
    let (error, raw) =
        ax_ipc::copy_multiple_attribute_values(element, attributes.as_concrete_TypeRef(), deadline);
    if error != accessibility_sys::kAXErrorSuccess || raw.is_null() {
        if !raw.is_null() {
            drop(created_cf_array(raw));
        }
        return None;
    }
    let items = created_cf_array(raw)?;
    let mut items = items.into_iter();
    let (Some(role), Some(subrole)) = (items.next(), items.next()) else {
        return None;
    };
    Some((
        optional_string(&role).ok()?,
        optional_string(&subrole).ok()?,
    ))
}

fn optional_string(item: &CFType) -> Result<Option<String>, i32> {
    if node_attribute_decode::is_null(item) {
        return Ok(None);
    }
    if let Some(error) = node_attribute_decode::slot_error(item) {
        return if ax_absence::is_absent_attribute_error(error) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    item.downcast::<CFString>()
        .map(|value| Some(value.to_string()))
        .ok_or(accessibility_sys::kAXErrorFailure)
}

fn readable_role(role: Option<String>, subrole: Option<String>) -> bool {
    let secure = role.as_deref() == Some("AXSecureTextField")
        || subrole.as_deref() == Some("AXSecureTextField");
    !secure
        && matches!(
            role.as_deref(),
            Some("AXTextField" | "AXTextArea" | "AXComboBox")
        )
}

fn read(element: &AXElement, deadline: Deadline) -> Result<Option<FieldSnapshot>, i32> {
    let names = [CFString::new(VALUE), CFString::new(SELECTION)];
    let refs = names
        .iter()
        .map(|name| name.as_concrete_TypeRef())
        .collect::<Vec<_>>();
    let attributes = CFArray::from_copyable(&refs);
    let (error, raw) =
        ax_ipc::copy_multiple_attribute_values(element, attributes.as_concrete_TypeRef(), deadline);
    if error != accessibility_sys::kAXErrorSuccess || raw.is_null() {
        if !raw.is_null() {
            drop(created_cf_array(raw));
        }
        return if error == accessibility_sys::kAXErrorSuccess
            || ax_absence::is_absent_attribute_error(error)
        {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let Some(items) = created_cf_array(raw) else {
        return Err(accessibility_sys::kAXErrorFailure);
    };
    let mut items = items.into_iter();
    let (Some(value), Some(selection)) = (items.next(), items.next()) else {
        return Err(accessibility_sys::kAXErrorFailure);
    };
    let value = match text(&value) {
        Ok(Some(value)) => value,
        Ok(None) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some(FieldSnapshot {
        value,
        selection: range(&selection),
    }))
}

fn text(item: &CFType) -> Result<Option<String>, i32> {
    if node_attribute_decode::is_null(item) {
        return Ok(None);
    }
    if let Some(error) = node_attribute_decode::slot_error(item) {
        return if ax_absence::is_absent_attribute_error(error) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let Some(text) = item.downcast::<CFString>() else {
        return Err(accessibility_sys::kAXErrorFailure);
    };
    let mut usage = ObservationUsage::new(ObservationBudget::default());
    let bounded = BoundedString::from_cf(&text, &mut usage)
        .map_err(|_| accessibility_sys::kAXErrorFailure)?;
    if !bounded.complete {
        return Ok(None);
    }
    Ok(Some(bounded.value))
}

fn range(item: &CFType) -> Option<Range<usize>> {
    if node_attribute_decode::is_null(item)
        || node_attribute_decode::slot_error(item).is_some()
        || item.type_of() != unsafe { AXValueGetTypeID() }
    {
        return None;
    }
    let mut range = CFRange {
        location: 0,
        length: 0,
    };
    if !unsafe {
        AXValueGetValue(
            item.as_CFTypeRef() as _,
            kAXValueTypeCFRange,
            (&mut range as *mut CFRange).cast(),
        )
    } {
        return None;
    }
    let (Ok(start), Ok(length)) = (
        usize::try_from(range.location),
        usize::try_from(range.length),
    ) else {
        return None;
    };
    start.checked_add(length).map(|end| start..end)
}

#[cfg(test)]
#[path = "echo_readback_tests.rs"]
mod tests;
