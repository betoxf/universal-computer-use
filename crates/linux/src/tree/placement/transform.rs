//! The one mapping between a toolkit's logical coordinates and X pixels.

use super::extents::is_sentinel;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::surface_state::SurfaceTransport;
use crate::system::x11::{X11Client, X11Read};
use crate::tree::Extents;

const TOLERANCE_PIXELS: i64 = 2;
const TOLERANCE_PERCENT: i64 = 4;
const QUARTER_UNIT: u8 = 4;
const QUARTER_MAX: u8 = 16;

/// A device scale in quarter steps: 4 is 1.0 and 16 is 4.0. All arithmetic is
/// integer. A rectangle maps to the device pixels that lie wholly inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Quarter(u8);

impl Quarter {
    pub(crate) const UNIT: Quarter = Quarter(QUARTER_UNIT);

    pub(crate) fn new(steps: u8) -> Option<Self> {
        (QUARTER_UNIT..=QUARTER_MAX)
            .contains(&steps)
            .then_some(Self(steps))
    }

    fn near(self, logical: i32) -> Option<i32> {
        let scaled = i64::from(logical) * i64::from(self.0);
        i32::try_from(-(-scaled).div_euclid(i64::from(QUARTER_UNIT))).ok()
    }

    pub(crate) fn scale_rect(self, rect: Extents) -> Option<Extents> {
        if is_sentinel(rect) {
            return None;
        }
        let end = |origin: i32, size: i32| origin.checked_add(size);
        let (x, y) = (self.near(rect.x)?, self.near(rect.y)?);
        let (right, bottom) = (
            self.near(end(rect.x, rect.width)?)?,
            self.near(end(rect.y, rect.height)?)?,
        );
        Some(Extents {
            x,
            y,
            width: right.checked_sub(x)?,
            height: bottom.checked_sub(y)?,
        })
    }

    pub(crate) fn unscale_point(self, point: (i32, i32)) -> (i32, i32) {
        let down = |device: i32| {
            let logical =
                (i64::from(device) * i64::from(QUARTER_UNIT)).div_euclid(i64::from(self.0));
            i32::try_from(logical).unwrap_or(device)
        };
        (down(point.0), down(point.1))
    }
}

/// Which coordinates a toolkit reports for a window: `Screen` is the root
/// window's, `Window` is the window's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Space {
    Screen,
    Window,
}

