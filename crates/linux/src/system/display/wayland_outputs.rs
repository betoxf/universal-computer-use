//! The output layout a Wayland compositor advertises: each output's logical
//! rectangle, scale and transform, and the mapping from a desktop point to the
//! output that holds it. Properties: `xdg_output` gives the true logical
//! position and size (`wl_output` geometry reports no usable position), so
//! without it the layout is read from `wl_output` alone and the point mapping
//! is unavailable; the output manager, where present, supplies the exact scale
//! and transform; a missing socket, a broken stream and a compositor with no
//! output are "no answer", and only the silent cause is an error.
use std::path::Path;

use agent_desktop_core::{AdapterError, Deadline};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::ZxdgOutputManagerV1;
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::ZwlrOutputManagerV1;

use super::wayland_registry::{Link, open};

#[path = "wayland_outputs_state.rs"]
mod state;
use state::{Head, RawOutput, State};

const OUTPUT_INTERFACE: &str = "wl_output";
const LOGICAL_INTERFACE: &str = "zxdg_output_manager_v1";
const MANAGER_INTERFACE: &str = "zwlr_output_manager_v1";
const OUTPUT_VERSION: u32 = 4;
const LOGICAL_VERSION: u32 = 3;
const MANAGER_VERSION: u32 = 4;

/// One output in desktop coordinates. `transform` is the `wl_output`
/// transform value: 0 normal, 1 to 3 quarter turns, 4 to 7 flipped.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutputInfo {
    pub(crate) name: String,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) scale: f64,
    pub(crate) transform: u32,
}

/// Why a desktop point names no output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointError {
    MappingUnavailable,
    OutsideEveryOutput,
}

/// The outputs of a session. `positioned` is false when the compositor gave no
/// logical positions, and then no point can be mapped.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutputLayout {
    pub(crate) outputs: Vec<OutputInfo>,
    pub(crate) positioned: bool,
}

impl OutputLayout {
    /// The first output whose logical rectangle holds the point.
    pub(crate) fn output_at(&self, x: i32, y: i32) -> Result<&OutputInfo, PointError> {
        if !self.positioned {
            return Err(PointError::MappingUnavailable);
        }
        self.outputs
            .iter()
            .find(|output| {
                x >= output.x
                    && y >= output.y
                    && i64::from(x) < i64::from(output.x) + i64::from(output.width)
                    && i64::from(y) < i64::from(output.y) + i64::from(output.height)
            })
            .ok_or(PointError::OutsideEveryOutput)
    }
}

/// The layout of the compositor on `path`, or `None` when nothing there
/// answers.
pub(crate) fn read_path(
    path: &Path,
    deadline: Deadline,
) -> Result<Option<OutputLayout>, AdapterError> {
    match open::<State>(path, deadline)? {
        Some(link) => read_layout(link, deadline),
        None => Ok(None),
    }
}

fn read_layout(
    mut link: Link<State>,
    deadline: Deadline,
) -> Result<Option<OutputLayout>, AdapterError> {
    let mut state = State::default();
    if !link.roundtrip(&mut state, deadline)? {
        return Ok(None);
    }
    let outputs = state.record.advertised(OUTPUT_INTERFACE);
    if outputs.is_empty() {
        return Ok(None);
    }
    let qh = link.handle();
    let logical = state.record.advertised(LOGICAL_INTERFACE).first().map(
        |&(global, version)| -> ZxdgOutputManagerV1 {
            link.registry()
                .bind(global, version.min(LOGICAL_VERSION), &qh, ())
        },
    );
    let _manager = state.record.advertised(MANAGER_INTERFACE).first().map(
        |&(global, version)| -> ZwlrOutputManagerV1 {
            link.registry()
                .bind(global, version.min(MANAGER_VERSION), &qh, ())
        },
    );
    for (global, version) in outputs {
        let index = state.outputs.len();
        state.outputs.push(RawOutput {
            global,
            integer_scale: 1,
            ..RawOutput::default()
        });
        let output: WlOutput =
            link.registry()
                .bind(global, version.min(OUTPUT_VERSION), &qh, index);
        if let Some(manager) = &logical {
            manager.get_xdg_output(&output, &qh, index);
        }
    }
    if !link.roundtrip(&mut state, deadline)? {
        return Ok(None);
    }
    let positioned = logical.is_some();
    let layout = OutputLayout {
        outputs: state
            .outputs
            .iter()
            .filter_map(|raw| output_info(raw, &state.heads, positioned))
            .collect(),
        positioned,
    };
    Ok((!layout.outputs.is_empty()).then_some(layout))
}

fn turned(transform: u32) -> bool {
    transform & 1 == 1
}

fn name_of(raw: &RawOutput) -> String {
    raw.names
        .iter()
        .flatten()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("wl-output-{}", raw.global))
}

/// The scale is the current mode's pixels over the logical width, taken along
/// the axis a quarter turn swaps, so a fractional scale survives; without a
/// mode it is the integer `wl_output` scale, and without that one.
fn derived_scale(raw: &RawOutput, logical_width: i32, transform: u32) -> f64 {
    let pixels = raw
        .mode
        .map(|(width, height)| if turned(transform) { height } else { width });
    match pixels {
        Some(pixels) if pixels > 0 && logical_width > 0 => {
            f64::from(pixels) / f64::from(logical_width)
        }
        _ if raw.integer_scale > 0 => f64::from(raw.integer_scale),
        _ => 1.0,
    }
}

fn head_for<'a>(name: &str, heads: &'a [(ObjectId, Head)]) -> Option<&'a Head> {
    heads
        .iter()
        .map(|(_, head)| head)
        .find(|head| head.enabled && head.name.as_deref() == Some(name))
}

fn output_info(
    raw: &RawOutput,
    heads: &[(ObjectId, Head)],
    positioned: bool,
) -> Option<OutputInfo> {
    let name = name_of(raw);
    let head = head_for(&name, heads);
    let transform = head
        .and_then(|head| head.transform)
        .unwrap_or(raw.transform);
    let (x, y, width, height) = if positioned {
        let (x, y) = raw.position?;
        let (width, height) = raw
            .size
            .filter(|&(width, height)| width > 0 && height > 0)?;
        (x, y, width, height)
    } else {
        let (pixels_wide, pixels_high) = raw.mode.filter(|&(w, h)| w > 0 && h > 0)?;
        let factor = raw.integer_scale.max(1);
        let (wide, high) = if turned(transform) {
            (pixels_high, pixels_wide)
        } else {
            (pixels_wide, pixels_high)
        };
        (0, 0, wide / factor, high / factor)
    };
    let scale = head
        .and_then(|head| head.scale)
        .filter(|scale| *scale > 0.0)
        .unwrap_or_else(|| derived_scale(raw, width, transform));
    Some(OutputInfo {
        name,
        x,
        y,
        width,
        height,
        scale,
        transform,
    })
}

#[cfg(test)]
#[path = "wayland_outputs_tests.rs"]
mod tests;
