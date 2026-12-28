use super::surface_window_tests::{SurfaceAdapter, app_window};
use super::*;
use crate::WindowInfo;

fn menu_options() -> TreeOptions {
    TreeOptions {
        surface: crate::SnapshotSurface::Menu,
        ..Default::default()
    }
}

fn build_menu(adapter: &SurfaceAdapter, window_id: Option<&str>) -> Result<SnapshotOwner, String> {
    build(
        adapter,
        &menu_options(),
        Some("TextEdit"),
        window_id,
        crate::Deadline::after(1_000).unwrap(),
    )
    .map(|result| result.owner)
    .map_err(|error| error.code().to_string())
}

fn two_windows(menu_on: &'static str) -> SurfaceAdapter {
    SurfaceAdapter {
        windows: vec![app_window("w-1", true), app_window("w-2", false)],
        apps: vec![crate::AppInfo {
            name: "TextEdit".into(),
            pid: crate::ProcessId::new(10),
            process_instance: Some("instance-10".into()),
            bundle_id: None,
            presentation: None,
            aliases: Vec::new(),
        }],
        surface_on: menu_on,
        surface_window: Some(app_window(menu_on, false)),
        ..Default::default()
    }
}

struct FocusChangingAdapter {
    application_surface: bool,
    focused_calls: std::sync::atomic::AtomicUsize,
    surface_pids: std::sync::Mutex<Vec<crate::ProcessId>>,
}

impl crate::adapter::ObservationOps for FocusChangingAdapter {
    fn is_application_surface(&self, _surface: crate::SnapshotSurface) -> bool {
        self.application_surface
    }

    fn focused_app(
        &self,
        _deadline: crate::Deadline,
    ) -> Result<Option<crate::AppInfo>, crate::AdapterError> {
        let call = self
            .focused_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let pid = if self.application_surface && call == 0 {
            10
        } else {
            20
        };
        Ok(Some(crate::AppInfo {
            name: if pid == 10 { "TextEdit" } else { "Other" }.into(),
            pid: crate::ProcessId::new(pid),
            bundle_id: None,
            process_instance: Some(format!("instance-{pid}")),
            presentation: None,
            aliases: Vec::new(),
        }))
    }

    fn list_windows(
        &self,
        _filter: &crate::WindowFilter,
        _deadline: crate::Deadline,
    ) -> Result<Vec<WindowInfo>, crate::AdapterError> {
        Ok(vec![app_window("w-1", true)])
    }

    fn surface_window(
        &self,
        app: &crate::AppInfo,
        _surface: crate::SnapshotSurface,
        _deadline: crate::Deadline,
    ) -> Result<Option<WindowInfo>, crate::AdapterError> {
        let mut pids = self.surface_pids.lock().unwrap();
        pids.push(app.pid);
        if self.application_surface && pids.len() == 1 {
            Ok(None)
        } else {
            Ok(Some(app_window("w-2", false)))
        }
    }

    fn retains_element_tokens(&self) -> bool {
        true
    }

    fn observe_tree(
        &self,
        root: crate::locator::live_locator::ObservationRoot<'_>,
        request: &crate::locator::live_locator::ObservationRequest,
    ) -> Result<crate::locator::live_locator::ObservedTree, crate::AdapterError> {
        if matches!(&root, crate::locator::live_locator::ObservationRoot::Window(window) if window.id == "w-2")
        {
            crate::adapter::observed_tree(
                &root,
                AccessibilityNode {
                    ref_id: None,
                    role: "menu".into(),
                    identity: Default::default(),
                    presentation: Default::default(),
                    children_count: None,
                    subtree_truncated: false,
                    children: Vec::new(),
                },
            )
        } else {
            Err(crate::AdapterError::surface_absent(
                request.surface,
                "No menu",
            ))
        }
    }
}

impl crate::adapter::ActionOps for FocusChangingAdapter {}
impl crate::adapter::InputOps for FocusChangingAdapter {}
impl crate::adapter::SystemOps for FocusChangingAdapter {}

#[test]
fn menu_retry_keeps_the_resolved_owner_when_focus_changes() {
    for application_surface in [false, true] {
        let adapter = FocusChangingAdapter {
            application_surface,
            focused_calls: std::sync::atomic::AtomicUsize::new(0),
            surface_pids: std::sync::Mutex::new(Vec::new()),
        };
        let result = build(
            &adapter,
            &menu_options(),
            None,
            None,
            crate::Deadline::after(1_000).unwrap(),
        )
        .unwrap();
        assert_eq!(result.owner.window().unwrap().id, "w-2");
        assert_eq!(
            *adapter.surface_pids.lock().unwrap(),
            vec![crate::ProcessId::new(10); if application_surface { 2 } else { 1 }]
        );
        assert_eq!(
            adapter
                .focused_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            usize::from(application_surface)
        );
    }
}

#[test]
fn an_unpinned_menu_is_read_from_the_window_the_adapter_names() {
    let owner = build_menu(&two_windows("w-2"), None).unwrap();
    assert_eq!(owner.window().unwrap().id, "w-2");
}

#[test]
fn a_pinned_window_never_reads_another_windows_menu() {
    let error = build_menu(&two_windows("w-2"), Some("w-1")).unwrap_err();
    assert_eq!(error, "ELEMENT_NOT_FOUND");
}

#[test]
fn a_menu_the_adapter_cannot_place_keeps_the_focused_window_and_its_error() {
    let mut adapter = two_windows("w-2");
    adapter.surface_window = None;
    assert_eq!(build_menu(&adapter, None).unwrap_err(), "ELEMENT_NOT_FOUND");
}
