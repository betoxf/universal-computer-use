use super::*;
use crate::PermissionState;
use crate::adapter::{ActionOps, InputOps, ObservationOps, SystemOps};

struct DeniedAdapter;

impl ObservationOps for DeniedAdapter {}

impl ActionOps for DeniedAdapter {}

impl InputOps for DeniedAdapter {}

impl SystemOps for DeniedAdapter {
    fn permission_report(
        &self,
        _deadline: crate::Deadline,
    ) -> Result<PermissionReport, crate::AdapterError> {
        Ok(PermissionReport {
            accessibility: PermissionState::Denied {
                suggestion: "should not be used".into(),
            },
            screen_recording: PermissionState::Denied {
                suggestion: "should not be used".into(),
            },
            automation: PermissionState::Unknown,
        })
    }
}

struct LockedAdapter;

impl ObservationOps for LockedAdapter {
    fn session_availability(&self) -> Option<crate::SessionAvailability> {
        Some(crate::SessionAvailability::ScreenLocked)
    }
}

impl ActionOps for LockedAdapter {}

impl InputOps for LockedAdapter {}

impl SystemOps for LockedAdapter {}

fn granted_report() -> PermissionReport {
    PermissionReport {
        accessibility: PermissionState::Granted,
        screen_recording: PermissionState::Granted,
        automation: PermissionState::NotRequired,
    }
}

#[test]
fn status_uses_precomputed_permission_report() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();

    let value = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();
    let permissions = value.get("permissions").unwrap();

    assert_eq!(permissions["accessibility"]["state"], "granted");
    assert_eq!(permissions["screen_recording"]["state"], "granted");
    assert_eq!(permissions["automation"]["state"], "not_required");
}

#[test]
fn status_reports_tracing_false_when_writer_failed() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let session = crate::session::start_session(crate::session::StartSessionOptions {
        name: None,
        trace: crate::session::SessionTraceMode::On,
        ..Default::default()
    })
    .unwrap();
    let unopenable = std::env::temp_dir()
        .join("agent-desktop-status-nodir")
        .join("trace.jsonl");
    let context = CommandContext::new(Some(session.id), Some(unopenable), false).unwrap();

    let value =
        execute_with_report_with_context(&DeniedAdapter, &granted_report(), &context).unwrap();

    assert_eq!(
        value["tracing"], false,
        "a failed trace writer must not report tracing:true"
    );
}

#[test]
fn status_reports_resolved_state_root_verbatim() {
    let guard = crate::refs::refs_test_support::HomeGuard::new();

    let value = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();

    let expected = guard.path().join(".agent-desktop");
    assert_eq!(value["state_root"], expected.to_string_lossy().as_ref());
}

#[test]
fn status_reports_state_root_privacy_from_the_installed_private_file_check() {
    struct RefusingRoot;
    impl crate::PrivateFileOps for RefusingRoot {
        fn ensure_private(&self, path: &std::path::Path) -> std::io::Result<()> {
            Err(crate::private_file_error(
                path,
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, "unsafe state root"),
                "Choose a private state folder",
            ))
        }
    }
    let guard = crate::refs::refs_test_support::HomeGuard::new();
    let root = guard.path().join(".agent-desktop");
    let report = granted_report();
    let status = || {
        execute_with_report_with_context(&DeniedAdapter, &report, &CommandContext::default())
            .unwrap()
    };
    assert_eq!(status()["state_root_privacy"], json!({ "ok": true }));
    let unhealthy = crate::storage::private_file_ops::with_test_ops_override(
        std::rc::Rc::new(RefusingRoot),
        status,
    );
    let privacy = &unhealthy["state_root_privacy"];
    assert_eq!(privacy["ok"], false);
    assert_eq!(privacy["error"]["code"], "PERM_DENIED");
    assert_eq!(privacy["error"]["details"]["path"], root.to_str().unwrap());
    assert_eq!(
        privacy["error"]["suggestion"],
        "Choose a private state folder"
    );
    assert_eq!(privacy["error"]["message"], "IO error: unsafe state root");
    assert!(unhealthy["snapshot_id"].is_null());
    assert_eq!(status()["state_root_privacy"], json!({ "ok": true }));
}

#[test]
fn status_surfaces_artifacts_mode_for_active_session() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let session = crate::session::start_session(crate::session::StartSessionOptions {
        artifacts: crate::session::ArtifactsMode::Full,
        ..Default::default()
    })
    .unwrap();
    let context = CommandContext::new(Some(session.id.clone()), None, false).unwrap();

    let value =
        execute_with_report_with_context(&DeniedAdapter, &granted_report(), &context).unwrap();

    assert_eq!(value["artifacts"], "full");
}

#[test]
fn status_reports_null_snapshot_fields_when_the_latest_snapshot_was_deleted() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let store = RefStore::new().unwrap();
    let id = store.save_new_snapshot(&crate::RefMap::new()).unwrap();
    std::fs::remove_dir_all(store.base_dir().join("snapshots").join(&id)).unwrap();

    let value = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();

    assert!(value["snapshot_id"].is_null());
    assert!(value["ref_count"].is_null());
}

#[test]
fn status_surfaces_a_corrupt_latest_snapshot_instead_of_hiding_it() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let store = RefStore::new().unwrap();
    let id = store.save_new_snapshot(&crate::RefMap::new()).unwrap();
    let file = store
        .base_dir()
        .join("snapshots")
        .join(&id)
        .join("refmap.json");
    std::fs::write(file, b"{ not json").unwrap();

    let result = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    );

    assert!(result.is_err());
}

#[test]
fn status_names_the_session_state_only_when_the_platform_reports_one() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();

    let locked = execute_with_report_with_context(
        &LockedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();
    let silent = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();

    assert_eq!(locked["session"]["state"], "screen_locked");
    assert!(silent.get("session").is_none());
}

struct SurfaceAdapter;

impl ObservationOps for SurfaceAdapter {
    fn session_surface(&self, _deadline: crate::Deadline) -> Option<Value> {
        Some(json!({ "display": "display-a", "routes": { "pointer": "headed_only" } }))
    }
}

impl ActionOps for SurfaceAdapter {}

impl InputOps for SurfaceAdapter {}

impl SystemOps for SurfaceAdapter {}

#[test]
fn status_omits_session_routes_when_the_adapter_reports_none() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let value = execute_with_report_with_context(
        &DeniedAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();
    assert!(value.get("session").is_none());
}

#[test]
fn status_reports_the_session_surface_next_to_the_state() {
    let _guard = crate::refs::refs_test_support::HomeGuard::new();
    let value = execute_with_report_with_context(
        &SurfaceAdapter,
        &granted_report(),
        &CommandContext::default(),
    )
    .unwrap();
    assert_eq!(value["session"]["display"], "display-a");
    assert_eq!(value["session"]["routes"]["pointer"], "headed_only");
    assert!(value["session"].get("state").is_none());
}
