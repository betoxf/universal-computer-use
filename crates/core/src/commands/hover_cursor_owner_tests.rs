use super::*;
use crate::ProcessId;
use crate::cursor_overlay::{CursorOverlayConfig, CursorOverlayControl, CursorPhase};

struct OwnerCaptureAdapter {
    presented: Mutex<Vec<CursorOverlayControl>>,
}

impl OwnerCaptureAdapter {
    fn new() -> Self {
        Self {
            presented: Mutex::new(Vec::new()),
        }
    }
}

impl ObservationOps for OwnerCaptureAdapter {
    fn resolve_element_strict(
        &self,
        _entry: &RefEntry,
        _deadline: crate::Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        Ok(NativeHandle::new("owner-capture"))
    }

    fn get_element_bounds(
        &self,
        _handle: &NativeHandle,
        _deadline: crate::Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        Ok(Some(Rect {
            x: 100.0,
            y: 200.0,
            width: 20.0,
            height: 10.0,
        }))
    }

    fn hit_test(
        &self,
        _handle: &NativeHandle,
        _point: crate::Point,
        _deadline: crate::Deadline,
    ) -> Result<HitTestResult, AdapterError> {
        Ok(HitTestResult::ReachesTarget)
    }

    fn confirm_pointer_receiver(
        &self,
        _handle: &NativeHandle,
        _point: crate::Point,
        _deadline: crate::Deadline,
    ) -> Result<(), AdapterError> {
        Ok(())
    }
    crate::adapter::saved_ref_scope!("button", Some("Target"));
}

impl ActionOps for OwnerCaptureAdapter {}

impl InputOps for OwnerCaptureAdapter {
    fn mouse_event(
        &self,
        _event: MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        Ok(crate::adapter::test_report())
    }
}

impl SystemOps for OwnerCaptureAdapter {
    crate::adapter::guarded_interaction_lease!();
    crate::adapter::exact_window_focus!();

    fn update_cursor_overlay(&self, control: &CursorOverlayControl) -> Result<(), AdapterError> {
        self.presented.lock().unwrap().push(control.clone());
        Ok(())
    }
}

fn overlay_context() -> CommandContext {
    let config = CursorOverlayConfig::enabled(None, 6).expect("valid config");
    CommandContext::default()
        .with_headed(true)
        .with_cursor_overlay_session("test-session", config)
}

/// A ref hover lands on an element of a known process, so both of its
/// instructions name that process: the renderer stacks the overlay above the
/// window the cursor is hovering, and a travel and an effect are read
/// independently.
#[test]
fn a_ref_hover_names_the_target_process_in_both_instructions() {
    let _guard = HomeGuard::new();
    let adapter = OwnerCaptureAdapter::new();

    execute(
        ref_args(ref_snapshot(42, Some("test-session"))),
        &adapter,
        &overlay_context(),
    )
    .expect("hover succeeds");

    let presented = adapter.presented.lock().unwrap();
    let mut phases = Vec::new();
    let mut owners = Vec::new();
    for control in presented.iter() {
        let instruction = control.instruction().expect("instruction");
        phases.push(instruction.phase());
        owners.push(instruction.owner());
    }
    assert_eq!(phases, vec![CursorPhase::Travel, CursorPhase::Effect]);
    assert_eq!(
        owners,
        vec![Some(ProcessId::new(42)); 2],
        "the travel and the effect must both name the hovered element's process"
    );
}

/// Raw coordinates name no process, so the overlay stays above every window
/// rather than being stacked against a guess.
#[test]
fn an_xy_hover_names_no_target_process() {
    let adapter = OwnerCaptureAdapter::new();

    execute(
        HoverArgs {
            ref_id: None,
            xy: Some((5.0, 6.0)),
            duration_ms: None,
            timeout_ms: None,
        },
        &adapter,
        &overlay_context(),
    )
    .expect("hover succeeds");

    let presented = adapter.presented.lock().unwrap();
    assert!(!presented.is_empty(), "the hover must present a cursor");
    assert!(
        presented.iter().all(|control| control
            .instruction()
            .expect("instruction")
            .owner()
            .is_none()),
        "raw coordinates name no process, so the overlay stays above every window"
    );
}
