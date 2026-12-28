use agent_desktop_core::NativeHandle;

use super::tray::TrayTarget;
use crate::tree::{AtspiElement, atspi_element};

/// What a native handle names: a virtual tray node read and acted on through
/// D-Bus identity, a shell control, or an ordinary accessibility element.
/// Every adapter method classifies its handle once and matches the variant.
pub(crate) enum Target<'a> {
    Tray(&'a TrayTarget),
    Shell(&'a AtspiElement),
    Element(&'a NativeHandle),
}

impl<'a> Target<'a> {
    /// Tray or element only: the shell owner is not read, so a method that
    /// treats a shell control like any element pays no bus round trip.
    pub(crate) fn of(handle: &'a NativeHandle) -> Self {
        handle
            .downcast_ref::<TrayTarget>()
            .map_or(Self::Element(handle), Self::Tray)
    }

    /// Tray, shell or element: reads the shell owner once for a handle that
    /// is an accessibility element.
    pub(crate) fn classified(handle: &'a NativeHandle) -> Self {
        match Self::of(handle) {
            Self::Element(handle) => atspi_element(handle)
                .ok()
                .filter(|element| super::shell::is_shell_element(element))
                .map_or(Self::Element(handle), Self::Shell),
            other => other,
        }
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
