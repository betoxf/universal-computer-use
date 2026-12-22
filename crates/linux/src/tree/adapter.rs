use agent_desktop_core::{
    AccessibilityNode, AdapterError, AppInventory, Deadline, EffectWitness, ElementState,
    HitTestResult, LiveElement, NativeHandle, ObservationOps, ObservationRequest, ObservationRoot,
    ObservedTree, Point, ProcessIdentity, Rect, RefEntry, SnapshotSurface, SurfaceInfo,
    TreeOptions, WindowFilter, WindowInfo,
};

use crate::LinuxAdapter;

use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::target::Target;
use crate::tree::{get_element_bounds, get_live_element, get_live_state, hit_test};

fn caps() -> std::sync::Arc<SessionCapabilities> {
    SessionCapabilities::current()
}

impl ObservationOps for LinuxAdapter {
    fn session_surface(&self, deadline: agent_desktop_core::Deadline) -> Option<serde_json::Value> {
        let caps = caps();
        let facts = if caps.wayland_desktop() {
            caps.facts(deadline)
        } else {
            crate::system::display::session_services::Facts::UNREAD
        };
        let x11_answers = crate::system::display::session_status::x11_answers(&caps, deadline);
        let extension = caps.extension(deadline);
        let surface =
            crate::system::display::session_status::surface(&caps, &facts, x11_answers, extension);
        Some(crate::system::shell::with_support(self.bus(), surface))
    }

    fn is_nonspatial_target(&self, handle: &NativeHandle) -> bool {
        matches!(Target::of(handle), Target::Tray(_))
    }

    fn observe_tree(
        &self,
        root: ObservationRoot<'_>,
        request: &ObservationRequest,
    ) -> Result<ObservedTree, AdapterError> {
        if let ObservationRoot::Element { handle, .. } = &root
            && let Target::Tray(target) = Target::of(handle)
        {
            return crate::system::tray::observe(target, root, request.deadline);
        }
        crate::tree::observe_tree(self.bus(), &caps(), root, request)
    }

    fn resolve_element_strict(
        &self,
        entry: &RefEntry,
        deadline: Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        crate::tree::resolve_element_strict(self.bus(), entry, deadline)
    }

    fn validate_saved_ref_context(
        &self,
        entry: &RefEntry,
        observed_token: Option<&str>,
    ) -> Result<(), AdapterError> {
        crate::tree::menu::menu_resolve::validate_observed_context(entry, observed_token)
    }

    fn may_retain_element_tokens(&self) -> bool {
        true
    }

    fn resolve_locator_anchor(
        &self,
        entry: &RefEntry,
        base: Option<&NativeHandle>,
        deadline: Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        crate::tree::resolve_locator_anchor(self.bus(), entry, base, deadline)
    }

    fn surface_window(
        &self,
        app: &agent_desktop_core::AppInfo,
        surface: SnapshotSurface,
        deadline: Deadline,
    ) -> Result<Option<WindowInfo>, AdapterError> {
        Ok(crate::system::menu::menu_anchor::menu_window(
            self.bus(),
            app,
            surface,
            deadline,
        ))
    }

    fn resolve_shell_surface(
        &self,
        surface: SnapshotSurface,
        deadline: Deadline,
    ) -> Result<WindowInfo, AdapterError> {
        crate::system::shell::resolve_surface(self.bus(), surface, deadline)
    }

    fn get_live_value(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<String>, AdapterError> {
        crate::tree::get_live_value(self.bus(), &caps(), handle, deadline)
    }

    fn read_effect_witness(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<EffectWitness, AdapterError> {
        crate::tree::read_effect_witness(self.bus(), handle, deadline)
    }

    fn get_live_state(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<ElementState>, AdapterError> {
        match Target::of(handle) {
            Target::Tray(target) => crate::system::tray::live_element(target, deadline)
                .map(|element| Some(element.state)),
            _ => get_live_state(self.bus(), &caps(), handle, deadline),
        }
    }

    fn get_live_element(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<LiveElement, AdapterError> {
        match Target::of(handle) {
            Target::Tray(target) => crate::system::tray::live_element(target, deadline),
            _ => get_live_element(self.bus(), &caps(), handle, deadline),
        }
    }

    fn get_element_bounds(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        match Target::of(handle) {
            Target::Tray(target) => {
                crate::system::tray::live_element(target, deadline).map(|element| element.bounds)
            }
            _ => get_element_bounds(self.bus(), &caps(), handle, deadline),
        }
    }

    fn get_insertion_caret(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        crate::tree::live_read::live_caret::get_insertion_caret(self.bus(), handle, deadline)
    }

    fn observe_pointer(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<agent_desktop_core::PointerObservation, AdapterError> {
        match Target::of(handle) {
            Target::Tray(_) => {
                let bounds = self.get_element_bounds(handle, deadline)?;
                let states = self
                    .get_live_state(handle, deadline)?
                    .map_or_else(Vec::new, |state| state.states);
                Ok(agent_desktop_core::PointerObservation { bounds, states })
            }
            _ => crate::tree::live_read::observe_pointer(self.bus(), &caps(), handle, deadline),
        }
    }

    fn pointer_position_refusal(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Option<AdapterError> {
        match Target::of(handle) {
            Target::Tray(_) => None,
            _ => crate::tree::live_read::pointer_refusal::pointer_position_refusal(
                self.bus(),
                &caps(),
                handle,
                deadline,
            ),
        }
    }

    fn get_text_selection(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<std::ops::Range<usize>>, AdapterError> {
        crate::tree::capabilities::text_selection::read_selection(self.bus(), handle, deadline)
    }

    fn hit_test(
        &self,
        handle: &NativeHandle,
        point: Point,
        deadline: Deadline,
    ) -> Result<HitTestResult, AdapterError> {
        match Target::classified(handle) {
            Target::Tray(target) => crate::system::tray::hit_test(target, point, deadline),
            Target::Shell(element) => {
                crate::system::shell::hit::hit_test(self.bus(), element, point, deadline)
            }
            Target::Element(_) => hit_test(self.bus(), &caps(), handle, point, deadline),
        }
    }

    fn confirm_pointer_receiver(
        &self,
        handle: &NativeHandle,
        point: Point,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        crate::input::physical::target_pointer::confirm_receiver(
            self.bus(),
            handle,
            &point,
            deadline,
        )
    }

    fn list_windows(
        &self,
        filter: &WindowFilter,
        deadline: Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        crate::system::list_windows(self.bus(), &caps(), filter, deadline)
    }

    fn query_app_inventory(
        &self,
        query: agent_desktop_core::AppInventoryQuery<'_>,
        deadline: Deadline,
    ) -> Result<AppInventory, AdapterError> {
        crate::system::context::inventory::query(self.bus(), query, deadline)
    }

    fn list_surfaces(
        &self,
        process: ProcessIdentity,
        deadline: Deadline,
    ) -> Result<Vec<SurfaceInfo>, AdapterError> {
        crate::system::list_surfaces(self.bus(), &process, deadline)
    }

    fn get_tree(
        &self,
        window: &WindowInfo,
        options: &TreeOptions,
        deadline: Deadline,
    ) -> Result<AccessibilityNode, AdapterError> {
        self.observe_tree(
            ObservationRoot::Window(window),
            &ObservationRequest::snapshot(options, deadline),
        )?
        .into_accessibility_tree()
    }
}
