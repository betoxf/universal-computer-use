use agent_desktop_core::{
    ActionStep, AdapterError, Deadline, DeliverySemantics, Direction, ErrorCode, InteractionLease,
    InteractionPolicy, MouseButton, MouseEvent, MouseEventKind, NativeHandle, Point, Rect,
    StepMechanism, validate_mouse_click_count,
};
use serde_json::json;

use crate::input::deliver::{
    Decision, Gesture as DeliveryGesture, Request, Scope, decide_route, ensure_budget,
    ensure_headed_click_policy,
};
use crate::input::keyboard::keymap::Keymap;
use crate::input::mouse::gesture::Gesture;
use crate::input::physical::burst_gate::{BurstGate, split_at_move};
use crate::input::physical::target_world::LiveWorld;
use crate::input::wayland::sink::SinkKind;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{Intent, Refusal, Route, input_route};
use crate::tree::{AtspiElement, atspi_element};

fn is_wayland_pointer(route: &Route) -> bool {
    matches!(
        route,
        Route::Unavailable(Refusal::WaylandSession)
            | Route::VirtualDevices
            | Route::PortalEis
            | Route::MutterRemoteDesktop
    )
}

pub(crate) struct ClickSpec {
    pub(crate) button: MouseButton,
    pub(crate) count: u32,
    pub(crate) verified: Option<Point>,
}

impl ClickSpec {
    pub(crate) fn left(count: u32, verified: Option<Point>) -> Self {
        Self {
            button: MouseButton::Left,
            count,
            verified,
        }
    }
}

pub(crate) fn click_step() -> ActionStep {
    ActionStep::succeeded("XTEST.click")
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(false)
}

pub(crate) fn scroll_step() -> ActionStep {
    ActionStep::succeeded("XTEST.scroll")
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(false)
}

