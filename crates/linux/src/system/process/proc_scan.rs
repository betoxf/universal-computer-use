use std::collections::HashSet;

use agent_desktop_core::{AdapterError, Deadline, ProcessIdentity};

use super::process_facts;
use super::process_lookup::Lookup;
use crate::system::app::app_alias::current_index;
use crate::system::app::app_name::{aliases_in, app_name};

const BUS_VARIABLE: &str = "DBUS_SESSION_BUS_ADDRESS";
const STARTER_VARIABLE: &str = "DBUS_STARTER_ADDRESS";
const RUNTIME_VARIABLE: &str = "XDG_RUNTIME_DIR";

/// What names this session: its session bus and its runtime directory. A
/// process of another session, even of the same user, carries other values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::system) struct SessionKey {
    bus: Option<String>,
    runtime: Option<String>,
}

impl SessionKey {
    pub(in crate::system) fn of_this_process() -> Self {
        Self {
            bus: std::env::var(BUS_VARIABLE).ok().filter(|v| !v.is_empty()),
            runtime: std::env::var(RUNTIME_VARIABLE)
                .ok()
                .filter(|v| !v.is_empty()),
        }
    }

    /// Whether a process with this environment belongs to the session. A
    /// process whose environment cannot be read does not. When this process
    /// itself names neither, there is no session to tell apart.
    pub(in crate::system) fn owns(&self, environ: Option<&[u8]>) -> bool {
        if self.bus.is_none() && self.runtime.is_none() {
            return true;
        }
        let Some(environ) = environ else {
            return false;
        };
        environ
            .split(|byte| *byte == 0)
            .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
            .any(|(name, value)| match name {
                BUS_VARIABLE | STARTER_VARIABLE => self.bus.as_deref() == Some(value),
                RUNTIME_VARIABLE => self.runtime.as_deref() == Some(value),
                _ => false,
            })
    }
}

/// A running process of this session whose `comm`, executable basename or
/// desktop entry name is `query`, found by scanning `/proc`: its process id
/// and `comm`. A process of another session never matches.
pub(crate) fn find_running(query: &str) -> Option<(u32, String)> {
    find_with_environ(query, &SessionKey::of_this_process(), &|pid| {
        std::fs::read(format!("/proc/{pid}/environ")).ok()
    })
}

fn find_with_environ(
    query: &str,
    session: &SessionKey,
    environ_of: &dyn Fn(u32) -> Option<Vec<u8>>,
) -> Option<(u32, String)> {
    let index = current_index();
    std::fs::read_dir("/proc")
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
        .find_map(|pid| {
            if (session.bus.is_some() || session.runtime.is_some())
                && !session.owns(environ_of(pid).as_deref())
            {
                return None;
            }
            let facts = process_facts::read(pid)?;
            let matched = crate::system::registry::registry_app::exact(query).admits(
                &agent_desktop_core::AppInfo {
                    name: app_name(&facts),
                    pid: pid.into(),
                    bundle_id: None,
                    process_instance: None,
                    presentation: None,
                    aliases: aliases_in(&index, &facts),
                },
            );
            matched.then(|| (pid, facts.comm.clone()))
        })
}

pub(crate) fn owns_listener(
    process: &ProcessIdentity,
    port: u16,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    match process_facts::lookup(process.pid.get()) {
        Lookup::Found(facts)
            if super::process_instance::same_run(&facts.instance, &process.instance) => {}
        Lookup::Found(_) | Lookup::Gone => return Ok(false),
        Lookup::Unreadable => {
            return Err(AdapterError::internal("process identity could not be read"));
        }
    }
    let inodes = listening_inodes(port)?;
    if inodes.is_empty() {
        return Ok(false);
    }
    holds_inode(
        process.pid.get(),
        &inodes,
        || AdapterError::internal("process file descriptors could not be read"),
        || {
            deadline
                .is_expired()
                .then(|| AdapterError::timeout("Checking the DevTools listener owner"))
        },
    )
}

/// Whether the process holds a descriptor on one of `inodes`. `unreadable`
/// names a descriptor table that cannot be read, and `stop` ends the scan with
/// its error when it answers one before the next descriptor.
pub(super) fn holds_inode(
    pid: u32,
    inodes: &HashSet<String>,
    unreadable: impl Fn() -> AdapterError,
    stop: impl Fn() -> Option<AdapterError>,
) -> Result<bool, AdapterError> {
    if super::foreign::token(pid).is_some() {
        return Err(unreadable());
    }
    let fds = std::fs::read_dir(format!("/proc/{pid}/fd")).map_err(|_| unreadable())?;
    for fd in fds {
        if let Some(error) = stop() {
            return Err(error);
        }
        let fd = fd.map_err(|_| unreadable())?;
        match std::fs::read_link(fd.path()) {
            Ok(target) if inodes.contains(target.to_string_lossy().as_ref()) => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unreadable()),
        }
    }
    Ok(false)
}

fn listening_inodes(port: u16) -> Result<HashSet<String>, AdapterError> {
    let mut inodes = HashSet::new();
    let contents = std::fs::read_to_string("/proc/net/tcp")
        .map_err(|_| AdapterError::internal("the TCP socket table could not be read"))?;
    for line in contents.lines().skip(1) {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.get(3) != Some(&"0A") || !is_loopback(fields.get(1), port) {
            continue;
        }
        if let Some(inode) = fields.get(9)
            && !inode.is_empty()
        {
            inodes.insert(format!("socket:[{inode}]"));
        }
    }
    Ok(inodes)
}

fn is_loopback(address: Option<&&str>, port: u16) -> bool {
    let Some((address, raw_port)) = address.and_then(|value| value.rsplit_once(':')) else {
        return false;
    };
    let Ok(raw_port) = u16::from_str_radix(raw_port, 16) else {
        return false;
    };
    raw_port == port && address == "0100007F"
}

#[cfg(test)]
#[path = "proc_scan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tcp_listener_tests.rs"]
mod tcp_listener_tests;
