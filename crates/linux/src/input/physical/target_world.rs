use std::sync::Arc;
use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, HitTestResult, InteractionLease,
    MouseButton, Point, Rect,
};
use serde_json::json;

use crate::input::deliver::{Delivery, Gate};
use crate::input::keyboard::keymap::Keymap;
use crate::input::keyboard::keysym_step::KeysymStep;
use crate::input::plan::Plan;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{Intent, Route, input_route};
use crate::tree::AtspiElement;
use crate::tree::placement::transform::{Transform, Uncalibrated};

pub(crate) fn validate_pointer_receiver(
    caps: &Arc<SessionCapabilities>,
    bus: &SharedBus,
    element: &AtspiElement,
    point: &Point,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    let _scope = crate::system::window::surface_share::SurfaceScope::open();
    let point = point.clone().pixel();
    let placed =
        crate::tree::live_read::live_offscreen::pointer_placement(bus, caps, element, deadline);
    crate::input::physical::physical_aim::validate(
        &point,
        &placed,
        element.scroll_container().is_some(),
    )?;
    let aimed = crate::system::window::surface_share::aimed_epoch();
    crate::input::physical::physical_aim::require_aimed_epoch(
        aimed.as_ref(),
        placed.transform.as_ref(),
    )?;
    let on_x11 = matches!(
        input_route(caps, Intent::Pointer, deadline),
        Ok(Route::X11(_))
    );
    let verdict =
        if on_x11 && element.frame().is_none() && crate::system::shell::is_shell_element(element) {
            crate::system::shell::hit::hit_test(bus, element, point.clone(), deadline)?
        } else {
            let aimed = aimed.or_else(|| {
                placed
                    .transform
                    .and_then(|t| t.calibration().map(|c| c.epoch()))
            });
            crate::tree::hit_test::pointer_hit_test_in(
                bus,
                caps,
                element,
                point.clone(),
                aimed,
                deadline,
            )?
        };
    match verdict {
        HitTestResult::ReachesTarget => {
            crate::system::process::consent_surface::refuse_consent_surface_at(caps, &[&point], deadline)
        }
        HitTestResult::InterceptedBy { role, name, bounds } => Err(AdapterError::new(
            ErrorCode::ActionFailed,
            "Another element intercepts the pointer target",
        )
        .with_details(json!({
            "check": "receives_events",
            "interceptor": { "role": role, "name": name, "bounds": bounds },
            "physical_delivery_started": false,
        }))
        .with_suggestion("Reveal the target and refresh the snapshot before retrying")
        .with_disposition(DeliverySemantics::not_delivered())),
        hit => Err(
            AdapterError::new(ErrorCode::ActionFailed, "Pointer delivery is unproven")
                .with_details(json!({
                    "kind": "pointer_hit_unproven",
                    "hit_test": hit,
                    "physical_delivery_started": false,
                }))
                .with_suggestion("A pointer click on this element cannot be confirmed, and retrying does not change that. Use an action the element advertises (see available_actions in a fresh snapshot), or report the limitation to the user")
                .with_disposition(DeliverySemantics::not_delivered()),
        ),
    }
}

#[cfg(test)]
type CheckHook<'a> = (&'a dyn Fn(u32), std::cell::Cell<u32>);

#[cfg(test)]
type ConsentHook<'a> = &'a dyn Fn() -> Result<(), AdapterError>;

pub(crate) struct LiveWorld<'a> {
    bus: &'a SharedBus,
    lease: &'a InteractionLease,
    caps: Arc<SessionCapabilities>,
    #[cfg(test)]
    before_check: Option<CheckHook<'a>>,
    #[cfg(test)]
    consent: Option<ConsentHook<'a>>,
    #[cfg(test)]
    receiver_proven: bool,
    #[cfg(test)]
    unrecordable: bool,
}

impl<'a> LiveWorld<'a> {
    pub(crate) fn new(bus: &'a SharedBus, lease: &'a InteractionLease) -> Self {
        Self::with_caps(bus, lease, SessionCapabilities::current())
    }

    pub(crate) fn with_caps(
        bus: &'a SharedBus,
        lease: &'a InteractionLease,
        caps: Arc<SessionCapabilities>,
    ) -> Self {
        Self {
            bus,
            lease,
            caps,
            #[cfg(test)]
            before_check: None,
            #[cfg(test)]
            consent: None,
            #[cfg(test)]
            receiver_proven: false,
            #[cfg(test)]
            unrecordable: false,
        }
    }

