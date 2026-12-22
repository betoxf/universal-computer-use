//! The Wayland output layout as a display source for compositors that answer
//! no `DisplayConfig` interface. Property: only an output set with true logical
//! positions answers; a layout without them is "no answer", so the next source
//! runs. Wayland has no primary output: the one at the origin stands in, else
//! the left-most and then top-most.
use std::path::Path;

use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};

use super::LogicalMonitor;
use crate::system::display::wayland_displays;
use crate::system::display::wayland_outputs::{self, OutputLayout};

/// The logical monitors the compositor on `path` reports, or `None` when it
/// answers no positioned outputs.
pub(super) fn displays(
    path: &Path,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let Some(layout) = wayland_outputs::read_path(path, deadline)? else {
        return Ok(None);
    };
    Ok(monitors(&layout).map(wayland_displays))
}

fn monitors(layout: &OutputLayout) -> Option<Vec<LogicalMonitor>> {
    if !layout.positioned {
        return None;
    }
    let mut monitors: Vec<LogicalMonitor> = layout
        .outputs
        .iter()
        .map(|output| LogicalMonitor {
            x: output.x,
            y: output.y,
            width: output.width,
            height: output.height,
            scale: output.scale,
            primary: false,
            connectors: vec![output.name.clone()],
        })
        .collect();
    let origin = monitors.iter().position(|m| (m.x, m.y) == (0, 0));
    let primary = origin.or_else(|| {
        (0..monitors.len()).min_by_key(|index| (monitors[*index].x, monitors[*index].y))
    });
    if let Some(index) = primary {
        monitors[index].primary = true;
    }
    Some(monitors)
}

#[cfg(test)]
#[path = "wayland_output_tests.rs"]
mod tests;
