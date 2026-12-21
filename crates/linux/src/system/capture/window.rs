use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, DisplayInfo, ErrorCode, ImageBuffer, WindowInfo};

use super::png_encode::encode_png;
use super::window_obstruction::{Cover, cover};
use super::window_plan::{
    Geometry, Route, changed, covered, geometry_of, grab_failure, needs_instance, plan_of,
    route_of, scale_of, settled_grab, stopped,
};
use super::window_proof::{CoverAfter, Sight, Verdict, judge_after};
use super::window_xid::{read_window, xid_or_error};
use crate::system::SharedBus;
use crate::system::display::list_displays_in;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::proc_stat;
use crate::system::window::surface_state::{Owner, SurfaceState};
use crate::system::x11::DisplayReader;
use crate::system::x11::capture::grab::DisplayGrabber;
use crate::system::x11::stacking::types::StackingSource;
use crate::tree::Extents;

/// The display, the window manager and the accessibility bus one capture
/// reads, all concrete: a test runs against a real X server and bus.
pub(crate) struct Capturer<'a> {
    pub(crate) grabber: DisplayGrabber<'a>,
    pub(crate) reader: DisplayReader<'a>,
    bus: &'a SharedBus,
    caps: &'a Arc<SessionCapabilities>,
}

impl<'a> Capturer<'a> {
    pub(crate) fn caps(&self) -> &SessionCapabilities {
        self.caps
    }

    pub(crate) fn new(caps: &'a Arc<SessionCapabilities>, bus: &'a SharedBus) -> Self {
        Self {
            grabber: DisplayGrabber::new(caps),
            reader: DisplayReader::new(caps),
            bus,
            caps,
        }
    }

    pub(crate) fn displays(&self, deadline: Deadline) -> Result<Vec<DisplayInfo>, AdapterError> {
        list_displays_in(self.caps, deadline)
    }

    fn window(
        &self,
        window: &WindowInfo,
        deadline: Deadline,
    ) -> Result<(WindowInfo, SurfaceState), AdapterError> {
        read_window(self.bus, self.caps, window, deadline)
    }
}

type Seen = Sight<(Extents, (i16, i16), Option<Extents>), Option<u32>>;

fn sight_of(owner: Owner, client: u32, geometry: &Geometry) -> Seen {
    Sight {
        owner,
        client,
        placement: (geometry.client, geometry.inset, geometry.frame),
        frame: geometry.frame_id,
    }
}

fn survey(
    cx: &Capturer,
    xid: u32,
    compositing: bool,
    deadline: Deadline,
) -> Result<Geometry, AdapterError> {
    let client = cx
        .grabber
        .describe(xid, deadline)
        .map_err(|error| grab_failure(error, deadline))?;
    let frame = match client.parent {
        Some(parent) => Some((
            parent,
            cx.grabber
                .describe(parent, deadline)
                .map_err(|error| grab_failure(error, deadline))?,
        )),
        None => None,
    };
    geometry_of(
        &client,
        frame.as_ref().map(|(id, described)| (*id, described)),
        compositing,
    )
}

fn clear(cx: &Capturer, xid: u32, rect: Extents, compositing: bool, deadline: Deadline) -> bool {
    compositing || cover(&cx.reader.read_within(xid, deadline), xid, rect) == Cover::Clear
}

struct Captured {
    xid: u32,
    compositing: bool,
    before: Seen,
}

fn recheck(
    cx: &Capturer,
    window: &WindowInfo,
    first: &Captured,
    plain_over: Option<Extents>,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    deadline.ensure_remaining()?;
    let (_, state) = cx.window(window, deadline)?;
    let owner = state.owner.clone();
    let xid = xid_or_error(state.correlation)?;
    if xid != first.xid {
        return Err(changed());
    }
    let geometry = match survey(cx, xid, first.compositing, deadline) {
        Ok(after) => after,
        Err(error) if error.code == ErrorCode::InvalidArgs => return Err(changed()),
        Err(error) => return Err(error),
    };
    let cover = match plain_over {
        Some(rect) if clear(cx, xid, rect, first.compositing, deadline) => CoverAfter::Clear,
        Some(_) => CoverAfter::Covered,
        None => CoverAfter::NotChecked,
    };
    match judge_after(&first.before, &sight_of(owner, xid, &geometry), cover) {
        Verdict::Image => Ok(()),
        Verdict::Changed => Err(changed()),
        Verdict::Covered => Err(covered()),
    }
}

/// Captures one window's own drawable. The window is resolved strictly and
/// mapped to its X11 id before the grab and both are proven again after it, so
/// the pixels belong to the window that was asked for. `strict_unit` refuses a
/// window whose drawables match no reported bounds.
pub(crate) fn capture(
    cx: &Capturer,
    window: &WindowInfo,
    strict_unit: bool,
    deadline: Deadline,
) -> Result<ImageBuffer, AdapterError> {
    needs_instance(window)?;
    deadline.ensure_remaining()?;
    if proc_stat::is_stopped(window.pid.get()) {
        return Err(stopped(window));
    }
    let (resolved, state) = cx.window(window, deadline)?;
    let owner = state.owner.clone();
    let xid = match xid_or_error(state.correlation) {
        Err(_) if proc_stat::is_stopped(window.pid.get()) => return Err(stopped(window)),
        outcome => outcome?,
    };
    deadline.ensure_remaining()?;
    let compositing = cx
        .grabber
        .compositing(deadline)
        .map_err(|error| grab_failure(error, deadline))?;
    let geometry = survey(cx, xid, compositing, deadline)?;
    let plan = plan_of(&geometry, resolved.bounds, strict_unit, xid)?;
    deadline.ensure_remaining()?;
    let route = route_of(
        compositing,
        cover(&cx.reader.read_within(xid, deadline), xid, plan.rect),
    );
    let raw = match route {
        Route::Plain => cx.grabber.grab(plan.drawable, plan.area, deadline),
        Route::Redirect => cx
            .grabber
            .grab_redirected(plan.drawable, plan.area, deadline),
    };
    deadline.ensure_remaining()?;
    let raw = settled_grab(route, raw, deadline)?;
    let first = Captured {
        xid,
        compositing,
        before: sight_of(owner, xid, &geometry),
    };
    recheck(
        cx,
        window,
        &first,
        (route == Route::Plain).then_some(plan.rect),
        deadline,
    )?;
    let displays = cx.displays(deadline).ok();
    let scale = scale_of(displays.as_deref(), resolved.bounds, plan.rect);
    let (width, height) = (raw.width, raw.height);
    let rgb = super::pixels::to_rgb(&raw.format, &raw.data, raw.width, raw.height, raw.stride)?;
    drop(raw);
    encode_png(&rgb, width, height, scale)
}

#[cfg(test)]
#[path = "window_seam_tests.rs"]
mod seam_tests;
