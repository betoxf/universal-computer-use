use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use agent_desktop_core::{
    AdapterError, ClipboardContent, ClipboardFormat, Deadline, DeliverySemantics, ErrorCode,
    InteractionLease, MAX_PNG_INPUT_BYTES,
};

use super::formats::{PNG, TEXT_UTF8, URI_LIST};
use super::owner::owner_spawn_spec::protect_lease_descriptor;
use super::payload::payload_of;
use super::targets::{choose_target, present};
use super::wayland_errors::{Failure, classify, failure_error};
use super::x11_read::{fresh_deadline, unresponsive};
use crate::system::process::bounded_command::{self, BoundedCommand, OUTPUT_LIMIT_KIND, RunPolicy};

const COPY: &str = "wl-copy";
const PASTE: &str = "wl-paste";

#[derive(Debug, Clone, Default)]
pub(crate) struct ClipboardTools {
    pub(crate) search_path: Option<OsString>,
}

pub(super) fn tools_missing() -> AdapterError {
    missing_tool("wl-copy and wl-paste")
}

fn missing_tool(name: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::PlatformNotSupported,
        format!("{name} was not found, so the Wayland clipboard cannot be used"),
    )
    .with_suggestion("Install the wl-clipboard package, then try again")
    .with_disposition(DeliverySemantics::not_delivered())
}

fn executable(candidate: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    candidate
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The absolute path of `name` in the absolute entries of `search_path`.
/// A relative entry is skipped so the working directory never supplies a tool.
pub(crate) fn locate(name: &str, search_path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(search_path?)
        .filter(|entry| entry.is_absolute())
        .map(|entry| entry.join(name))
        .find(|candidate| executable(candidate))
}

fn timed_out(delivery: DeliverySemantics) -> AdapterError {
    crate::system::display::display_error::display_cause_error(
        &crate::system::display::display_error::DisplayCause::Silent,
    )
    .with_disposition(delivery)
}

fn not_started(reason: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The Wayland clipboard tool could not start",
    )
    .with_platform_detail(reason)
    .with_disposition(DeliverySemantics::not_delivered())
}

fn over_cap() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The clipboard holds more than the size cap",
    )
    .unsent()
}

enum Ran {
    Done(Vec<u8>),
    Failed(Failure),
}

struct Invocation {
    program: PathBuf,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
}

fn limit_kind(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?.get("kind")?.as_str()
}

impl ClipboardTools {
    pub(crate) fn from_process() -> Self {
        Self {
            search_path: std::env::var_os("PATH"),
        }
    }

    fn tool(&self, name: &str) -> Result<PathBuf, AdapterError> {
        locate(name, self.search_path.as_deref()).ok_or_else(|| missing_tool(name))
    }

    fn run(
        &self,
        invocation: Invocation,
        deadline: Deadline,
        unknown: DeliverySemantics,
    ) -> Result<Ran, AdapterError> {
        let command = BoundedCommand {
            program: invocation.program,
            args: invocation.args,
            env: std::env::vars_os().collect(),
            working_dir: PathBuf::from("/"),
            deadline,
            stdin: invocation.stdin,
            policy: RunPolicy::filed(MAX_PNG_INPUT_BYTES),
        };
        let output = bounded_command::run(&command).map_err(|error| {
            if limit_kind(&error) == Some(OUTPUT_LIMIT_KIND) {
                over_cap()
            } else if error.code == ErrorCode::Timeout {
                timed_out(unknown)
            } else if error.disposition == DeliverySemantics::not_delivered() {
                not_started(&error.message)
            } else {
                AdapterError::new(
                    ErrorCode::ActionFailed,
                    "The Wayland clipboard tool did not finish cleanly",
                )
                .with_platform_detail(error.message)
                .with_disposition(unknown)
            }
        })?;
        match output.status {
            Some(0) => Ok(Ran::Done(output.stdout)),
            _ => Ok(Ran::Failed(classify(&String::from_utf8_lossy(
                &output.stderr_tail,
            )))),
        }
    }

