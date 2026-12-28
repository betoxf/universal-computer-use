use super::*;

struct UnreadableValueAdapter;

impl ObservationOps for UnreadableValueAdapter {
    fn get_live_element(
        &self,
        _handle: &NativeHandle,
        _deadline: crate::Deadline,
    ) -> Result<LiveElement, AdapterError> {
        Err(crate::adapter::live_element::incomplete_live_evidence())
    }

    fn get_live_element_without_value(
        &self,
        _handle: &NativeHandle,
        _deadline: crate::Deadline,
    ) -> Result<LiveElement, AdapterError> {
        Ok(LiveElement {
            identity: crate::adapter::live_identity("OK"),
            state: ElementState {
                role: "button".into(),
                states: vec![],
                value: None,
                enabled: Some(true),
                hidden: Some(false),
                offscreen: Some(false),
            },
            states_complete: true,
            bounds: Some(Rect {
                x: 1.0,
                y: 1.0,
                width: 20.0,
                height: 20.0,
            }),
            available_actions: vec![capability::CLICK.into()],
        })
    }

    fn hit_test(
        &self,
        _handle: &NativeHandle,
        _point: crate::Point,
        _deadline: crate::Deadline,
    ) -> Result<crate::adapter::hit_test::HitTestResult, AdapterError> {
        Ok(crate::adapter::hit_test::HitTestResult::ReachesTarget)
    }
}

impl ActionOps for UnreadableValueAdapter {}

impl InputOps for UnreadableValueAdapter {}

impl SystemOps for UnreadableValueAdapter {}

/// The preflight gates on the value-free element read, so a value the adapter
/// could not settle - a document body whose text pattern failed - refuses
/// nothing. The value-carrying read answers the retryable `AppUnresponsive`
/// `get` reports for that same control; routing the preflight through it would
/// refuse this click.
#[test]
fn live_actionability_is_not_refused_by_an_unreadable_value() {
    let target = entry();

    let report = check_live(
        &target,
        &NativeHandle::null(),
        &UnreadableValueAdapter,
        &ActionRequest::headless(Action::Click),
    )
    .expect("an unread value is not the target's problem");

    assert!(report.actionable);
}
