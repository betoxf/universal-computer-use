use agent_desktop_core::AdapterError;

use super::cg_window::{WindowDictionary, bool_field, required_int_field};

/// Whether the inventory lists a window. A normal-level window is listed on or
/// off screen. A floating, panel or utility window an application raises
/// itself (below the Dock level, 20), as accessory apps do, is listed while
/// on screen; off screen it is a hidden helper. System levels stay out.
fn lists_window(layer: i64, on_screen: bool) -> bool {
    match layer {
        0 => true,
        1..DOCK_WINDOW_LEVEL => on_screen,
        _ => false,
    }
}

const DOCK_WINDOW_LEVEL: i64 = 20;

/// Whether the inventory lists the window this CoreGraphics record describes.
pub(super) fn dictionary_is_listed(dictionary: &WindowDictionary) -> Result<bool, AdapterError> {
    dictionary_listing(dictionary).map(|(listed, _)| listed)
}

pub(super) fn dictionary_listing(
    dictionary: &WindowDictionary,
) -> Result<(bool, bool), AdapterError> {
    let layer = required_int_field(dictionary, "kCGWindowLayer")?;
    let visible = bool_field(dictionary, "kCGWindowIsOnscreen")?;
    Ok((lists_window(layer, visible), visible))
}

#[cfg(test)]
#[path = "cg_window_listing_tests.rs"]
mod tests;
