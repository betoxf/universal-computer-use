use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::json;

use super::recorded_window_gone_is_stale;

#[test]
fn a_recorded_window_that_is_gone_is_a_stale_ref_that_sent_nothing() {
    let gone = AdapterError::new(ErrorCode::WindowNotFound, "The window is no longer open")
        .with_details(json!({ "window_id": "exact-live-owner" }));

    let error = recorded_window_gone_is_stale(gone);

    assert_eq!(error.code, ErrorCode::StaleRef, "{error:?}");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        error.details.expect("details")["window_id"],
        "exact-live-owner"
    );
}

#[test]
fn any_other_error_keeps_its_own_answer() {
    let error = recorded_window_gone_is_stale(AdapterError::app_unresponsive("Calculator"));

    assert_eq!(error.code, ErrorCode::AppUnresponsive);
}

mod headed_order {
    use std::sync::Mutex;

    use agent_desktop_core::refs::ref_identity::tagged_element_token;
    use agent_desktop_core::{
        Action, ActionOps, ActionRequest, AdapterError, Deadline, DeliverySemantics, ErrorCode,
        InputOps, InteractionLease, NativeHandle, ObservationOps, RefEntry, SystemOps, WindowInfo,
    };

    use crate::tree::test_support::helpers::ref_entry;

    struct StaleElement {
        activations: Mutex<Vec<String>>,
    }

    impl ObservationOps for StaleElement {
        fn resolve_element_strict(
            &self,
            entry: &RefEntry,
            _deadline: Deadline,
        ) -> Result<NativeHandle, AdapterError> {
            Err(AdapterError::stale_ref_because(format!(
                "The {} is gone",
                entry.identity.role
            )))
        }
    }

    impl ActionOps for StaleElement {}
    impl InputOps for StaleElement {}

    impl SystemOps for StaleElement {
        fn resolve_window_strict(
            &self,
            window: &WindowInfo,
            _deadline: Deadline,
        ) -> Result<WindowInfo, AdapterError> {
            Ok(window.clone())
        }

        fn resolve_ref_focus_window(
            &self,
            entry: &RefEntry,
            deadline: Deadline,
        ) -> Result<WindowInfo, AdapterError> {
            super::super::resolve_ref_focus_window(self, entry, deadline)
        }

        fn focus_window(
            &self,
            window: &WindowInfo,
            _lease: &InteractionLease,
        ) -> Result<DeliverySemantics, AdapterError> {
            self.activations.lock().unwrap().push(window.id.clone());
            Ok(DeliverySemantics::delivered_unverified())
        }

        fn acquire_interaction_lease(
            &self,
            deadline: Deadline,
        ) -> Result<InteractionLease, AdapterError> {
            InteractionLease::guarded(deadline, ())
        }
    }

    #[test]
    fn a_headed_click_on_a_stale_ref_activates_nothing() {
        let adapter = StaleElement {
            activations: Mutex::new(Vec::new()),
        };
        let mut entry = ref_entry("menuitem");
        entry.process.process_instance = Some("fixture-instance".into());
        entry.source.source_window_id = Some("fixture-window".into());
        entry.identity.retained_object = Some(tagged_element_token("dead"));

        let error = agent_desktop_core::ref_action::execute_entry(
            &adapter,
            &entry,
            ActionRequest::headed(Action::Click),
        )
        .unwrap_err();

        assert_eq!(error.code, ErrorCode::StaleRef);
        assert!(adapter.activations.lock().unwrap().is_empty());
    }
}