impl Space {
    pub(crate) fn of(reports_global_position: bool) -> Self {
        if reports_global_position {
            Self::Screen
        } else {
            Self::Window
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Uncalibrated {
    NoWindowOrigin,
    NoUniqueClient,
    NoNativeEvidence,
    RatioUnmatched,
    OriginDisagrees,
    PopupUnmeasured,
}

impl Uncalibrated {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NoWindowOrigin => "no_window_origin",
            Self::NoUniqueClient => "no_unique_client",
            Self::NoNativeEvidence => "no_native_evidence",
            Self::RatioUnmatched => "ratio_unmatched",
            Self::OriginDisagrees => "origin_disagrees",
            Self::PopupUnmeasured => "popup_unmeasured",
        }
    }
}

/// The evidence one calibration was measured from. Two equal epochs mean one
/// capability record and the same frame and client rectangles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SurfaceEpoch {
    generation: u64,
    frame: Extents,
    client: Option<(u32, Extents)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Calibration {
    epoch: SurfaceEpoch,
    scale: Quarter,
    origin: (i32, i32),
    space: Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transform {
    Calibrated(Calibration),
    Uncalibrated(Uncalibrated),
}

impl Calibration {
    pub(crate) fn epoch(&self) -> SurfaceEpoch {
        self.epoch
    }

    pub(crate) fn scale(&self) -> Quarter {
        self.scale
    }

    pub(crate) fn space(&self) -> Space {
        self.space
    }

    pub(crate) fn to_device(self, rect: Extents) -> Option<Extents> {
        self.scale.scale_rect(rect)?.offset(self.origin)
    }

    pub(crate) fn to_logical(self, device: (i32, i32)) -> Option<(i32, i32)> {
        Some(self.scale.unscale_point((
            device.0.checked_sub(self.origin.0)?,
            device.1.checked_sub(self.origin.1)?,
        )))
    }
}

#[cfg(test)]
impl Calibration {
    pub(crate) fn for_test(steps: u8, origin: (i32, i32), space: Space) -> Self {
        let Transform::Calibrated(identity) = Transform::shell_identity() else {
            unreachable!("the shell identity is calibrated");
        };
        Self {
            scale: Quarter::new(steps).expect("a quarter step"),
            origin,
            space,
            epoch: SurfaceEpoch {
                frame: Extents {
                    x: origin.0,
                    y: origin.1,
                    width: 0,
                    height: 0,
                },
                ..identity.epoch
            },
        }
    }
}

#[cfg(test)]
impl Transform {
    pub(crate) fn at_for_test(steps: u8, origin: (i32, i32), space: Space) -> Self {
        Self::Calibrated(Calibration::for_test(steps, origin, space))
    }
}

impl Transform {
    pub(crate) fn shell_identity() -> Self {
        Self::Calibrated(Calibration {
            epoch: SurfaceEpoch {
                generation: 0,
                frame: Extents {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                client: None,
            },
            scale: Quarter::UNIT,
            origin: (0, 0),
            space: Space::Screen,
        })
    }

    /// The scale to aim through: the calibration's own, or, when the point
    /// was aimed through the epoch `aimed`, only a calibration of that epoch.
    pub(crate) fn scale_in(&self, aimed: Option<&SurfaceEpoch>) -> Option<Quarter> {
        match aimed {
            Some(epoch) => self.calibrated_for(epoch),
            None => self.calibration(),
        }
        .map(Calibration::scale)
    }

    pub(crate) fn calibration(&self) -> Option<&Calibration> {
        match self {
            Self::Calibrated(calibration) => Some(calibration),
            Self::Uncalibrated(_) => None,
        }
    }

    /// The calibration, only when it was measured from the evidence `fresh`
    /// names. A transform of another epoch or an uncalibrated one certifies
    /// nothing.
    pub(crate) fn calibrated_for(&self, fresh: &SurfaceEpoch) -> Option<&Calibration> {
        self.calibration()
            .filter(|calibration| calibration.epoch == *fresh)
    }
}

pub(crate) struct MeasureInput<'a> {
    pub(crate) generation: u64,
    pub(crate) transport: SurfaceTransport,
    pub(crate) correlation: &'a X11Read<NativeCorrelation>,
    pub(crate) clients: &'a [X11Client],
    pub(crate) frame: Option<Extents>,
    pub(crate) space: Space,
}

pub(crate) fn visible_of(client: &X11Client) -> Option<Extents> {
    let bounds = client.bounds?;
    let (left, top, right, bottom) = client.shadow;
    Some(Extents {
        x: bounds.x.checked_add(left)?,
        y: bounds.y.checked_add(top)?,
        width: bounds.width.checked_sub(left)?.checked_sub(right)?,
        height: bounds.height.checked_sub(top)?.checked_sub(bottom)?,
    })
}

fn steps_on_axis(observed: i32, logical: i32) -> Vec<u8> {
    let (observed, logical) = (i64::from(observed), i64::from(logical));
    if observed <= 0 || logical <= 0 {
        return Vec::new();
    }
    let unit = i64::from(QUARTER_UNIT);
    let tolerance = unit * (TOLERANCE_PIXELS + observed * TOLERANCE_PERCENT / 100);
    (QUARTER_UNIT..=QUARTER_MAX)
        .filter(|steps| (observed * unit - logical * i64::from(*steps)).abs() <= tolerance)
        .collect()
}

/// The one quarter step at which `logical` fits `visible` on both axes.
pub(crate) fn fitted_scale(visible: Extents, logical: Extents) -> Option<Quarter> {
    match (
        steps_on_axis(visible.width, logical.width).as_slice(),
        steps_on_axis(visible.height, logical.height).as_slice(),
    ) {
        ([across], [down]) if across == down => Quarter::new(*across),
        _ => None,
    }
}

/// The part of the client that the frame's size describes: a screen-space
/// toolkit's frame includes any client-side shadow, a window-space toolkit's
/// excludes it.
fn observed_of(client: &X11Client, space: Space) -> Option<Extents> {
    match space {
        Space::Screen => client.bounds,
        Space::Window => visible_of(client),
    }
}

pub(super) fn holds_within_tolerance(outer: Extents, inner: Extents) -> bool {
    let slack = TOLERANCE_PIXELS;
    let end = |origin: i32, size: i32| i64::from(origin) + i64::from(size);
    i64::from(inner.x) >= i64::from(outer.x) - slack
        && i64::from(inner.y) >= i64::from(outer.y) - slack
        && end(inner.x, inner.width) <= end(outer.x, outer.width) + slack
        && end(inner.y, inner.height) <= end(outer.y, outer.height) + slack
}

fn candidates<'a>(correlation: &NativeCorrelation, clients: &'a [X11Client]) -> Vec<&'a X11Client> {
    let ids: &[u32] = match correlation {
        NativeCorrelation::UniqueBijection(id) => std::slice::from_ref(id),
        NativeCorrelation::Ambiguous(ids) => ids,
        NativeCorrelation::Incomplete => &[],
    };
    ids.iter()
        .filter_map(|id| clients.iter().find(|client| client.id == *id))
        .collect()
}

