pub const ABSOLUTE_MAX_DEPTH: u8 = agent_desktop_core::ObservationRequest::MAX_RAW_DEPTH;

pub(crate) fn child_attributes(ax_role: Option<&str>) -> &'static [&'static str] {
    if ax_role == Some("AXBrowser") {
        &["AXColumns", "AXContents"]
    } else if ax_role == Some("AXApplication") {
        &["AXWindows", "AXChildren"]
    } else if is_atomic_leaf(ax_role) {
        &["AXChildren"]
    } else {
        &["AXChildren", "AXChildrenInNavigationOrder", "AXContents"]
    }
}

/// Controls that carry no children of their own. `AXChildren` is still read for
/// the custom leaf that builds one late, but the navigation-order and content
/// fallbacks cannot answer for them and are not asked.
fn is_atomic_leaf(ax_role: Option<&str>) -> bool {
    matches!(
        ax_role,
        Some(
            "AXStaticText"
                | "AXImage"
                | "AXCheckBox"
                | "AXRadioButton"
                | "AXSlider"
                | "AXProgressIndicator"
                | "AXValueIndicator"
                | "AXBusyIndicator"
                | "AXSplitter"
                | "AXHandle"
                | "AXSecureTextField"
        )
    )
}

#[cfg(target_os = "macos")]
mod imp {
    use crate::tree::ax_element::AXElement;
    use accessibility_sys::AXUIElementCreateApplication;

    pub fn element_for_pid(pid: i32) -> AXElement {
        AXElement(unsafe { AXUIElementCreateApplication(pid) })
    }
}

pub(crate) use crate::tree::properties::node_attribute_fetch::fetch_node_attrs_with_status_for;
pub(crate) use imp::element_for_pid;

#[cfg(test)]
#[path = "element_tests.rs"]
mod tests;
