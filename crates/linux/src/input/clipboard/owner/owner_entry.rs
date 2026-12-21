use std::fs::File;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};

use agent_desktop_core::MAX_PNG_INPUT_BYTES;

use super::owner_data_control::{self, DataOwner, is_wayland_key};
use super::owner_files;
use super::owner_record::{self, OwnerRecord};
use super::owner_serve::serve;
use super::owner_wire::{Claimed, claim};
use crate::input::clipboard::data_control::window_of;
use crate::input::clipboard::payload::{GENERATION, Payload, unframe};

pub(crate) const MARKER_ENV: &str = "AGENT_DESKTOP_SELECTION_OWNER";
pub(crate) const BUILD_IDENTITY_ENV: &str = "AGENT_DESKTOP_SELECTION_BUILD";
pub(crate) const PAYLOAD_FD_ENV: &str = "AGENT_DESKTOP_SELECTION_PAYLOAD_FD";
pub(crate) const DISPLAY_ENV: &str = "AGENT_DESKTOP_SELECTION_DISPLAY";
pub(crate) const NONCE_ENV: &str = "AGENT_DESKTOP_SELECTION_NONCE";

const EXIT_OK: i32 = 0;
const EXIT_FAILED: i32 = 1;
const EXIT_USAGE: i32 = 2;

