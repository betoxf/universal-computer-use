use std::sync::atomic::{AtomicUsize, Ordering};

use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::refs::{RefEntry, RefMap, refs_store::RefStore, refs_test_support::HomeGuard};

use super::*;
use crate::Rect;

fn display(x: f64, y: f64, width: f64, height: f64) -> DisplayInfo {
    DisplayInfo {
        id: "d".into(),
        bounds: Rect {
            x,
            y,
            width,
            height,
        },
        is_primary: true,
        scale: 1.0,
    }
}

#[test]
fn a_point_inside_one_of_two_displays_is_on_a_display() {
    let displays = [
        display(0.0, 0.0, 1440.0, 967.0),
        display(1440.0, -200.0, 1920.0, 1080.0),
    ];
    for (x, y) in [
        (0.0, 0.0),
        (1439.9, 966.9),
        (1440.0, -200.0),
        (3000.0, 500.0),
    ] {
        assert!(point_on_any_display(&Point { x, y }, &displays));
    }
}

#[test]
fn a_point_below_beside_or_above_every_display_is_off_display() {
    let displays = [display(0.0, 0.0, 1440.0, 967.0)];
    for (x, y) in [(898.0, 1012.0), (1440.0, 10.0), (-1.0, 10.0), (10.0, -0.1)] {
        assert!(!point_on_any_display(&Point { x, y }, &displays));
    }
}

struct OffDisplayPointerAdapter {
    bounds: Rect,
    pointer_calls: AtomicUsize,
}

impl ObservationOps for OffDisplayPointerAdapter {
    fn resolve_element_strict(
        &self,
        _entry: &RefEntry,
        _deadline: Deadline,
    ) -> Result<crate::NativeHandle, AdapterError> {
        Ok(crate::NativeHandle::null())
    }

    fn get_element_bounds(
        &self,
        _handle: &crate::NativeHandle,
        _deadline: Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        Ok(Some(self.bounds))
    }
}

impl ActionOps for OffDisplayPointerAdapter {}

impl InputOps for OffDisplayPointerAdapter {
    fn mouse_event(
        &self,
        _event: crate::MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        self.pointer_calls.fetch_add(1, Ordering::SeqCst);
        Err(AdapterError::internal("mouse_event should not run"))
    }

    fn drag(
        &self,
        _params: crate::DragParams,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        self.pointer_calls.fetch_add(1, Ordering::SeqCst);
        Err(AdapterError::internal("drag should not run"))
    }
}

impl SystemOps for OffDisplayPointerAdapter {
    fn list_displays(&self, _deadline: Deadline) -> Result<Vec<DisplayInfo>, AdapterError> {
        Ok(vec![display(0.0, 0.0, 1440.0, 967.0)])
    }
}

fn save_off_display_ref() -> String {
    let store = RefStore::new().unwrap();
    let mut refmap = RefMap::new();
    refmap.allocate(RefEntry {
        process: crate::RefProcess {
            pid: crate::ProcessId::new(1),
            process_instance: Some("inst-1".into()),
        },
        identity: crate::RefEntryIdentity {
            retained_object: Some("token:off-display".into()),
            role: "button".into(),
            name: Some("Off".into()),
            value: None,
            description: None,
            native_id: None,
            proof: crate::IdentityProof::Unique,
        },
        geometry: crate::RefGeometry {
            bounds_space: None,
            bounds: None,
            bounds_hash: None,
        },
        capabilities: crate::RefCapabilities {
            states: Vec::new(),
            available_actions: vec![crate::actions::capability::CLICK.into()],
        },
        source: crate::RefSource {
            source_app: Some("Fixture".into()),
            source_window_id: Some("w-1".into()),
            source_window_title: Some("Window".into()),
            source_window_bounds_hash: None,
            source_surface: crate::adapter::SnapshotSurface::Window,
            renderer_accessibility_forced: false,
        },
        scope: crate::RefScope {
            root_ref: None,
            path_is_absolute: false,
            path: smallvec::SmallVec::new(),
            chain: Default::default(),
        },
    });
    let snapshot_id = store.save_new_snapshot(&refmap).unwrap();
    format!("@{snapshot_id}:e1")
}

fn assert_off_display_refusal(error: crate::AppError) {
    let crate::AppError::Adapter(adapter_error) = error else {
        panic!("expected adapter refusal, got {error:?}");
    };
    assert_eq!(adapter_error.code, ErrorCode::ActionFailed);
    assert_eq!(
        adapter_error.disposition,
        DeliverySemantics::not_delivered()
    );
}

