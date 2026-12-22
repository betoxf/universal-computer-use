//! Pointer delivery on a Wayland session whose compositor advertises
//! `zwlr_virtual_pointer_manager_v1`. `selected` is the one question the
//! route decision asks; the rest plans the gesture as the X11 route does and
//! hands the edges to the delivery driver.

use agent_desktop_core::{
    AdapterError, Deadline, DragParams, InteractionLease, Modifier, MouseEvent, MouseEventKind,
    OperationReport, Point,
};

use super::edge_send::send_pointer;
use super::pointer_gesture::batches_of;
use super::pointer_map::mapping_unavailable;
use super::sink::{PointerTarget, SinkKind};
use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::drag_plan::plan_drag;
use crate::input::mouse::pointer_plan::{plan_click, plan_move};
use crate::input::mouse::pointer_report::with_event_count;
use crate::input::mouse::wheel_plan::plan_wheel;
use crate::input::plan::Plan;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Intent, Route, input_route};
use crate::system::display::wayland_outputs::{OutputLayout, read_path};
use crate::system::process::consent_surface::refuse_consent_surface_at;

/// The sink a physical pointer on this session goes through, from the route
/// decision: the virtual pointer where the compositor advertises it, else the
/// portal input connection when a grant exists and no compositor service
/// carries the input.
pub(crate) fn selected(caps: &SessionCapabilities, deadline: Deadline) -> Option<SinkKind> {
    match input_route(caps, Intent::Pointer, deadline) {
        Ok(Route::VirtualDevices) => Some(SinkKind::VirtualDevices),
        Ok(Route::PortalEis) => Some(SinkKind::PortalEis),
        _ => None,
    }
}

fn layout_of(caps: &SessionCapabilities, deadline: Deadline) -> Result<OutputLayout, AdapterError> {
    let DesktopTransport::Wayland(path) = caps.desktop() else {
        return Err(AdapterError::not_supported("wayland_pointer"));
    };
    read_path(path, deadline)?.ok_or_else(mapping_unavailable)
}

fn send(
    caps: &SessionCapabilities,
    kind: SinkKind,
    points: &[&Point],
    plans: &[Plan],
    modifiers: &[Modifier],
    lease: &InteractionLease,
) -> Result<crate::input::deliver::Delivery, AdapterError> {
    let deadline = lease.deadline();
    refuse_consent_surface_at(caps, points, deadline)?;
    let layout = layout_of(caps, deadline)?;
    let (output, batches) = batches_of(&layout, plans, modifiers)?;
    let sole_output_size = match layout.outputs.as_slice() {
        [only] => u32::try_from(only.width)
            .ok()
            .zip(u32::try_from(only.height).ok()),
        _ => None,
    };
    let target = PointerTarget {
        output,
        sole_output_size,
    };
    send_pointer(
        kind,
        target,
        &batches,
        &mut || refuse_consent_surface_at(caps, points, deadline),
        deadline,
    )
}

pub(crate) fn mouse_event(
    caps: &SessionCapabilities,
    kind: SinkKind,
    event: &MouseEvent,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    let at = event.point.clone();
    let plans = match &event.kind {
        MouseEventKind::Move => vec![plan_move(at)?],
        MouseEventKind::Click { count } => vec![plan_click(
            &Keymap::default(),
            at,
            &event.button,
            *count,
            &[],
        )?],
        MouseEventKind::Wheel { delta_x, delta_y } => {
            plan_wheel(&Keymap::default(), at, *delta_x, *delta_y, &[])?
        }
        MouseEventKind::Down | MouseEventKind::Up => {
            return Err(AdapterError::not_supported("standalone_pointer_edge"));
        }
    };
    let delivery = send(caps, kind, &[&event.point], &plans, &event.modifiers, lease)?;
    Ok(with_event_count(
        OperationReport::pointer_dispatched(event, false),
        &delivery,
    ))
}

pub(crate) fn drag(
    caps: &SessionCapabilities,
    kind: SinkKind,
    params: &DragParams,
    lease: &InteractionLease,
) -> Result<OperationReport, AdapterError> {
    let plan = plan_drag(params, lease.deadline())?;
    let delivery = send(caps, kind, &[&params.from, &params.to], &[plan], &[], lease)?;
    Ok(with_event_count(
        OperationReport::drag_dispatched(params),
        &delivery,
    ))
}
