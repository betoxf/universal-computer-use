use agent_desktop_core::{
    ActionOps, ActionRequest, ActionResult, AdapterError, Deadline, DeliverySemantics, HeadedFocus,
    InteractionLease, NativeHandle,
};

use crate::adapter::LinuxAdapter;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::target::Target;

impl LinuxAdapter {
    fn deliver(
        &self,
        handle: &NativeHandle,
        request: ActionRequest,
        lease: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        let target = crate::tree::atspi_element(handle)
            .ok()
            .map(|element| element.pid());
        let result = match Target::classified(handle) {
            Target::Tray(tray) => crate::system::tray::execute(tray, request, lease),
            target @ (Target::Shell(_) | Target::Element(_)) => {
                self.deliver_to_element(target, handle, request, lease)
            }
        };
        crate::system::interaction::action_clock::mark_outcome(target, &result);
        result
    }
}

impl LinuxAdapter {
    fn deliver_to_element(
        &self,
        target: Target<'_>,
        handle: &NativeHandle,
        request: ActionRequest,
        lease: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        let caps = SessionCapabilities::current();
        let shell_outcome = match target {
            Target::Shell(element) => {
                crate::system::shell::open::deliver(self.bus(), element, &request, lease)
            }
            Target::Tray(_) | Target::Element(_) => None,
        };
        match shell_outcome {
            Some(result) => result,
            None => crate::tree::menu::menu_resolve::require_mapped_popup(
                self.bus(),
                &caps,
                handle,
                lease.deadline(),
            )
            .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))
            .and_then(|()| {
                crate::actions::execute_action(self.bus(), &caps, handle, request, lease)
            }),
        }
    }
}

fn session_headed_focus(request: &ActionRequest) -> Result<Option<HeadedFocus>, AdapterError> {
    headed_focus_on(
        &SessionCapabilities::current(),
        request,
        crate::input::held_scope::require_recordable,
    )
}

impl ActionOps for LinuxAdapter {
    fn headed_focus_for_ref(
        &self,
        _entry: &agent_desktop_core::RefEntry,
        request: &ActionRequest,
        _deadline: Deadline,
    ) -> Result<Option<HeadedFocus>, AdapterError> {
        session_headed_focus(request)
    }

    fn headed_focus(
        &self,
        _handle: &NativeHandle,
        request: &ActionRequest,
        _deadline: Deadline,
    ) -> Result<Option<HeadedFocus>, AdapterError> {
        session_headed_focus(request)
    }

    fn foreground_effect(
        &self,
        handle: &NativeHandle,
        request: &ActionRequest,
        deadline: Deadline,
    ) -> Result<Option<agent_desktop_core::DeclaredEffect>, AdapterError> {
        crate::actions::focus::foreground_effect(
            self.bus(),
            &SessionCapabilities::current(),
            handle,
            request,
            deadline,
        )
    }

    fn scroll_ref_into_view(
        &self,
        entry: &agent_desktop_core::RefEntry,
        handle: &NativeHandle,
        _policy: agent_desktop_core::InteractionPolicy,
        lease: &InteractionLease,
    ) -> Result<Option<NativeHandle>, AdapterError> {
        crate::actions::scroll::scroll_ref::scroll(
            (self.bus(), &SessionCapabilities::current()),
            entry,
            handle,
            lease,
        )
    }

    fn execute_action(
        &self,
        handle: &NativeHandle,
        request: ActionRequest,
        lease: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        let _reads = crate::system::window::surface_share::SurfaceScope::open();
        self.deliver(handle, request, lease)
    }

    fn refuse_before_scroll(
        &self,
        handle: &NativeHandle,
        request: &ActionRequest,
        lease: &InteractionLease,
    ) -> Result<(), AdapterError> {
        crate::actions::refuse_before_scroll(
            self.bus(),
            &SessionCapabilities::current(),
            handle,
            request,
            lease,
        )
    }

    fn scroll_into_view(
        &self,
        handle: &NativeHandle,
        _policy: agent_desktop_core::InteractionPolicy,
        lease: &InteractionLease,
    ) -> Result<(), AdapterError> {
        crate::actions::before_pointer(crate::actions::scroll_into_view(
            self.bus(),
            &SessionCapabilities::current(),
            handle,
            lease,
        ))
    }
}

/// A Wayland session lets no client activate a window, so a headed action
/// there focuses nothing and reaches the element through its own route.
/// What a headed action focuses before it is delivered. Core activates the
/// window right after this answer, so a headed key action on X11 whose held
/// input could not be recorded is refused here, before that activation.
pub(crate) fn headed_focus_on(
    session: &SessionCapabilities,
    request: &ActionRequest,
    recordable: impl FnOnce(Option<&str>) -> Result<(), AdapterError>,
) -> Result<Option<HeadedFocus>, AdapterError> {
    let focus = request.headed_focus();
    match session.desktop() {
        DesktopTransport::Wayland(_) => Ok(None),
        DesktopTransport::X11Native(display) if focus.is_some() && sends_keys(&request.action) => {
            recordable(Some(display.as_str()))?;
            Ok(focus)
        }
        _ => Ok(focus),
    }
}

fn sends_keys(action: &agent_desktop_core::Action) -> bool {
    match action {
        agent_desktop_core::Action::TypeText(text) => !text.is_empty(),
        agent_desktop_core::Action::PressKey(_) => true,
        _ => false,
    }
}

#[cfg(test)]
#[path = "headed_focus_tests.rs"]
mod headed_focus_tests;
