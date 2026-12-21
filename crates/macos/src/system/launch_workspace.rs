use agent_desktop_core::{AdapterError, AppInfo, Deadline, system::launch_options::LaunchOptions};

use super::launch_plan::LaunchArguments;

/// The running application a launch attaches to rather than selects again.
///
/// The bridge addresses this instance by process id, proves the generation from
/// the kernel's own process start time, and opens documents with the bundle
/// that instance itself reports, so no bundle-name or bundle-identifier
/// resolution can redirect a document to another application.
#[derive(Debug)]
pub(crate) struct WorkspaceTarget {
    pid: i32,
    instance: String,
    pub(super) expected_bundle_id: Option<String>,
}

impl WorkspaceTarget {
    /// Describes the instance the inventory selected. The process instance
    /// token is the generation proof the pre-dispatch verifier replays against
    /// the live process. The bundle identifier expected of it is the caller's
    /// own when the selected application carries `identifier` as its bundle
    /// identifier, and the application's own identifier otherwise, so a
    /// display name that merely looks like a bundle identifier still verifies
    /// against the bundle the application actually has.
    pub(crate) fn for_instance(pid: i32, instance: &str, identifier: &str, app: &AppInfo) -> Self {
        Self {
            pid,
            instance: instance.to_owned(),
            expected_bundle_id: if holds_bundle_id(app, identifier) {
                Some(identifier.to_owned())
            } else {
                app.bundle_id.clone()
            },
        }
    }

    fn encoded(&self) -> serde_json::Value {
        serde_json::json!({
            "pid": self.pid,
            "instance": self.instance,
            "expected_bundle_id": self.expected_bundle_id,
        })
    }
}

/// Whether `app` carries `id` as its own bundle identifier, compared without
/// case as the shared application match does.
pub(super) fn holds_bundle_id(app: &AppInfo, id: &str) -> bool {
    app.bundle_id
        .as_deref()
        .is_some_and(|bundle| bundle.eq_ignore_ascii_case(id))
}

/// Whether Launch Services resolves `identifier` to an installed application.
/// A display name that merely contains a dot is not one, so this is what makes
/// the decision to match a launch by bundle identifier an observed fact rather
/// than a guess about the string.
pub(super) fn has_installed_bundle_id(identifier: &str) -> bool {
    let Ok(identifier) = std::ffi::CString::new(identifier) else {
        return false;
    };
    crate::system::cocoa_runtime::ensure_cocoa_multithreaded().is_ok()
        && unsafe { agent_desktop_has_installed_bundle_id(identifier.as_ptr()) }
}

unsafe extern "C" {
    fn agent_desktop_has_installed_bundle_id(identifier: *const std::ffi::c_char) -> bool;
}

/// The request the AppKit bridge decodes. A `target` present means the caller
/// already knows which instance receives what this launch sends, so the bridge
/// must not resolve the identifier again.
fn request_json(
    id: &str,
    options: &LaunchOptions,
    arguments: &LaunchArguments,
    target: Option<&WorkspaceTarget>,
) -> serde_json::Value {
    serde_json::json!({
        "identifier": id,
        "bundle_id": super::launch_plan::looks_like_bundle_id(id),
        "arguments": arguments.plain,
        "documents": arguments.documents,
        "environment": options.env,
        "activates": options.activate,
        "require_fresh": target.is_none()
            && (!options.attach_if_running
                || !arguments.plain.is_empty()
                || !options.env.is_empty()),
        "prompts": false,
        "substitution": false,
        "target": target.map(WorkspaceTarget::encoded),
    })
}

/// The disposition of a launch whose postcondition read named a different
/// instance. An addressed launch may already have handed its documents to the
/// wrong application, so the delivery is uncertain rather than merely
/// unverified.
pub(crate) fn after_dispatch(
    target: Option<&WorkspaceTarget>,
    error: AdapterError,
) -> AdapterError {
    if target.is_some() {
        error.with_disposition(agent_desktop_core::DeliverySemantics::uncertain())
    } else {
        error.with_disposition(agent_desktop_core::DeliverySemantics::delivered_unverified())
    }
}

pub(crate) fn open(
    id: &str,
    options: &LaunchOptions,
    arguments: &LaunchArguments,
    target: Option<&WorkspaceTarget>,
    deadline: Deadline,
) -> Result<(i32, String), AdapterError> {
    if deadline.is_expired() {
        return Err(deadline
            .timeout_error()
            .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()));
    }
    crate::system::cocoa_runtime::ensure_cocoa_multithreaded().map_err(|error| {
        error.with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
    })?;
    let request =
        serde_json::to_vec(&request_json(id, options, arguments, target)).map_err(|error| {
            AdapterError::internal(format!("Encode launch request: {error}"))
                .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
        })?;
    unsafe { crate::system::launch_completion::open_and_wait(&request, deadline) }
}

#[cfg(test)]
#[path = "launch_workspace_tests.rs"]
mod tests;