/// The identity a helper shares with the library that spawns it. A helper
/// left beside a newer library carries another one and refuses to run.
pub(crate) fn build_identity() -> String {
    format!("{}:{}", env!("CARGO_PKG_VERSION"), GENERATION)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OwnerEnv {
    pub(crate) marker: Option<String>,
    pub(crate) build: Option<String>,
    pub(crate) payload_fd: Option<String>,
    pub(crate) display: Option<String>,
    pub(crate) nonce: Option<String>,
}

impl OwnerEnv {
    fn from_process() -> Self {
        let read = |name: &str| std::env::var(name).ok();
        Self {
            marker: read(MARKER_ENV),
            build: read(BUILD_IDENTITY_ENV),
            payload_fd: read(PAYLOAD_FD_ENV),
            display: read(DISPLAY_ENV),
            nonce: read(NONCE_ENV),
        }
    }

    fn is_for_this_build(&self) -> bool {
        self.marker.as_deref() == Some(GENERATION.to_string().as_str())
            && self.build.as_deref() == Some(build_identity().as_str())
    }
}

/// What the helper's `main` calls. An absent or foreign marker, or another
/// build identity, is a usage error that never reaches the X server.
pub fn run_from_env() -> i32 {
    if std::env::var_os(crate::system::permissions::consent_helper::MARKER_ENV).is_some() {
        return crate::system::permissions::consent_helper::run_from_env();
    }
    let env = OwnerEnv::from_process();
    if env.is_for_this_build() {
        run_owner(env)
    } else {
        EXIT_USAGE
    }
}

fn start_session() -> Result<(), String> {
    rustix::process::setsid()
        .map(|_| ())
        .map_err(|error| format!("the owner could not start its own session: {error}"))
}

fn fail(env: &OwnerEnv, message: &str) -> i32 {
    if let (Some(dir), Some(display), Some(nonce)) = (
        owner_record::record_dir(),
        env.display.as_deref(),
        env.nonce.as_deref(),
    ) {
        let _ = owner_record::publish_failure(&dir, display, nonce, message);
    }
    EXIT_FAILED
}

enum Held {
    X11(Box<Claimed>),
    DataControl(Box<DataOwner>),
}

impl Held {
    fn claim(display: &str, payload: &Payload, nonce: &str) -> Result<Self, String> {
        if is_wayland_key(display) {
            owner_data_control::claim(display, payload, nonce)
                .map(|owner| Self::DataControl(Box::new(owner)))
        } else {
            claim(display, payload).map(|claimed| Self::X11(Box::new(claimed)))
        }
    }

    fn window(&self, nonce: &str) -> u32 {
        match self {
            Self::X11(claimed) => claimed.window,
            Self::DataControl(_) => window_of(nonce),
        }
    }

    fn serve(&mut self) {
        match self {
            Self::X11(claimed) => serve(&mut claimed.wire, &claimed.answerer, claimed.chunk_bytes),
            Self::DataControl(owner) => owner.serve(),
        }
    }
}

fn run_owner(env: OwnerEnv) -> i32 {
    let (Some(display), Some(nonce)) = (env.display.clone(), env.nonce.clone()) else {
        return EXIT_USAGE;
    };
    let Some(dir) = owner_record::record_dir() else {
        return EXIT_FAILED;
    };
    if !owner_record::valid_nonce(&nonce) {
        return EXIT_USAGE;
    }
    if let Err(message) = start_session() {
        return fail(&env, &message);
    }
    if let Err(error) = owner_files::ensure_private_dir(&dir) {
        return fail(
            &env,
            &format!("the owner record storage is not usable: {error}"),
        );
    }
    let payload = match read_payload(env.payload_fd.as_deref()) {
        Ok(payload) => payload,
        Err(message) => return fail(&env, &message),
    };
    let mut held = match Held::claim(&display, &payload, &nonce) {
        Ok(held) => held,
        Err(message) => return fail(&env, &message),
    };
    let pid = std::process::id();
    let Some(start_ticks) = owner_record::start_ticks_of(pid) else {
        return fail(&env, "the owner could not read its own start time");
    };
    let record = OwnerRecord {
        pid,
        start_ticks,
        display: owner_record::normalise_display(&display),
        window: held.window(&nonce),
        nonce,
    };
    if let Err(error) = owner_record::publish(&dir, &record) {
        return fail(
            &env,
            &format!("the owner record could not be written: {error}"),
        );
    }
    held.serve();
    owner_record::remove_own(&dir, &record);
    EXIT_OK
}

const LOWEST_INHERITED_FD: i32 = 3;
const TARGETS_PER_PAYLOAD: usize = 4;
const FRAMING_HEADROOM: usize = 1024 * 1024;

fn read_cap() -> u64 {
    (MAX_PNG_INPUT_BYTES * TARGETS_PER_PAYLOAD + FRAMING_HEADROOM) as u64
}

/// Takes ownership of the descriptor the setter inherited into this process.
/// Only a number above the standard streams that names an open descriptor is
/// adopted, and adopting it makes this the one place that closes it.
fn adopt(number: i32) -> Result<OwnedFd, String> {
    if number < LOWEST_INHERITED_FD {
        return Err(format!(
            "the payload descriptor {number} is not an inherited one"
        ));
    }
    std::fs::metadata(format!("/proc/self/fd/{number}"))
        .map_err(|_| format!("the payload descriptor {number} is not open"))?;
    Ok(unsafe { OwnedFd::from_raw_fd(number) })
}

/// Reads the whole payload from the inherited anonymous file and closes the
/// descriptor before returning, so the owner holds one copy of the data.
pub(crate) fn read_payload(descriptor: Option<&str>) -> Result<Payload, String> {
    let text = descriptor.ok_or("no payload descriptor was passed")?;
    let number: i32 = text
        .parse()
        .map_err(|_| format!("the payload descriptor {text:?} is not a number"))?;
    let owned = adopt(number)?;
    let mut file = File::open(format!("/proc/self/fd/{number}"))
        .map_err(|error| format!("the payload could not be reopened: {error}"))?;
    drop(owned);
    let mut bytes = Vec::new();
    file.by_ref()
        .take(read_cap() + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("the payload could not be read: {error}"))?;
    if bytes.len() as u64 > read_cap() {
        return Err("the payload is over the size cap".to_owned());
    }
    unframe(&bytes).map_err(|error| error.message)
}

#[cfg(test)]
#[path = "owner_entry_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "owner_payload_tests.rs"]
mod owner_payload_tests;
