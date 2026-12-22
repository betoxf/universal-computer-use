use agent_desktop_core::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, DragParams, InputOps,
    InteractionLease, InteractionPolicy, MouseEvent, OperationReport,
};

use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{Intent, Refusal, Route, route_for};
use crate::system::display::session_services::Facts;

const VIRTUAL_POINTER_PROBE_MS: u64 = 1_000;

fn wayland_pointer_session() -> bool {
    matches!(
        route_for(
            &SessionCapabilities::current(),
            &Facts::UNREAD,
            Intent::Pointer
        ),
        Route::Unavailable(Refusal::WaylandSession)
    )
}

pub struct LinuxAdapter {
    bus: SharedBus,
}

impl LinuxAdapter {
    pub fn new() -> Self {
        Self {
            bus: SharedBus::default(),
        }
    }

    pub(crate) fn bus(&self) -> &SharedBus {
        &self.bus
    }
}

impl Drop for LinuxAdapter {
    /// The accessibility connection closes when the adapter drops, so the
    /// settle for the last X11 key is paid first, while the client is still on
    /// the bus. An adapter that leaves while another adapter still holds an
    /// announced connection removes no listener, so it waits for nothing and
    /// leaves that settle to the last one.
    fn drop(&mut self) {
        self.bus.release_announcement();
    }
}

impl Default for LinuxAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl InputOps for LinuxAdapter {
    fn physical_pointer_refusal(&self) -> Option<AdapterError> {
        if !wayland_pointer_session() {
            return None;
        }
        let Ok(probe) = Deadline::detached_after(VIRTUAL_POINTER_PROBE_MS) else {
            return Some(crate::input::wayland::edge_send::pointer_refusal(
                "physical pointer input",
            ));
        };
        match crate::system::display::session_route::input_route(
            &SessionCapabilities::current(),
            crate::system::display::session_route::Intent::Pointer,
            probe,
        ) {
            Ok(
                crate::system::display::session_route::Route::VirtualDevices
                | crate::system::display::session_route::Route::PortalEis,
            ) => None,
            Err(error) => Some(error),
            Ok(_) => Some(crate::input::wayland::edge_send::pointer_refusal(
                "physical pointer input",
            )),
        }
    }

    fn guards_front(&self) -> bool {
        true
    }

    /// X11 and Wayland inject modifier edges into the session keyboard.
    fn targeted_press_shares_session_keyboard(&self) -> bool {
        true
    }

    fn keyboard_needs_window_activation(&self) -> bool {
        !wayland_pointer_session()
    }

    fn mouse_event(
        &self,
        event: MouseEvent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::deliver::mouse_event(&SessionCapabilities::current(), &event, lease)
    }

    fn mouse_click_for_window(
        &self,
        window_id: &str,
        event: MouseEvent,
        policy: InteractionPolicy,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::actions::window_click::click_window(
            (self.bus(), &SessionCapabilities::current()),
            window_id,
            &event,
            policy,
            lease,
        )
    }

    fn drag(
        &self,
        params: DragParams,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::deliver::drag(&SessionCapabilities::current(), &params, lease)
    }

    fn get_clipboard_content(
        &self,
        format: ClipboardFormat,
        deadline: Deadline,
    ) -> Result<Option<ClipboardContent>, AdapterError> {
        crate::input::clipboard::set_clear::get_clipboard(
            &SessionCapabilities::current(),
            format,
            deadline,
        )
    }

    fn set_clipboard_content(
        &self,
        content: &ClipboardContent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::set_clear::set_clipboard(
            &SessionCapabilities::current(),
            content,
            lease,
        )?;
        Ok(OperationReport::clipboard_written("clipboard-set", false))
    }

    fn clear_clipboard(&self, lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::set_clear::clear_clipboard(
            &SessionCapabilities::current(),
            lease,
        )?;
        Ok(OperationReport::clipboard_written("clipboard-clear", false))
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "adapter_contract_tests.rs"]
mod contract_tests;