#[test]
fn ref_hover_ref_drag_and_raw_mouse_commands_refuse_off_display_targets() {
    let _home = HomeGuard::new();
    let ref_id = save_off_display_ref();
    let context = crate::context::CommandContext::default().with_headed(true);
    let adapter = OffDisplayPointerAdapter {
        bounds: Rect {
            x: 2000.0,
            y: 500.0,
            width: 40.0,
            height: 20.0,
        },
        pointer_calls: AtomicUsize::new(0),
    };

    assert_off_display_refusal(
        crate::commands::hover::execute(
            crate::commands::hover::HoverArgs {
                ref_id: Some(ref_id.clone()),
                xy: None,
                duration_ms: None,
                timeout_ms: Some(5_000),
            },
            &adapter,
            &context,
        )
        .unwrap_err(),
    );
    assert_off_display_refusal(
        crate::commands::drag::execute(
            crate::commands::drag::DragArgs {
                from: crate::commands::drag::DragEndpoint {
                    ref_id: Some(ref_id),
                    xy: None,
                },
                to: crate::commands::drag::DragEndpoint {
                    ref_id: None,
                    xy: Some((100.0, 100.0)),
                },
                duration_ms: None,
                drop_delay_ms: None,
                timeout_ms: Some(5_000),
                wait_for_scope: crate::commands::drag::WaitForScope::To,
            },
            &adapter,
            &context,
        )
        .unwrap_err(),
    );
    assert_off_display_refusal(
        crate::commands::mouse_click::execute(
            crate::commands::mouse_click::MouseClickArgs {
                x: 2000.0,
                y: 500.0,
                button: crate::MouseButton::Left,
                count: 1,
                modifiers: Vec::new(),
                window_id: None,
            },
            &adapter,
            &context,
        )
        .unwrap_err(),
    );
    assert_off_display_refusal(
        crate::commands::mouse_move::execute(
            crate::commands::mouse_move::MouseMoveArgs {
                x: 2000.0,
                y: 500.0,
            },
            &adapter,
            &context,
        )
        .unwrap_err(),
    );
    assert_off_display_refusal(
        crate::commands::mouse_wheel::execute(
            crate::commands::mouse_wheel::MouseWheelArgs {
                x: 2000.0,
                y: 500.0,
                dy: 1.0,
                dx: 0.0,
                modifiers: Vec::new(),
            },
            &adapter,
            &context,
        )
        .unwrap_err(),
    );
    assert_eq!(adapter.pointer_calls.load(Ordering::SeqCst), 0);
}

struct DeadTokenPointerAdapter {
    observe_calls: AtomicUsize,
    pointer_calls: AtomicUsize,
}

impl ObservationOps for DeadTokenPointerAdapter {
    fn resolve_element_strict(
        &self,
        entry: &RefEntry,
        _deadline: Deadline,
    ) -> Result<crate::NativeHandle, AdapterError> {
        Err(crate::refs::resolve_errors::element_token_stale(
            entry, "dead", None,
        ))
    }

    fn observe_tree(
        &self,
        _root: crate::ObservationRoot<'_>,
        _request: &crate::ObservationRequest,
    ) -> Result<crate::ObservedTree, AdapterError> {
        self.observe_calls.fetch_add(1, Ordering::SeqCst);
        Err(AdapterError::internal(
            "dead token must not re-search window",
        ))
    }
}

impl ActionOps for DeadTokenPointerAdapter {}

impl InputOps for DeadTokenPointerAdapter {
    fn mouse_event(
        &self,
        _event: crate::MouseEvent,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        self.pointer_calls.fetch_add(1, Ordering::SeqCst);
        Err(AdapterError::internal("mouse_event should not run"))
    }

    fn drag(
        &self,
        _params: crate::DragParams,
        _lease: &crate::InteractionLease,
    ) -> Result<crate::OperationReport, AdapterError> {
        self.pointer_calls.fetch_add(1, Ordering::SeqCst);
        Err(AdapterError::internal("drag should not run"))
    }
}

impl SystemOps for DeadTokenPointerAdapter {}

#[test]
fn drag_and_hover_fail_closed_on_a_destroyed_element_token_without_rebinding() {
    let _home = HomeGuard::new();
    let ref_id = save_off_display_ref();
    let context = crate::context::CommandContext::default().with_headed(true);
    let adapter = DeadTokenPointerAdapter {
        observe_calls: AtomicUsize::new(0),
        pointer_calls: AtomicUsize::new(0),
    };

    let drag_err = crate::commands::drag::execute(
        crate::commands::drag::DragArgs {
            from: crate::commands::drag::DragEndpoint {
                ref_id: None,
                xy: Some((100.0, 100.0)),
            },
            to: crate::commands::drag::DragEndpoint {
                ref_id: Some(ref_id.clone()),
                xy: None,
            },
            duration_ms: None,
            drop_delay_ms: None,
            timeout_ms: Some(5_000),
            wait_for_scope: crate::commands::drag::WaitForScope::To,
        },
        &adapter,
        &context,
    )
    .unwrap_err();
    assert_eq!(drag_err.code(), ErrorCode::StaleRef.as_str());

    let hover_err = crate::commands::hover::execute(
        crate::commands::hover::HoverArgs {
            ref_id: Some(ref_id),
            xy: None,
            duration_ms: None,
            timeout_ms: Some(5_000),
        },
        &adapter,
        &context,
    )
    .unwrap_err();
    assert_eq!(hover_err.code(), ErrorCode::StaleRef.as_str());

    assert_eq!(adapter.observe_calls.load(Ordering::SeqCst), 0);
    assert_eq!(adapter.pointer_calls.load(Ordering::SeqCst), 0);
}
