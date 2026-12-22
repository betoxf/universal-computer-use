use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_desktop_core::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, DeliverySemantics, ErrorCode,
    InteractionLease,
};

use crate::system::process::identity::Identity;
use crate::system::process::{liveness, process_facts};
use crate::system::signal::{self, Sent, Signal};

use super::claim::Claim;
use super::data_control::Session;
use super::data_control_reader::{DataControlServer, read_data_control};
use super::owner::owner_locate::locate_helper;
use super::owner::owner_record::{self, Handshake, OwnerRecord};
use super::owner::owner_spawn::{
    ChildProbe, await_handshake, kill_and_reap, new_nonce, payload_file, reap_when_done,
};
use super::owner::owner_spawn_spec::{build_command, protect_lease_descriptor};
use super::payload::{Payload, payload_of};
use super::wayland::ClipboardTools;
use super::x11_read::{fault_error, read_x11};
use super::x11_read::{fresh_deadline, unresponsive};
use super::x11_requestor::{SelectionServer, X11Server};
use crate::system::display::display_error::display_cause_error;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_route::{Intent, Refusal, Route, route_for};
use crate::system::display::session_services::{Facts, tool_fact};

pub(crate) struct Env<'a> {
    pub(crate) helper: &'a Path,
    pub(crate) record_dir: &'a Path,
    pub(crate) server: &'a dyn SelectionServer,
    pub(crate) parent_env: &'a dyn Fn(&str) -> Option<String>,
    pub(crate) nonce: &'a str,
}

fn failed(message: impl Into<String>, disposition: DeliverySemantics) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, message).with_disposition(disposition)
}

fn record_read_error(error: std::io::Error, disposition: DeliverySemantics) -> AdapterError {
    let message = format!("Clipboard owner records could not be read: {error}");
    let error = if error.kind() == std::io::ErrorKind::TimedOut {
        AdapterError::timeout(message)
    } else {
        AdapterError::new(ErrorCode::ActionFailed, message)
    };
    error.with_disposition(disposition)
}

fn discard(dir: &Path, display: &str, nonce: &str) {
    if let Some(name) = owner_record::file_name(display, nonce) {
        let _ = super::owner::owner_files::remove(dir, &name);
    }
}

const RETIRE_GRACE: Duration = Duration::from_millis(250);
const EXIT_POLL: Duration = Duration::from_millis(5);

fn exits_within(pid: u32, instance: &str, grace: Deadline) -> bool {
    loop {
        if matches!(
            liveness::identity(pid, instance),
            Identity::Gone | Identity::Replaced
        ) {
            return true;
        }
        if grace.is_expired() {
            return false;
        }
        std::thread::sleep(grace.remaining().min(EXIT_POLL));
    }
}

fn retire(env: &Env<'_>, display: &str, record: &OwnerRecord, deadline: Deadline) {
    let instance = process_facts::instance_token(record.start_ticks);
    let gone = match signal::send(record.pid, &instance, Signal::Term) {
        Ok(Sent::AlreadyGone | Sent::Replaced) => true,
        Ok(Sent::Delivered) => exits_within(record.pid, &instance, deadline.capped(RETIRE_GRACE)),
        Err(_) => false,
    };
    if gone {
        discard(env.record_dir, display, &record.nonce);
    }
}

fn after_abort(
    env: &Env<'_>,
    display: &str,
    prior: Option<u32>,
    deadline: Deadline,
) -> DeliverySemantics {
    let unchanged =
        prior.is_some() && env.server.owner(display, fresh_deadline(deadline)).ok() == Some(prior);
    if unchanged {
        DeliverySemantics::not_delivered()
    } else {
        DeliverySemantics::uncertain()
    }
}

fn start_owner(
    env: &Env<'_>,
    display: &str,
    payload: &Payload,
) -> Result<std::process::Child, AdapterError> {
    let descriptor = payload_file(payload, env.nonce)?;
    protect_lease_descriptor(env.parent_env);
    let spawned = build_command(
        env.helper,
        display,
        env.nonce,
        descriptor.as_raw_fd(),
        env.parent_env,
    )
    .spawn();
    drop(descriptor);
    spawned.map_err(|error| {
        failed(
            format!("The clipboard owner could not start: {error}"),
            DeliverySemantics::not_delivered(),
        )
    })
}

