use agent_desktop_core::{AdapterError, Deadline, SnapshotSurface};

use super::{AXElement, surface_read};

/// The canonical surface kind of an element. A dialog window style is not a
/// prompt, so `AXDialog` is an alert only while modal and not minimized. A
/// system dialog is the panel a system service opens and is always an alert.
pub(crate) fn classify_surface(
    role: Option<&str>,
    subrole: Option<&str>,
    modal: Option<bool>,
    minimized: Option<bool>,
) -> Option<SnapshotSurface> {
    match subrole {
        Some("AXSheet") => Some(SnapshotSurface::Sheet),
        Some("AXPopover") => Some(SnapshotSurface::Popover),
        Some("AXAlert" | "AXSystemDialog") => Some(SnapshotSurface::Alert),
        Some("AXDialog") if modal == Some(true) && minimized != Some(true) => {
            Some(SnapshotSurface::Alert)
        }
        Some("AXDialog") => None,
        _ => match role {
            Some("AXSheet") => Some(SnapshotSurface::Sheet),
            Some("AXPopover") => Some(SnapshotSurface::Popover),
            _ => None,
        },
    }
}

/// Reads an element's surface kind with the fewest reads: the subrole only for
/// a window, and modal/minimized only for a dialog window.
pub(crate) fn element_surface_kind(
    element: &AXElement,
    deadline: Deadline,
) -> Result<Option<SnapshotSurface>, AdapterError> {
    let role = surface_read::string(element, "AXRole", deadline)?;
    let subrole = match role.as_deref() {
        Some("AXWindow") => surface_read::string(element, "AXSubrole", deadline)?,
        _ => None,
    };
    let (modal, minimized) = if subrole.as_deref() == Some("AXDialog") {
        (
            surface_read::boolean(element, "AXModal", deadline)?,
            surface_read::boolean(element, "AXMinimized", deadline)?,
        )
    } else {
        (None, None)
    };
    Ok(classify_surface(
        role.as_deref(),
        subrole.as_deref(),
        modal,
        minimized,
    ))
}

#[cfg(test)]
#[path = "surface_kind_tests.rs"]
mod tests;
