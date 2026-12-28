use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, HitTestResult, NativeHandle, Point};

use super::hit_test::hit_cover::{cover_name, override_name};
use super::hit_test::hit_descent::{
    Described, NodeSource, Probe, descend, locate, require_unambiguous_branch,
};
use super::hit_test::hit_occlusion::{Occlusion, occlusion};
use super::hit_test::hit_verdict::{
    Landing, Standing, Verdict, decide, needs_landing, require_self_hit,
};
use super::live_read::pointer_refusal::native_surface_refusal;
use super::placement::calibrate::{calibrate, calibrate_by_screen, window_point};
use super::placement::extents::{admits, aimable, pixel};
use super::placement::transform::{Quarter, SurfaceEpoch};
use super::properties::toolkit_trust::{
    reports_global_position, stops_above_target, trusts_descent, trusts_same_window_landing,
};
use super::{AtspiElement, Extents, atspi_element};
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::stacking::types::StackingSnapshot;
use crate::system::x11::{FrameFacts, X11Client};
use crate::tree::properties::toolkit_id::ToolkitId;
use crate::tree::resolve::resolve_errors::stopped_aware_timeout;

pub(super) mod hit_cover;
pub(crate) mod hit_descent;
pub(crate) mod hit_occlusion;
pub(crate) mod hit_verdict;
mod live_world;

/// What the target's window and the target say about where they are.
#[derive(Debug, Clone)]
pub(crate) struct Facts {
    pub(crate) screen: Extents,
    pub(crate) window: Extents,
    pub(crate) frame: FrameFacts,
    pub(crate) minimized: bool,
    pub(crate) toolkit: ToolkitId,
}

/// The target's X11 client and the stacking order around it.
#[derive(Debug, Clone)]
pub(crate) struct Windowing {
    pub(crate) client: u32,
    pub(crate) snapshot: StackingSnapshot,
    pub(crate) clients: Vec<X11Client>,
    /// Popup WINDOW coordinates can start inside the owning frame. Keep that
    /// translation separate from the physical X11 rectangles used for covers.
    pub(crate) coordinate_origin: Option<(i32, i32)>,
    /// L41-25: a proved popup descends from its own accessible subtree.
    pub(crate) descent_root: Option<AtspiElement>,
    /// The scale from the toolkit's coordinates to X pixels, or `None` when
    /// none was proved.
    pub(crate) scale: Option<Quarter>,
    /// The window is an XWayland client: native compositor windows that may
    /// cover it are absent from the X stacking order.
    pub(crate) xwayland: bool,
}

/// Everything a hit test reads. The bus implements it; a test substitutes
/// in-memory nodes and records the calls.
pub(crate) trait HitWorld {
    fn nodes(&mut self) -> &mut impl NodeSource;
    /// The target's extents in both coordinate types and its window's facts,
    /// or `None` when any of them cannot be read.
    fn facts(
        &mut self,
        target: &AtspiElement,
        frame: &AtspiElement,
    ) -> Result<Option<Facts>, AdapterError>;
    /// The X11 client of the window and the stacking order, or `None` when the
    /// session is not X11, no manager answers, the window maps to no single
    /// client, or the read ran out of time.
    fn windowing(&mut self, frame: &FrameFacts) -> Option<Windowing>;
}

fn pre_guard(facts: &Facts, screen: Extents, point: (i32, i32)) -> bool {
    if reports_global_position(&facts.toolkit) {
        admits(screen, point)
    } else {
        aimable(facts.window)
    }
}

fn intercepted_by_lander(
    lander: Option<Described>,
    origin: (i32, i32),
    scale: Quarter,
) -> HitTestResult {
    let lander = lander.unwrap_or_default();
    HitTestResult::InterceptedBy {
        role: lander.role,
        name: lander.name,
        bounds: lander
            .window_extents
            .and_then(|extents| scale.scale_rect(extents)?.offset(origin))
            .map(Into::into),
    }
}

fn timed_out_or_unknown(deadline: Deadline) -> Result<HitTestResult, AdapterError> {
    if deadline.is_expired() {
        Err(deadline.timeout_error())
    } else {
        Ok(HitTestResult::Unknown)
    }
}

