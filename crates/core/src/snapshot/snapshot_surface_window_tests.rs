use super::surface_target::surface_windows;
use super::*;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};
use crate::locator::live_locator::{ObservationRequest, ObservationRoot};
use crate::{WindowFilter, WindowInfo};

#[derive(Default)]
pub(super) struct SurfaceAdapter {
    pub(super) windows: Vec<WindowInfo>,
    pub(super) surface_on: &'static str,
    pub(super) apps: Vec<crate::AppInfo>,
    pub(super) surface_window: Option<WindowInfo>,
    pub(super) shell: Option<Result<WindowInfo, crate::AdapterError>>,
}

impl ObservationOps for SurfaceAdapter {
    fn list_windows(
        &self,
        filter: &WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, crate::AdapterError> {
        Ok(self
            .windows
            .iter()
            .filter(|window| !filter.focused_only || window.state.is_focused)
            .cloned()
            .collect())
    }

    fn query_app_inventory(
        &self,
        query: crate::AppInventoryQuery<'_>,
        _deadline: crate::Deadline,
    ) -> Result<crate::AppInventory, crate::AdapterError> {
        Ok(query.answer(self.apps.clone()))
    }

    fn focused_app(
        &self,
        _deadline: crate::Deadline,
    ) -> Result<Option<crate::AppInfo>, crate::AdapterError> {
        Ok(self.apps.first().cloned())
    }

    fn window_by_id(
        &self,
        id: &str,
        _deadline: crate::Deadline,
    ) -> Result<Option<WindowInfo>, crate::AdapterError> {
        Ok(self
            .windows
            .iter()
            .chain(self.surface_window.iter())
            .find(|window| window.id == id)
            .cloned())
    }

    fn surface_window(
        &self,
        _app: &crate::AppInfo,
        _surface: crate::SnapshotSurface,
        _deadline: crate::Deadline,
    ) -> Result<Option<WindowInfo>, crate::AdapterError> {
        Ok(self.surface_window.clone())
    }

    fn resolve_shell_surface(
        &self,
        _surface: crate::SnapshotSurface,
        _deadline: crate::Deadline,
    ) -> Result<WindowInfo, crate::AdapterError> {
        self.shell
            .clone()
            .unwrap_or_else(|| Err(crate::AdapterError::not_supported("resolve_shell_surface")))
    }

    fn observe_tree(
        &self,
        root: ObservationRoot<'_>,
        request: &ObservationRequest,
    ) -> Result<crate::locator::live_locator::ObservedTree, crate::AdapterError> {
        let ObservationRoot::Window(window) = root else {
            panic!("a snapshot observes a window root");
        };
        if !window.state.accessible {
            return Err(crate::AdapterError::new(
                crate::ErrorCode::ActionNotSupported,
                "Window exists but is not exposed through accessibility",
            ));
        }
        if window.id != self.surface_on {
            return Err(crate::AdapterError::surface_absent(
                request.surface,
                "No open alert in this window",
            ));
        }
        crate::adapter::observed_tree(
            &root,
            AccessibilityNode {
                ref_id: None,
                role: "sheet".into(),
                identity: Default::default(),
                presentation: Default::default(),
                children_count: None,
                subtree_truncated: false,
                children: Vec::new(),
            },
        )
    }
}

impl ActionOps for SurfaceAdapter {}
impl InputOps for SurfaceAdapter {}
impl SystemOps for SurfaceAdapter {
    fn supported_surfaces(&self) -> Vec<crate::SnapshotSurface> {
        vec![crate::SnapshotSurface::Sheet, crate::SnapshotSurface::Alert]
    }
}

pub(super) fn app_window(id: &str, focused: bool) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        state: crate::WindowState {
            is_focused: focused,
            visible: Some(true),
            ..Default::default()
        },
        title: "TextEdit".into(),
        app: "TextEdit".into(),
        pid: crate::ProcessId::new(10),
        process_instance: Some("instance-10".into()),
        bounds: None,
    }
}

