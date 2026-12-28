use super::test_support::wait_args;
use super::*;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::{AdapterError, SurfaceInfo, WindowInfo, adapter::WindowFilter};

const SECOND_PID: u32 = 2;

struct TwinInstances;

fn twin(pid: u32, id: &str) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        title: format!("Doc {pid}"),
        app: "TwinApp".into(),
        pid: crate::ProcessId::new(pid),
        process_instance: Some(format!("instance-{pid}")),
        bounds: None,
        state: Default::default(),
    }
}

fn labelled(window: &WindowInfo) -> crate::AccessibilityNode {
    crate::AccessibilityNode {
        ref_id: None,
        role: "window".into(),
        identity: crate::NodeIdentity {
            retained_object: None,
            name: Some(format!("text of {}", window.id)),
            ..Default::default()
        },
        presentation: Default::default(),
        children_count: None,
        subtree_truncated: false,
        children: vec![],
    }
}

impl ObservationOps for TwinInstances {
    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: crate::Deadline,
    ) -> Result<crate::AppInventory, AdapterError> {
        let apps = [1, SECOND_PID]
            .into_iter()
            .map(|pid| crate::AppInfo {
                aliases: Vec::new(),
                name: "TwinApp".into(),
                pid: crate::ProcessId::new(pid),
                bundle_id: None,
                process_instance: Some(format!("instance-{pid}")),
                presentation: None,
            })
            .collect();
        Ok(query.answer(apps))
    }

    fn list_windows(
        &self,
        filter: &WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        Ok([twin(1, "w-1"), twin(SECOND_PID, "w-2")]
            .into_iter()
            .filter(|window| filter.app.as_ref().is_none_or(|app| &window.app == app))
            .collect())
    }

    fn observe_tree(
        &self,
        root: crate::locator::live_locator::ObservationRoot<'_>,
        _request: &crate::locator::live_locator::ObservationRequest,
    ) -> Result<crate::locator::live_locator::ObservedTree, AdapterError> {
        let crate::locator::live_locator::ObservationRoot::Window(window) = root else {
            return Err(AdapterError::internal("window root expected"));
        };
        crate::adapter::observed_tree(&root, labelled(window))
    }

    fn get_tree(
        &self,
        win: &WindowInfo,
        _opts: &crate::adapter::TreeOptions,
        _deadline: crate::Deadline,
    ) -> Result<crate::AccessibilityNode, AdapterError> {
        Ok(labelled(win))
    }

    fn list_surfaces(
        &self,
        process: crate::ProcessIdentity,
        _deadline: crate::Deadline,
    ) -> Result<Vec<SurfaceInfo>, AdapterError> {
        Ok(vec![SurfaceInfo {
            id: format!("dialog-of-{}", process.pid.get()),
            kind: "alert".into(),
            title: None,
            item_count: None,
            unclassified: Vec::new(),
        }])
    }
}

impl ActionOps for TwinInstances {}
impl InputOps for TwinInstances {}
impl SystemOps for TwinInstances {
    fn supported_surfaces(&self) -> Vec<crate::SnapshotSurface> {
        vec![crate::SnapshotSurface::Alert]
    }
}

fn text_wait(window_id: Option<&str>) -> Result<Value, AppError> {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    execute(
        WaitArgs {
            mode: WaitModeArgs {
                text: Some("text of w-2".into()),
                window_id: window_id.map(str::to_string),
                ..wait_args().mode
            },
            timeout_ms: 300,
            app: Some("TwinApp".into()),
            ..wait_args()
        },
        &TwinInstances,
        &CommandContext::default(),
    )
}

fn alert_wait(window_id: Option<&str>) -> Result<Value, AppError> {
    execute(
        WaitArgs {
            mode: WaitModeArgs {
                surface: SurfaceWait::from_flags(false, false, false, Some("alert")).unwrap(),
                window_id: window_id.map(str::to_string),
                ..wait_args().mode
            },
            timeout_ms: 300,
            app: Some("TwinApp".into()),
            ..wait_args()
        },
        &TwinInstances,
        &CommandContext::default(),
    )
}

#[test]
fn text_wait_with_a_window_id_reads_that_window_of_a_multi_window_app() {
    let found = text_wait(Some("w-2")).unwrap();
    assert_eq!(found["found"], true);
}

#[test]
fn text_wait_in_a_multi_window_app_refuses_and_names_the_window_id_flag() {
    let AppError::Adapter(error) = text_wait(None).unwrap_err() else {
        panic!("adapter error expected");
    };
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    let suggestion = error.suggestion.unwrap();
    assert!(suggestion.contains("--window-id"), "{suggestion}");
}

#[test]
fn surface_wait_with_a_window_id_answers_from_that_windows_instance_only() {
    let found = alert_wait(Some("w-2")).unwrap();
    assert_eq!(found["surface"]["id"], format!("dialog-of-{SECOND_PID}"));
    let first = alert_wait(Some("w-1")).unwrap();
    assert_eq!(first["surface"]["id"], "dialog-of-1");
}

#[test]
fn surface_wait_with_two_instances_and_no_window_id_refuses() {
    let AppError::Adapter(error) = alert_wait(None).unwrap_err() else {
        panic!("adapter error expected");
    };
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    assert!(error.suggestion.unwrap().contains("--window-id"));
}

#[test]
fn a_window_id_that_belongs_to_another_app_never_matches() {
    let error = execute(
        WaitArgs {
            mode: WaitModeArgs {
                surface: SurfaceWait::from_flags(false, false, false, Some("alert")).unwrap(),
                window_id: Some("w-2".into()),
                ..wait_args().mode
            },
            timeout_ms: 300,
            app: Some("OtherApp".into()),
            ..wait_args()
        },
        &TwinInstances,
        &CommandContext::default(),
    )
    .unwrap_err();
    assert_ne!(error.code(), "TIMEOUT");
    assert!(
        matches!(error.code(), "WINDOW_NOT_FOUND" | "APP_NOT_FOUND"),
        "{}",
        error.code()
    );
}

#[test]
fn a_window_id_is_refused_for_a_mode_with_no_window_to_scope() {
    for mode in [
        WaitModeArgs {
            window: Some("Doc 1".into()),
            ..wait_args().mode
        },
        WaitModeArgs {
            element: Some("@s1:e1".into()),
            ..wait_args().mode
        },
    ] {
        let error = execute(
            WaitArgs {
                mode: WaitModeArgs {
                    window_id: Some("w-1".into()),
                    ..mode
                },
                ..wait_args()
            },
            &TwinInstances,
            &CommandContext::default(),
        )
        .unwrap_err();
        assert_eq!(error.code(), "INVALID_ARGS");
    }
}