pub(crate) fn click_steps(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    spec: ClickSpec,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Vec<ActionStep>, AdapterError> {
    ensure_headed_click_policy(policy)?;
    ensure_budget(deadline)?;
    if is_wayland_pointer(&world.route(Intent::Pointer, deadline)?) {
        return Err(world.surface_refusal(element, "click", deadline));
    }
    let _scope = crate::system::window::surface_share::SurfaceScope::open();
    let at = aim_point(world, element, spec.verified.as_ref(), deadline)?;
    let map = Keymap::default();
    validate_mouse_click_count(spec.count)?;
    let plans = vec![world.plan_click(&map, at.clone(), &spec.button, spec.count)?];
    send_bursts(world, element, &at, Gesture::clicks(plans), deadline)?;
    Ok(vec![click_step()])
}

/// Wheel deltas for a scroll request. A positive vertical delta is a wheel
/// turn away from the user, which moves the content down; a positive
/// horizontal delta moves the content to the right.
pub(crate) fn wheel_deltas(direction: &Direction, amount: u32) -> (f64, f64) {
    let notches = f64::from(amount);
    match direction {
        Direction::Up => (0.0, notches),
        Direction::Down => (0.0, -notches),
        Direction::Left => (-notches, 0.0),
        Direction::Right => (notches, 0.0),
    }
}

/// Proves the receiver at the fixed wheel position before every burst.
pub(crate) fn scroll_steps(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    deltas: (f64, f64),
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Vec<ActionStep>, AdapterError> {
    ensure_headed_click_policy(policy)?;
    ensure_budget(deadline)?;
    if is_wayland_pointer(&world.route(Intent::Pointer, deadline)?) {
        return Err(world.surface_refusal(element, "scroll", deadline));
    }
    let _scope = crate::system::window::surface_share::SurfaceScope::open();
    let at = aim_point(world, element, None, deadline)?;
    let map = Keymap::default();
    let plans =
        crate::input::mouse::wheel_plan::plan_wheel(&map, at.clone(), deltas.0, deltas.1, &[])?;
    send_bursts(world, element, &at, Gesture::unbounded(plans), deadline)?;
    Ok(vec![scroll_step()])
}

pub(crate) fn send_bursts(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    at: &Point,
    gesture: Gesture,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let Gesture {
        plans,
        press_budget,
    } = gesture;
    let plans = split_at_move(plans);
    let mut gate = BurstGate::new(&plans, press_budget);
    let certified = crate::system::window::surface_share::aimed_epoch();
    let delivery = world.send_plans(
        plans,
        &mut || {
            gate.admit(deadline, |check, index| {
                if index > 0 {
                    crate::system::window::surface_share::forget_shared();
                }
                crate::system::window::surface_share::pin_aimed(certified);
                world.validate_pointer(element, at, check)
            })
        },
        deadline,
    )?;
    crate::input::held_sweep::keep_reported(&delivery);
    Ok(())
}

pub(crate) fn confirm_receiver(
    bus: &SharedBus,
    handle: &NativeHandle,
    point: &Point,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let caps = SessionCapabilities::current();
    if matches!(
        crate::system::target::Target::of(handle),
        crate::system::target::Target::Tray(_)
    ) || input_route(&caps, Intent::Pointer, deadline)
        .is_ok_and(|route| is_wayland_pointer(&route))
    {
        return Ok(());
    }
    let element = atspi_element(handle)?;
    super::target_world::validate_pointer_receiver(&caps, bus, element, point, deadline)
}

pub(crate) fn aim_point(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    verified: Option<&Point>,
    deadline: Deadline,
) -> Result<Point, AdapterError> {
    let bounds = match verified {
        Some(_) => None,
        None => world.bounds(element, deadline)?,
    };
    aim_from(verified, bounds)
}

pub(crate) fn aim_from(
    verified: Option<&Point>,
    bounds: Option<Rect>,
) -> Result<Point, AdapterError> {
    let point = match verified {
        Some(point) => point.clone(),
        None => match bounds {
            Some(rect) if rect.width > 0.0 && rect.height > 0.0 => Point {
                x: rect.x + rect.width / 2.0,
                y: rect.y + rect.height / 2.0,
            },
            _ => return Err(geometry_refusal()),
        },
    };
    point.validate()?;
    Ok(point.pixel())
}

fn geometry_refusal() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The pointer position of the target cannot be established, so no event was sent",
    )
    .with_suggestion("Run 'snapshot' to refresh, or use the semantic action instead")
    .with_details(json!({
        "check": "geometry",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn click_shell(
    bus: &SharedBus,
    node: &AtspiElement,
    button: MouseButton,
    policy: InteractionPolicy,
    lease: &InteractionLease,
) -> Result<Point, AdapterError> {
    ensure_headed_click_policy(policy)?;
    let deadline = lease.deadline();
    ensure_budget(deadline)?;
    let extents = crate::system::shell::light::live_extents(bus, node, deadline)?
        .map(Rect::from)
        .ok_or_else(geometry_refusal)?;
    let displays = crate::system::list_displays(deadline)?;
    let point = super::shell_aim::aim(extents, &displays)?.pixel();
    let world = LiveWorld::new(bus, lease);
    let request = Request {
        gesture: DeliveryGesture::ShellClick,
        scope: Scope::Seat,
    };
    let decision = decide_route(world.route(Intent::ShellPointer, deadline), &request);
    let kind = if matches!(decision, Decision::PortalEis) {
        SinkKind::PortalEis
    } else {
        SinkKind::RemoteDesktop
    };
    match decision {
        Decision::Refused(error) => return Err(error),
        Decision::X11 { .. } => {
            click_steps(
                &world,
                node,
                ClickSpec {
                    button,
                    count: 1,
                    verified: Some(point.clone()),
                },
                policy,
                deadline,
            )?;
        }
        Decision::MutterRemoteDesktop | Decision::VirtualDevices | Decision::PortalEis => {
            world.validate_pointer(node, &point, deadline)?;
            let delivery = crate::input::wayland::pointer_send::send(
                kind,
                &MouseEvent {
                    point: point.clone(),
                    button,
                    kind: MouseEventKind::Click { count: 1 },
                    modifiers: Vec::new(),
                },
                &displays,
                &mut || world.validate_pointer(node, &point, deadline),
                deadline,
            )?;
            crate::input::held_sweep::keep_reported(&delivery);
        }
    }
    Ok(point)
}

#[cfg(test)]
#[path = "target_click_tests.rs"]
mod click_tests;

#[cfg(test)]
#[path = "click_window_tests.rs"]
mod window_tests;

#[cfg(test)]
#[path = "target_scroll_tests.rs"]
mod scroll_tests;
