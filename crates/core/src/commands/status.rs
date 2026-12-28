use crate::{
    AppError, PermissionReport,
    adapter::PlatformAdapter,
    commands::permissions::{self, PermissionsArgs},
    context::CommandContext,
    refs::refs_store::RefStore,
};
use serde_json::{Value, json};

pub fn execute_with_report_with_context(
    adapter: &dyn PlatformAdapter,
    report: &PermissionReport,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let permissions = permissions::execute_with_report(
        PermissionsArgs {
            request: false,
            guide: false,
        },
        adapter,
        report,
    )?;

    let state_root = crate::storage::state_root::resolve_configured_state_root()?;
    let privacy = crate::storage::private_file_parent::ensure_private(&state_root);
    let (snapshot_id, ref_count) = if privacy.is_ok() {
        let store = RefStore::for_session(context.session_id())?;
        let latest = store.read_latest_snapshot()?;
        (latest.snapshot_id().map(str::to_string), latest.ref_count())
    } else {
        (None, None)
    };
    let privacy = match privacy {
        Ok(()) => json!({ "ok": true }),
        Err(error) => json!({
            "ok": false,
            "error": crate::ErrorPayload::from_app_error(&AppError::Io(error)),
        }),
    };
    let session_id = context.session_id().map(str::to_string);
    let tracing = context.trace_enabled();
    let artifacts = session_id
        .as_deref()
        .and_then(|id| crate::session::read_manifest(id).ok().flatten())
        .map(|manifest| manifest.artifacts);

    let mut body = json!({
        "platform": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION"),
        "permissions": permissions,
        "snapshot_id": snapshot_id,
        "ref_count": ref_count,
        "session_id": session_id,
        "tracing": tracing,
        "state_root_privacy": privacy,
        "supported_surfaces": adapter
            .supported_surfaces()
            .into_iter()
            .map(|surface| surface.as_str())
            .collect::<Vec<_>>(),
    });
    if let Some(session) = adapter.session_availability() {
        body["session"] = json!({ "state": session.as_str() });
    }
    let surface = crate::Deadline::standard()
        .ok()
        .and_then(|deadline| adapter.session_surface(deadline));
    if let Some(Value::Object(fields)) = surface {
        let session = body["session"].take();
        let mut merged = match session {
            Value::Object(existing) => existing,
            _ => serde_json::Map::new(),
        };
        merged.extend(fields);
        body["session"] = Value::Object(merged);
    }
    if let Some(artifacts) = artifacts {
        body["artifacts"] = json!(artifacts);
    }
    body["state_root"] = json!(state_root.to_string_lossy());
    Ok(body)
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