/// Hands the payload to a detached owner and returns once a fresh
/// connection sees that owner offering every target and serving the main
/// target's bytes. A helper that stops
/// without a record may have claimed the selection first, so the earlier
/// clipboard counts as intact only when the same client still holds it.
/// A record is published only after its owner held the selection, so the
/// earlier owners are retired then, whatever the read-back sees.
pub(crate) fn set_with(
    env: &Env<'_>,
    display: &str,
    content: &ClipboardContent,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    let deadline = lease.deadline();
    let payload = payload_of(content).map_err(AdapterError::unsent)?;
    let prior = env
        .server
        .owner(display, deadline)
        .map_err(|fault| fault_error(fault, None))?;
    let earlier = owner_record::records_in(env.record_dir, display, deadline)
        .map_err(|error| record_read_error(error, DeliverySemantics::not_delivered()))?;
    deadline.ensure_remaining().map_err(AdapterError::unsent)?;
    let mut child = start_owner(env, display, &payload)?;
    let mut probe = ChildProbe {
        child: &mut child,
        dir: env.record_dir,
        display,
        nonce: env.nonce,
    };
    let handshake = await_handshake(&mut probe, deadline);
    let claim = Claim::Attempted.recorded(&handshake);
    match handshake {
        Handshake::Ready(_) => {}
        Handshake::Failed(message) | Handshake::Exited(message) => {
            kill_and_reap(&mut child);
            discard(env.record_dir, display, env.nonce);
            let disposition = after_abort(env, display, prior, deadline);
            return Err(failed(
                format!("The clipboard owner stopped without serving the selection: {message}"),
                disposition,
            ));
        }
        Handshake::TimedOut => {
            kill_and_reap(&mut child);
            discard(env.record_dir, display, env.nonce);
            let disposition = after_abort(env, display, prior, deadline);
            return Err(
                AdapterError::timeout("The clipboard owner did not report in time")
                    .with_disposition(disposition),
            );
        }
    };
    if let Err(error) = reap_when_done(child) {
        discard(env.record_dir, display, env.nonce);
        return Err(failed(
            format!("The clipboard owner reaper could not start: {error}"),
            DeliverySemantics::uncertain(),
        ));
    }
    for old in &earlier {
        retire(env, display, old, deadline);
    }
    let claim = claim
        .observe_formats(env.server, display, &payload, deadline)
        .observe_bytes(env.server, display, &payload, deadline);
    if claim != Claim::BytesObserved {
        return Err(unresponsive(
            "The clipboard owner was not seen serving every target and its bytes",
        ));
    }
    Ok(())
}

/// Leaves `CLIPBOARD` unowned, then ends every recorded owner of this
/// display by identity.
pub(crate) fn clear_with(
    env: &Env<'_>,
    display: &str,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    let deadline = lease.deadline();
    env.server
        .release(display, deadline)
        .map_err(|fault| fault_error(fault, None))?;
    let records = owner_record::records_in(env.record_dir, display, deadline)
        .map_err(|error| record_read_error(error, DeliverySemantics::delivered_unverified()))?;
    for record in records {
        retire(env, display, &record, deadline);
    }
    match env.server.owner(display, fresh_deadline(deadline)) {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(unresponsive(
            "Another client took the clipboard again before the clear finished",
        )),
        Err(_) => Err(unresponsive(
            "The clipboard could not be checked after the clear",
        )),
    }
}

fn with_env<T>(
    helper: PathBuf,
    server: &dyn SelectionServer,
    work: impl FnOnce(&Env<'_>) -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    let dir = owner_record::record_dir().ok_or_else(|| {
        failed(
            "The state directory for the clipboard owner is not available",
            DeliverySemantics::not_delivered(),
        )
    })?;
    let nonce = new_nonce();
    let parent_env = |name: &str| std::env::var(name).ok();
    work(&Env {
        helper: &helper,
        record_dir: &dir,
        server,
        parent_env: &parent_env,
        nonce: &nonce,
    })
}