    /// A world whose pointer receiver is taken as proven, for a leg on an X
    /// server with no accessibility bus to read it from.
    #[cfg(test)]
    pub(crate) fn receiver_proven(mut self) -> Self {
        self.receiver_proven = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn unrecordable(mut self) -> Self {
        self.unrecordable = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn before_each_check(mut self, hook: &'a dyn Fn(u32)) -> Self {
        self.before_check = Some((hook, std::cell::Cell::new(0)));
        self
    }

    /// A world whose consent answer is the caller's, for a test that flips it
    /// between the preflight and a pressing batch.
    #[cfg(test)]
    pub(crate) fn consent_verdict(mut self, hook: ConsentHook<'a>) -> Self {
        self.consent = Some(hook);
        self
    }
}

impl LiveWorld<'_> {
    pub(crate) fn bus(&self) -> &SharedBus {
        self.bus
    }

    pub(crate) fn caps(&self) -> &Arc<SessionCapabilities> {
        &self.caps
    }

    pub(crate) fn route(&self, intent: Intent, deadline: Deadline) -> Result<Route, AdapterError> {
        input_route(&self.caps, intent, deadline)
    }

    pub(crate) fn held_input_recordable(&self, route: &Route) -> Result<(), AdapterError> {
        #[cfg(test)]
        if self.unrecordable {
            return Err(crate::input::held_scope::unrecorded(
                "a test session with no runtime directory",
            ));
        }
        let display = match route {
            Route::X11(display) => Some(display.as_str()),
            _ => None,
        };
        crate::input::held_scope::require_recordable(display)
    }

    /// `Ok(false)` when the toolkit rejected the focus request.
    pub(crate) fn focus_target(
        &self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        crate::input::physical::keyboard_focus::grab(self.bus, element, deadline)
    }

    pub(crate) fn target_focused(
        &self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        crate::input::physical::keyboard_focus::read(self.bus, element, deadline)
    }

    pub(crate) fn pointer_can_focus(
        &self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        crate::input::physical::keyboard_focus::is_editable(self.bus, element, deadline)
    }

    pub(crate) fn keymap(&self, deadline: Deadline) -> Result<Keymap, AdapterError> {
        match self.route(Intent::Keyboard, deadline)? {
            Route::X11(display) => crate::input::x11::session::live_keymap(&display, self.lease),
            _ => Err(crate::input::wayland::edge_send::pointer_refusal("keymap")),
        }
    }

    pub(crate) fn frame_active(
        &self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<Option<bool>, AdapterError> {
        let Some(frame) = element.frame() else {
            return Ok(None);
        };
        crate::input::physical::frame_active::frame_active(self.bus, frame, deadline)
    }

    pub(crate) fn bounds(
        &self,
        element: &AtspiElement,
        deadline: Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        let handle = element.clone().into_native_handle();
        crate::tree::get_element_bounds(self.bus, &self.caps, &handle, deadline)
    }

    pub(crate) fn validate_pointer(
        &self,
        element: &AtspiElement,
        point: &Point,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        #[cfg(test)]
        if let Some((hook, checks)) = &self.before_check {
            let seen = checks.get();
            checks.set(seen + 1);
            hook(seen);
        }
        #[cfg(test)]
        if self.receiver_proven {
            return Ok(());
        }
        validate_pointer_receiver(&self.caps, self.bus, element, point, deadline)
    }

    pub(crate) fn confirm_keyboard_recipient(
        &self,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        #[cfg(test)]
        if let Some(hook) = self.consent {
            return hook();
        }
        crate::system::process::consent_surface::refuse_focused_consent_surface(
            &self.caps, deadline,
        )
    }

    pub(crate) fn send_plans(
        &self,
        plans: Vec<Plan>,
        gate: Gate<'_>,
        _deadline: Deadline,
    ) -> Result<Delivery, AdapterError> {
        crate::input::deliver::send_plans(&self.caps, plans, gate, self.lease)
    }

    pub(crate) fn send_keysyms(
        &self,
        chunks: &[Vec<KeysymStep>],
        gate: Gate<'_>,
        deadline: Deadline,
    ) -> Result<Delivery, AdapterError> {
        crate::input::deliver::send_keysyms(&self.caps, chunks, gate, deadline)
    }

    pub(crate) fn plan_click(
        &self,
        map: &Keymap,
        at: Point,
        button: &MouseButton,
        count: u32,
    ) -> Result<Plan, AdapterError> {
        crate::input::mouse::pointer_plan::plan_click(map, at, button, count, &[])
    }

    pub(crate) fn surface_refusal(
        &self,
        element: &AtspiElement,
        what: &'static str,
        deadline: Deadline,
    ) -> AdapterError {
        if !matches!(
            input_route(&self.caps, Intent::Pointer, deadline),
            Ok(Route::VirtualDevices | Route::PortalEis)
        ) {
            return crate::input::wayland::edge_send::pointer_refusal(what);
        }
        let placed = crate::tree::live_read::live_offscreen::placement(
            self.bus, &self.caps, element, deadline,
        );
        let reason = match placed.transform {
            Some(Transform::Uncalibrated(reason)) => reason,
            _ => Uncalibrated::NoNativeEvidence,
        };
        crate::input::wayland::pointer_map::uncalibrated_surface(what, reason)
    }

    pub(crate) fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
