//! Reads how much of a web surface an application has published.
//!
//! `AXEnhancedUserInterface` reads back as enabled before the renderer fills its
//! tree, so the only proof that hydrating finished is an `AXWebArea` that
//! reports children. The probe is a small bounded walk from the application's
//! window, and its cost never depends on the size of the web content.

use crate::tree::AXElement;
use accessibility_sys::{kAXChildrenAttribute, kAXFocusedWindowAttribute, kAXRoleAttribute};
use agent_desktop_core::Deadline;
use core_foundation::{base::TCFType, string::CFString};
use std::collections::VecDeque;
use std::time::Duration;

/// How long one observation of the published surface may take.
const PROBE_BUDGET: Duration = Duration::from_millis(200);
const MAX_DEPTH: usize = 14;
const MAX_VISITED: usize = 400;

/// Children below the first `AXWebArea` that has any, or `None` while the
/// application has published no populated web surface. Never spends more than
/// `PROBE_BUDGET` of `deadline`, whatever the tree under the window holds.
pub(crate) fn web_surface_child_count(
    application: &AXElement,
    deadline: Deadline,
) -> Option<usize> {
    let probe = deadline.capped(PROBE_BUDGET);
    let mut pending: VecDeque<(AXElement, usize)> = roots(application, probe)
        .into_iter()
        .map(|window| (window, 0_usize))
        .collect();
    let mut visited = 0_usize;
    while let Some((element, depth)) = pending.pop_front() {
        if probe.is_expired() || visited >= MAX_VISITED {
            return None;
        }
        visited += 1;
        let role = crate::tree::surface_read::string(&element, kAXRoleAttribute, probe)
            .ok()
            .flatten();
        if role.as_deref() == Some("AXWebArea") {
            if let Some(count) = web_area_child_count(&element, probe) {
                return Some(count);
            }
            continue;
        }
        if depth < MAX_DEPTH && can_contain_web_surface(role.as_deref()) {
            pending.extend(
                children(&element, probe)
                    .into_iter()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    None
}

/// Only container roles can host an `AXWebArea`. Skipping toolbars, menus, and
/// leaf controls lets the probe pass dense window chrome without hitting the
/// visit budget before reaching the web view.
fn can_contain_web_surface(role: Option<&str>) -> bool {
    !matches!(
        role,
        Some(
            "AXToolbar"
                | "AXMenuBar"
                | "AXMenu"
                | "AXMenuItem"
                | "AXMenuBarItem"
                | "AXButton"
                | "AXMenuButton"
                | "AXStaticText"
                | "AXImage"
                | "AXTextField"
                | "AXSecureTextField"
                | "AXTextArea"
                | "AXSearchField"
                | "AXCheckBox"
                | "AXRadioButton"
                | "AXSwitch"
                | "AXToggle"
                | "AXSlider"
                | "AXScrollBar"
                | "AXSplitter"
                | "AXHandle"
                | "AXValueIndicator"
                | "AXLink"
                | "AXHeading"
                | "AXProgressIndicator"
                | "AXBusyIndicator"
                | "AXComboBox"
                | "AXPopUpButton"
                | "AXDisclosureTriangle"
        )
    )
}

/// The focused window, or the first window the application lists when it
/// publishes no focused one.
fn roots(application: &AXElement, deadline: Deadline) -> Vec<AXElement> {
    match crate::tree::surface_read::element(application, kAXFocusedWindowAttribute, deadline) {
        Ok(Some(window)) => vec![window],
        _ => crate::tree::application_windows::read(application, deadline)
            .map(|windows| windows.into_iter().take(1).collect())
            .unwrap_or_default(),
    }
}

/// `element`'s child count when this web area has published children. The
/// count is read without copying them, because a hydrated page can hold
/// thousands.
fn web_area_child_count(element: &AXElement, deadline: Deadline) -> Option<usize> {
    let children = CFString::new(kAXChildrenAttribute);
    let count = crate::tree::properties::ax_ipc::attribute_value_count(
        element,
        children.as_concrete_TypeRef(),
        deadline,
    )
    .ok()?;
    (count > 0).then_some(count)
}

fn children(element: &AXElement, deadline: Deadline) -> Vec<AXElement> {
    crate::tree::query::child_read::read_attribute_children(
        element,
        kAXChildrenAttribute,
        MAX_VISITED,
        deadline,
    )
    .elements
}