fn alert_options() -> TreeOptions {
    TreeOptions {
        surface: crate::SnapshotSurface::Alert,
        ..Default::default()
    }
}

#[test]
fn an_unpinned_alert_is_found_on_whichever_window_holds_it() {
    let mut sheet_window = app_window("w-sheet", false);
    sheet_window.state.accessible = false;
    let adapter = SurfaceAdapter {
        windows: vec![
            sheet_window,
            app_window("w-1", true),
            app_window("w-2", false),
        ],
        surface_on: "w-2",
        ..Default::default()
    };

    let result = build(
        &adapter,
        &alert_options(),
        Some("TextEdit"),
        None,
        crate::Deadline::after(1_000).unwrap(),
    )
    .unwrap();

    assert_eq!(result.owner.window().unwrap().id, "w-2");
}

#[test]
fn a_pinned_window_never_reads_another_windows_alert() {
    let adapter = SurfaceAdapter {
        windows: vec![app_window("w-1", true), app_window("w-2", false)],
        surface_on: "w-2",
        ..Default::default()
    };

    let error = build(
        &adapter,
        &alert_options(),
        Some("TextEdit"),
        Some("w-1"),
        crate::Deadline::after(1_000).unwrap(),
    )
    .err()
    .expect("the pinned window has no alert");

    assert_eq!(error.code(), "ELEMENT_NOT_FOUND");
}

#[test]
fn an_alert_without_app_is_found_on_another_window_of_the_frontmost_app() {
    let mut other_process = app_window("w-9", false);
    other_process.pid = crate::ProcessId::new(99);
    let adapter = SurfaceAdapter {
        windows: vec![
            app_window("w-1", true),
            other_process,
            app_window("w-2", false),
        ],
        surface_on: "w-2",
        ..Default::default()
    };

    let result = build(
        &adapter,
        &alert_options(),
        None,
        None,
        crate::Deadline::after(1_000).unwrap(),
    )
    .unwrap();

    assert_eq!(result.owner.window().unwrap().id, "w-2");
}

#[test]
fn find_and_snapshot_reach_the_same_sheet_and_respect_an_explicit_window() {
    use crate::commands::find::{FindArgs, FindFilterArgs, FindSelectionArgs};

    let adapter = SurfaceAdapter {
        windows: vec![app_window("w-main", true), app_window("w-sheet", false)],
        surface_on: "w-sheet",
        ..Default::default()
    };
    let options = TreeOptions {
        surface: crate::SnapshotSurface::Sheet,
        ..Default::default()
    };
    for app in [None, Some("TextEdit")] {
        let snapshot = build(
            &adapter,
            &options,
            app,
            None,
            crate::Deadline::standard().unwrap(),
        )
        .expect("snapshot reaches the sheet window");
        assert_eq!(snapshot.owner.window().unwrap().id, "w-sheet");
        for window in [None, Some("w-main")] {
            let result = crate::commands::find::execute(
                FindArgs {
                    app: app.map(str::to_owned),
                    window_id: window.map(str::to_owned),
                    root: None,
                    surface: crate::SnapshotSurface::Sheet,
                    filter: FindFilterArgs {
                        role: Some("sheet".into()),
                        name: None,
                        description: None,
                        native_id: None,
                        value: None,
                        text: None,
                        exact: true,
                    },
                    states: Vec::new(),
                    selection: FindSelectionArgs {
                        count: true,
                        first: false,
                        last: false,
                        nth: None,
                        limit: None,
                    },
                    timeout_ms: None,
                },
                &adapter,
                &CommandContext::default(),
            );
            if window.is_some() {
                assert_eq!(
                    result.expect_err("the pinned window has no sheet").code(),
                    "ELEMENT_NOT_FOUND"
                );
            } else {
                assert_eq!(result.expect("find reaches the same sheet")["count"], 1);
            }
        }
    }
}