    fn list_types(&self, deadline: Deadline) -> Result<Option<Vec<String>>, AdapterError> {
        let invocation = Invocation {
            program: self.tool(PASTE)?,
            args: vec!["--list-types".into()],
            stdin: None,
        };
        match self.run(invocation, deadline, DeliverySemantics::not_delivered())? {
            Ran::Done(stdout) => Ok(Some(
                String::from_utf8_lossy(&stdout)
                    .lines()
                    .map(str::to_owned)
                    .collect(),
            )),
            Ran::Failed(Failure::Empty) => Ok(None),
            Ran::Failed(failure) => {
                Err(failure_error(&failure, DeliverySemantics::not_delivered()))
            }
        }
    }

    pub(crate) fn read(
        &self,
        format: ClipboardFormat,
        deadline: Deadline,
    ) -> Result<Option<ClipboardContent>, AdapterError> {
        let Some(offered) = self.list_types(deadline)? else {
            return Ok(None);
        };
        let Some(wanted) = choose_target(&offered, format) else {
            return Ok(None);
        };
        let Some(bytes) = self.paste(wanted.target_name(), deadline)? else {
            return Ok(None);
        };
        present(&wanted, bytes, AdapterError::unsent)
    }

    fn paste(&self, mime: &str, deadline: Deadline) -> Result<Option<Vec<u8>>, AdapterError> {
        let invocation = Invocation {
            program: self.tool(PASTE)?,
            args: vec!["--no-newline".into(), "--type".into(), mime.into()],
            stdin: None,
        };
        match self.run(invocation, deadline, DeliverySemantics::not_delivered())? {
            Ran::Done(bytes) => Ok(Some(bytes)),
            Ran::Failed(Failure::Empty | Failure::TypeUnavailable) => Ok(None),
            Ran::Failed(failure) => {
                Err(failure_error(&failure, DeliverySemantics::not_delivered()))
            }
        }
    }

    fn mime_and_bytes(content: &ClipboardContent) -> Result<(&'static str, Vec<u8>), AdapterError> {
        let mime = match content {
            ClipboardContent::Text(_) => TEXT_UTF8,
            ClipboardContent::Image(_) => PNG,
            ClipboardContent::FileUrls(_) => URI_LIST,
        };
        let payload = payload_of(content).map_err(AdapterError::unsent)?;
        let target = payload
            .targets
            .into_iter()
            .find(|target| target.name == mime)
            .ok_or_else(|| AdapterError::internal("The clipboard payload lacks its main type"))?;
        Ok((mime, target.bytes))
    }

    fn write(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        let invocation = Invocation {
            program: self.tool(COPY)?,
            args,
            stdin,
        };
        protect_lease_descriptor(&|name| std::env::var(name).ok());
        match self.run(invocation, deadline, DeliverySemantics::uncertain())? {
            Ran::Done(_) => Ok(()),
            Ran::Failed(failure) => Err(failure_error(&failure, DeliverySemantics::uncertain())),
        }
    }

    pub(crate) fn set(
        &self,
        content: &ClipboardContent,
        lease: &InteractionLease,
    ) -> Result<(), AdapterError> {
        let deadline = lease.deadline();
        let (mime, bytes) = Self::mime_and_bytes(content)?;
        self.tool(COPY)?;
        self.tool(PASTE)?;
        self.write(
            vec!["--type".into(), mime.into()],
            Some(bytes.clone()),
            deadline,
        )?;
        match self.paste(mime, fresh_deadline(deadline)) {
            Ok(Some(served)) if served == bytes => Ok(()),
            _ => Err(unresponsive(
                "The Wayland clipboard was not seen serving the new content",
            )),
        }
    }

    pub(crate) fn clear(&self, lease: &InteractionLease) -> Result<(), AdapterError> {
        let deadline = lease.deadline();
        self.tool(PASTE)?;
        self.write(vec!["--clear".into()], None, deadline)?;
        match self.list_types(fresh_deadline(deadline)) {
            Ok(None) => Ok(()),
            _ => Err(unresponsive(
                "The Wayland clipboard was not seen empty after the clear",
            )),
        }
    }
}

#[cfg(test)]
#[path = "wayland_tests.rs"]
mod tests;