/// The hit test over `world`: both legs and the table. Unavailable windowing
/// is `Unknown`; unproven sibling separation refuses physical delivery.
pub(crate) fn hit_test_via<W: HitWorld>(
    world: &mut W,
    target: &AtspiElement,
    frame: &AtspiElement,
    point: (i32, i32),
    deadline: Deadline,
) -> Result<HitTestResult, AdapterError> {
    let Some(facts) = world.facts(target, frame)? else {
        return timed_out_or_unknown(deadline);
    };
    if facts.minimized {
        return Ok(HitTestResult::Unknown);
    }
    let Some(windowing) = world.windowing(&facts.frame) else {
        return timed_out_or_unknown(deadline);
    };
    let Some(own) = windowing
        .snapshot
        .stack
        .iter()
        .find(|window| window.id == windowing.client)
    else {
        return Ok(HitTestResult::Unknown);
    };
    if own.flags.hidden || !own.flags.mapped {
        return Ok(HitTestResult::Unknown);
    }
    let Some(scale) = windowing.scale else {
        return Ok(HitTestResult::Unknown);
    };
    let screen = if reports_global_position(&facts.toolkit) {
        let Some(screen) = scale.scale_rect(facts.screen) else {
            return Ok(HitTestResult::Unknown);
        };
        screen
    } else {
        facts.screen
    };
    if !pre_guard(&facts, screen, point) {
        return Ok(HitTestResult::Unknown);
    }
    let shadow = if reports_global_position(&facts.toolkit) {
        (0, 0, 0, 0)
    } else {
        own.shadow
    };
    let origin = windowing
        .coordinate_origin
        .unwrap_or((own.client.x + shadow.0, own.client.y + shadow.1));
    let Some(window) = scale.scale_rect(facts.window) else {
        return Ok(HitTestResult::Unknown);
    };
    let Some(calibrated) = calibrate(&facts.toolkit, screen, window, Some(origin))
        .or_else(|| calibrate_by_screen(&facts.toolkit, screen, window, own.client))
    else {
        return Ok(HitTestResult::Unknown);
    };
    let Some(window_at) =
        window_point(calibrated.window_origin, point).map(|at| scale.unscale_point(at))
    else {
        return Ok(HitTestResult::Unknown);
    };
    if !admits(calibrated.rect, point) {
        return Ok(HitTestResult::Unknown);
    }
    let stacking = if windowing.xwayland {
        Occlusion::Unknown
    } else {
        occlusion(&windowing.snapshot, windowing.client, point)
    };
    let frame = windowing.descent_root.as_ref().unwrap_or(frame);
    let mut standing = Standing {
        descends: trusts_descent(&facts.toolkit),
        same_window: trusts_same_window_landing(&facts.toolkit),
        shallow: stops_above_target(&facts.toolkit),
    };
    let (landing, lander) = if needs_landing(standing, stacking) {
        let probe = Probe {
            target,
            frame,
            window_point: window_at,
        };
        standing.shallow |= require_unambiguous_branch(world.nodes(), &probe, deadline)?;
        let descent = descend(world.nodes(), frame, window_at, deadline)?;
        let located = locate(world.nodes(), &probe, descent.as_deref(), deadline)?;
        (located.landing, located.lander)
    } else {
        (Landing::NotRead, None)
    };
    let verdict = require_self_hit(
        calibrated.screen_only,
        landing,
        decide(standing, landing, stacking),
    );
    Ok(match verdict {
        Verdict::Reaches => HitTestResult::ReachesTarget,
        Verdict::CoveredBy { window, frame } => {
            let name = cover_name(&windowing.clients, window).or_else(|| {
                override_name(
                    &windowing.snapshot.override_redirect_names,
                    &windowing.clients,
                    window,
                )
            });
            HitTestResult::InterceptedBy {
                role: Some("window".to_owned()),
                name,
                bounds: Some(frame.into()),
            }
        }
        Verdict::SameWindowLander => intercepted_by_lander(lander, calibrated.window_origin, scale),
        Verdict::Unknown => HitTestResult::Unknown,
    })
}

/// Whether the point reaches the target, is intercepted, or cannot be told.
pub(crate) fn hit_test(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    point: Point,
    deadline: Deadline,
) -> Result<HitTestResult, AdapterError> {
    let target = atspi_element(handle)?;
    pointer_hit_test_in(bus, caps, target, point, None, deadline)
}

/// The hit test of a point that was already aimed through the transform of
/// epoch `aimed`: a window that changed since then is not the one aimed at,
/// so the answer is `Unknown`.
pub(crate) fn pointer_hit_test_in(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    target: &AtspiElement,
    point: Point,
    aimed: Option<SurfaceEpoch>,
    deadline: Deadline,
) -> Result<HitTestResult, AdapterError> {
    let (Some(frame), Some(pixel)) = (target.frame(), pixel(point.x, point.y)) else {
        return Ok(HitTestResult::Unknown);
    };
    if deadline.is_expired() {
        return Err(deadline.timeout_error());
    }
    if caps.wayland_desktop() {
        let placed = crate::tree::live_read::live_offscreen::placement(bus, caps, target, deadline);
        if let Some(refusal) = native_surface_refusal(&placed) {
            return Err(refusal);
        }
    }
    let connection = bus.get(deadline)?.inner().clone();
    let mut world = live_world::LiveWorld::new(&connection, bus, caps.clone(), aimed, deadline);
    hit_test_via(&mut world, target, frame, pixel, deadline)
        .map_err(|error| stopped_aware_timeout(error, frame.pid()))
}

#[cfg(test)]
#[path = "hit_test_tests.rs"]
pub(crate) mod tests;