fn named_app(name: &str, pid: u32) -> crate::AppInfo {
    crate::AppInfo {
        aliases: Vec::new(),
        name: name.into(),
        pid: crate::ProcessId::new(pid),
        bundle_id: None,
        process_instance: Some(format!("instance-{pid}")),
        presentation: None,
    }
}

fn alert_window_ids(adapter: &SurfaceAdapter, app: Option<&str>) -> Vec<String> {
    surface_windows(
        adapter,
        app,
        None,
        crate::SnapshotSurface::Alert,
        crate::Deadline::after(1_000).unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(|window| window.id)
    .collect()
}

#[test]
fn an_unlisted_surface_window_is_reached_and_observed_first() {
    let unlisted = SurfaceAdapter {
        apps: vec![named_app("TextEdit", 10)],
        surface_window: Some(app_window("w-60", false)),
        ..Default::default()
    };
    for app in [Some("TextEdit"), None] {
        assert_eq!(alert_window_ids(&unlisted, app), ["w-60"]);
    }

    let mut listed = app_window("w-10", true);
    listed.state.accessible = true;
    let mixed = SurfaceAdapter {
        windows: vec![listed],
        apps: vec![named_app("TextEdit", 10)],
        surface_window: Some(app_window("w-99", false)),
        ..Default::default()
    };

    assert_eq!(alert_window_ids(&mixed, Some("TextEdit")), ["w-99", "w-10"]);
}

#[test]
fn a_named_surface_window_id_is_checked_against_the_named_app() {
    let adapter = SurfaceAdapter {
        apps: vec![named_app("TextEdit", 10), named_app("Other", 20)],
        surface_window: Some(app_window("w-60", false)),
        ..Default::default()
    };
    let deadline = crate::Deadline::after(1_000).unwrap();

    let window = resolve_window(&adapter, Some("TextEdit"), Some("w-60"), deadline).unwrap();
    let error = resolve_window(&adapter, Some("Other"), Some("w-60"), deadline).unwrap_err();

    assert_eq!(window.id, "w-60");
    assert_eq!(error.code(), "WINDOW_NOT_FOUND");
}

fn notification_center(
    adapter: &SurfaceAdapter,
    app: Option<&str>,
    window_id: Option<&str>,
) -> Result<WindowInfo, AppError> {
    resolve_window_for_surface(
        adapter,
        app,
        window_id,
        crate::SnapshotSurface::NotificationCenter,
        crate::Deadline::after(1_000).unwrap(),
    )
}

#[test]
fn notification_center_answers_only_for_itself() {
    let open = SurfaceAdapter {
        shell: Some(Ok(app_window("w-shell", false))),
        ..Default::default()
    };
    let other = SurfaceAdapter {
        windows: vec![app_window("w-other", false)],
        apps: vec![named_app("Other", 20)],
        shell: Some(Ok(app_window("w-12", false))),
        ..Default::default()
    };

    assert_eq!(
        notification_center(&open, None, None).unwrap().id,
        "w-shell"
    );
    for (app, window_id) in [(None, Some("w-other")), (Some("Other"), None)] {
        assert_eq!(
            notification_center(&other, app, window_id)
                .unwrap_err()
                .code(),
            "WINDOW_NOT_FOUND"
        );
    }
}

#[test]
fn a_closed_notification_center_never_falls_through_to_another_window() {
    let adapter = SurfaceAdapter {
        windows: vec![app_window("w-other", false)],
        shell: Some(Err(crate::AdapterError::new(
            crate::ErrorCode::WindowNotFound,
            "Notification Center is closed",
        ))),
        ..Default::default()
    };

    let error = notification_center(&adapter, None, Some("w-other")).unwrap_err();

    assert_eq!(error.code(), "WINDOW_NOT_FOUND");
    assert!(error.to_string().contains("closed"));
}
