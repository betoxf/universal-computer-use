//! The fallback ladder for reading an array attribute: the count call, the
//! paged call, then the singular attribute read.

#[cfg(target_os = "macos")]
use accessibility_sys::{kAXErrorFailure, kAXErrorSuccess};
#[cfg(target_os = "macos")]
use agent_desktop_core::Deadline;
#[cfg(target_os = "macos")]
use core_foundation_sys::{
    array::CFArrayRef,
    base::{CFIndex, CFTypeRef},
    string::CFStringRef,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArrayRung {
    Count,
    Paged,
    Singular,
}

const AX_ERROR_FAILURE: i32 = -25200;

/// Some responders answer the count and the paged read with `kAXErrorFailure`
/// yet serve the whole array through the singular attribute read. Only that
/// error moves a read to the next rung, and the singular read is the last one.
pub(crate) fn escalate(rung: ArrayRung, error: i32) -> Option<ArrayRung> {
    match (rung, error) {
        (ArrayRung::Count | ArrayRung::Paged, AX_ERROR_FAILURE) => Some(ArrayRung::Singular),
        _ => None,
    }
}

pub(crate) fn page_range(len: usize, index: usize, max_values: usize) -> std::ops::Range<usize> {
    let start = index.min(len);
    start..start.saturating_add(max_values).min(len)
}

#[cfg(target_os = "macos")]
fn copy_singular_array(
    element: &crate::tree::AXElement,
    attribute: CFStringRef,
    deadline: Deadline,
) -> (i32, CFArrayRef) {
    use core_foundation_sys::{array::CFArrayGetTypeID, base::CFGetTypeID, base::CFRelease};
    let (error, value) = super::ax_ipc::copy_attribute_value(element, attribute, deadline);
    if error != kAXErrorSuccess || value.is_null() {
        if !value.is_null() {
            unsafe { CFRelease(value) };
        }
        return (error, std::ptr::null());
    }
    if unsafe { CFGetTypeID(value) != CFArrayGetTypeID() } {
        unsafe { CFRelease(value) };
        return (kAXErrorFailure, std::ptr::null());
    }
    (kAXErrorSuccess, value as CFArrayRef)
}

#[cfg(target_os = "macos")]
pub(crate) fn copy_singular_page(
    element: &crate::tree::AXElement,
    attribute: CFStringRef,
    index: CFIndex,
    max_values: CFIndex,
    deadline: Deadline,
) -> (i32, CFArrayRef) {
    use core_foundation_sys::{
        array::{CFArrayCreate, CFArrayGetCount, CFArrayGetValues, kCFTypeArrayCallBacks},
        base::{CFRange, CFRelease},
    };
    let (error, whole) = copy_singular_array(element, attribute, deadline);
    if error != kAXErrorSuccess || whole.is_null() {
        return (error, std::ptr::null());
    }
    let len = usize::try_from(unsafe { CFArrayGetCount(whole) }).unwrap_or(0);
    let range = page_range(
        len,
        usize::try_from(index).unwrap_or(0),
        usize::try_from(max_values).unwrap_or(0),
    );
    let mut items: Vec<*const std::ffi::c_void> = vec![std::ptr::null(); range.len()];
    let page = unsafe {
        CFArrayGetValues(
            whole,
            CFRange::init(range.start as CFIndex, range.len() as CFIndex),
            items.as_mut_ptr(),
        );
        let page = CFArrayCreate(
            std::ptr::null(),
            items.as_ptr(),
            items.len() as CFIndex,
            &kCFTypeArrayCallBacks,
        );
        CFRelease(whole as CFTypeRef);
        page
    };
    if page.is_null() {
        return (kAXErrorFailure, page);
    }
    (kAXErrorSuccess, page)
}

#[cfg(target_os = "macos")]
pub(crate) fn singular_count(
    element: &crate::tree::AXElement,
    attribute: CFStringRef,
    deadline: Deadline,
) -> Result<usize, i32> {
    let (error, array) = copy_singular_array(element, attribute, deadline);
    if error != kAXErrorSuccess {
        return Err(error);
    }
    if array.is_null() {
        return Ok(0);
    }
    let len = unsafe { core_foundation_sys::array::CFArrayGetCount(array) };
    unsafe { core_foundation_sys::base::CFRelease(array as CFTypeRef) };
    usize::try_from(len).map_err(|_| i32::MIN)
}

#[cfg(test)]
#[path = "array_ladder_tests.rs"]
mod tests;
