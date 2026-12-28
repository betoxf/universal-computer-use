//! `ActionOps` for the Windows adapter: declared foreground effects, action
//! dispatch and scroll-into-view.

use agent_desktop_core::actions::action_request::ActionRequest;
use agent_desktop_core::{
    Action, ActionOps, ActionResult, AdapterError, Deadline, DeclaredEffect, Effect,
    InteractionLease, InteractionPolicy, NativeHandle,
};

use crate::adapter::WindowsAdapter;

impl ActionOps for WindowsAdapter {
    /// `SetFocus` is the one action that moves focus whatever the target is.
    /// Every other action declares what the element under it shows or opens,
    /// which is nothing for an action whose handle carries no element.
    fn foreground_effect(
        &self,
        handle: &NativeHandle,
        request: &ActionRequest,
        deadline: Deadline,
    ) -> Result<Option<DeclaredEffect>, AdapterError> {
        if matches!(&request.action, Action::SetFocus) {
            return Ok(Some(DeclaredEffect {
                effect: Effect::FocusSteal,
                kind: "focus",
            }));
        }
        Ok(crate::tree::element::uia_element(handle)
            .ok()
            .and_then(|element| {
                crate::actions::foreground_effect::declared(element, request, deadline)
            }))
    }

    fn execute_action(
        &self,
        handle: &NativeHandle,
        request: ActionRequest,
        lease: &InteractionLease,
    ) -> Result<ActionResult, AdapterError> {
        crate::actions::dispatch::execute_action_impl(handle, request, lease)
    }

    fn scroll_into_view(
        &self,
        handle: &NativeHandle,
        policy: InteractionPolicy,
        lease: &InteractionLease,
    ) -> Result<(), AdapterError> {
        crate::actions::scroll_into_view::scroll_into_view_outcome(handle, lease, policy)
            .map(|_| ())
    }
}