pub(crate) fn set_owned(
    display: &str,
    server: &dyn SelectionServer,
    content: &ClipboardContent,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    with_env(locate_helper()?, server, |env| {
        set_with(env, display, content, lease)
    })
}

pub(crate) fn clear_owned(
    display: &str,
    server: &dyn SelectionServer,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    with_env(PathBuf::new(), server, |env| {
        clear_with(env, display, lease)
    })
}

enum Target {
    X11(String),
    DataControl(String),
    Tools,
}

fn data_control_path(caps: &SessionCapabilities, deadline: Deadline) -> Option<String> {
    let DesktopTransport::Wayland(path) = caps.desktop() else {
        return None;
    };
    Session::connect(path, deadline)?;
    path.to_str().map(str::to_owned)
}

fn routed(
    caps: &SessionCapabilities,
    tools: &ClipboardTools,
    tool: &str,
    deadline: Deadline,
) -> Result<Target, AdapterError> {
    let facts = Facts {
        wl_clipboard_tools: tool_fact(tool, tools.search_path.as_deref()),
        ..Facts::UNREAD
    };
    match route_for(caps, &facts, Intent::Clipboard) {
        Route::X11(display) => Ok(Target::X11(display)),
        Route::WlClipboardTool => {
            Ok(data_control_path(caps, deadline).map_or(Target::Tools, Target::DataControl))
        }
        Route::WlDataControl => data_control_path(caps, deadline)
            .map(Target::DataControl)
            .ok_or_else(super::wayland::tools_missing),
        Route::Unavailable(Refusal::NoDisplay(cause)) => {
            Err(AdapterError::unsent(display_cause_error(&cause)))
        }
        Route::Unavailable(Refusal::ServiceAbsent) | Route::Unknown => {
            data_control_path(caps, deadline)
                .map(Target::DataControl)
                .ok_or_else(super::wayland::tools_missing)
        }
        Route::Unavailable(Refusal::WaylandSession | Refusal::NoGrant)
        | Route::MutterRemoteDesktop
        | Route::VirtualDevices
        | Route::PortalEis
        | Route::PortalScreenshot
        | Route::WlScreenCopy => Err(AdapterError::internal(
            "The clipboard was routed to a service it does not use",
        )),
    }
}

pub(crate) fn get_from(
    caps: &SessionCapabilities,
    tools: &ClipboardTools,
    format: ClipboardFormat,
    deadline: Deadline,
) -> Result<Option<ClipboardContent>, AdapterError> {
    match routed(caps, tools, "wl-paste", deadline)? {
        Target::X11(display) => read_x11(&display, format, deadline),
        Target::DataControl(path) => read_data_control(&path, format, deadline),
        Target::Tools => tools.read(format, deadline),
    }
}

pub(crate) fn set_from(
    caps: &SessionCapabilities,
    tools: &ClipboardTools,
    content: &ClipboardContent,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    match routed(caps, tools, "wl-copy", lease.deadline())? {
        Target::X11(display) => set_owned(&display, &X11Server, content, lease),
        Target::DataControl(path) => set_owned(&path, &DataControlServer, content, lease),
        Target::Tools => tools.set(content, lease),
    }
}

pub(crate) fn clear_from(
    caps: &SessionCapabilities,
    tools: &ClipboardTools,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    match routed(caps, tools, "wl-copy", lease.deadline())? {
        Target::X11(display) => clear_owned(&display, &X11Server, lease),
        Target::DataControl(path) => clear_owned(&path, &DataControlServer, lease),
        Target::Tools => tools.clear(lease),
    }
}

pub(crate) fn get_clipboard(
    caps: &SessionCapabilities,
    format: ClipboardFormat,
    deadline: Deadline,
) -> Result<Option<ClipboardContent>, AdapterError> {
    get_from(caps, &ClipboardTools::from_process(), format, deadline)
}

pub(crate) fn set_clipboard(
    caps: &SessionCapabilities,
    content: &ClipboardContent,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    set_from(caps, &ClipboardTools::from_process(), content, lease)
}

pub(crate) fn clear_clipboard(
    caps: &SessionCapabilities,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    clear_from(caps, &ClipboardTools::from_process(), lease)
}

#[cfg(test)]
#[path = "set_clear_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "set_clear_route_tests.rs"]
mod route_tests;