/// The one place a transform is computed. The rules, in order: a native
/// Wayland surface has no window origin; no readable X evidence is no
/// calibration; the scale is the one quarter step that fits every candidate
/// client on both axes; a screen-space toolkit must also have every candidate
/// inside the scaled frame, and a window-space toolkit needs its one client
/// and reads the shadow that client publishes, assuming none when it
/// publishes none.
pub(crate) fn measure(input: MeasureInput<'_>) -> Transform {
    let refuse = Transform::Uncalibrated;
    if input.transport == SurfaceTransport::WaylandNative {
        return refuse(Uncalibrated::NoWindowOrigin);
    }
    let X11Read::Ready(correlation) = input.correlation else {
        return refuse(Uncalibrated::NoNativeEvidence);
    };
    let found = candidates(correlation, input.clients);
    let Some(frame) = input.frame.filter(|_| !found.is_empty()) else {
        return refuse(Uncalibrated::NoNativeEvidence);
    };
    let mut scale: Option<Quarter> = None;
    for client in &found {
        let Some(observed) = observed_of(client, input.space) else {
            return refuse(Uncalibrated::NoNativeEvidence);
        };
        let fitted = match input.space {
            Space::Screen => super::calibrate::fitted_screen_scale(client, observed, frame),
            Space::Window => fitted_scale(observed, frame),
        };
        match (scale, fitted) {
            (_, None) => return refuse(Uncalibrated::RatioUnmatched),
            (Some(known), Some(next)) if known != next => {
                return refuse(Uncalibrated::RatioUnmatched);
            }
            _ => scale = fitted,
        }
    }
    let Some(scale) = scale else {
        return refuse(Uncalibrated::RatioUnmatched);
    };
    let unique = match (correlation, found.as_slice()) {
        (NativeCorrelation::UniqueBijection(_), [client]) => {
            client.bounds.map(|bounds| (client.id, bounds))
        }
        _ => None,
    };
    let origin = match input.space {
        Space::Screen => {
            let Some(scaled) = scale.scale_rect(frame) else {
                return refuse(Uncalibrated::OriginDisagrees);
            };
            let inside = found.iter().all(|client| {
                client
                    .bounds
                    .is_some_and(|bounds| holds_within_tolerance(scaled, bounds))
            });
            if !inside {
                return refuse(Uncalibrated::OriginDisagrees);
            }
            (0, 0)
        }
        Space::Window => {
            let (NativeCorrelation::UniqueBijection(_), [client]) = (correlation, found.as_slice())
            else {
                return refuse(Uncalibrated::NoUniqueClient);
            };
            let Some(visible) = visible_of(client) else {
                return refuse(Uncalibrated::NoNativeEvidence);
            };
            (visible.x, visible.y)
        }
    };
    Transform::Calibrated(Calibration {
        epoch: SurfaceEpoch {
            generation: input.generation,
            frame,
            client: unique,
        },
        scale,
        origin,
        space: input.space,
    })
}

#[cfg(test)]
#[path = "transform_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "transform_proof_tests.rs"]
mod proof_tests;
