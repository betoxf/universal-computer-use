//! The pre-dispatch identity proof for an addressed launch.
//!
//! The AppKit bridge resolves the application the caller addressed by process
//! id and, before anything is sent, asks this module to prove that the id still
//! names that exact process and that the process really is the application
//! whose bundle is about to receive the documents. Every answer other than
//! [`VERIFIED`] refuses the launch with nothing sent.

use std::ffi::{CStr, OsStr, c_char};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::process::process_identity;

/// The addressed process instance is the one the caller named.
pub(crate) const VERIFIED: u8 = 0;
/// The id no longer names the process generation the caller addressed.
pub(crate) const INSTANCE_CHANGED: u8 = 1;
/// The process executable is not inside the bundle that would receive the send.
pub(crate) const EXECUTABLE_OUTSIDE_BUNDLE: u8 = 2;
/// The process, its executable or the bundle could not be read at all.
pub(crate) const IDENTITY_UNREADABLE: u8 = 3;
/// The process advertises a different bundle identifier.
pub(crate) const BUNDLE_ID_MISMATCH: u8 = 4;

/// What an addressed launch expects the live process behind the id to be.
#[derive(Debug)]
pub(crate) struct TargetVerifier {
    pub(crate) instance: String,
    pub(crate) expected_bundle_id: Option<String>,
}

impl TargetVerifier {
    /// Reads the addressed instance out of the request the bridge decodes, so
    /// the proof and the send can never describe different processes.
    pub(crate) fn from_request(request: &[u8]) -> Option<Self> {
        let request: serde_json::Value = serde_json::from_slice(request).ok()?;
        let target = request.get("target")?;
        Some(Self {
            instance: target.get("instance")?.as_str()?.to_owned(),
            expected_bundle_id: target
                .get("expected_bundle_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        })
    }

    /// The proof, in the order that fails closed fastest: the kernel process
    /// generation, then the bundle identifier the application advertises, then
    /// the executable's place inside the bundle it would receive from.
    pub(crate) fn check(
        &self,
        pid: i32,
        bundle_path: *const c_char,
        bundle_id: *const c_char,
    ) -> u8 {
        match process_identity::matches_instance(pid, &self.instance) {
            Ok(true) => {}
            Ok(false) => return INSTANCE_CHANGED,
            Err(_) => return IDENTITY_UNREADABLE,
        }
        if let Some(expected) = self.expected_bundle_id.as_deref() {
            match read_string(bundle_id) {
                Some(advertised) if bundle_id_matches(expected, &advertised) => {}
                _ => return BUNDLE_ID_MISMATCH,
            }
        }
        let Some(bundle) = read_path(bundle_path) else {
            return IDENTITY_UNREADABLE;
        };
        let Some(executable) = executable_path(pid) else {
            return IDENTITY_UNREADABLE;
        };
        if !executable_is_inside(&executable, &bundle) {
            return EXECUTABLE_OUTSIDE_BUNDLE;
        }
        VERIFIED
    }
}

/// Whether `actual` names the same bundle identifier as `expected`. Launch
/// Services reports the identifier in the bundle's own spelling, which a caller
/// may have typed in another case, so the comparison ignores case exactly as
/// the shared application match does.
pub(crate) fn bundle_id_matches(expected: &str, actual: &str) -> bool {
    expected.eq_ignore_ascii_case(actual)
}

/// Whether the running executable lives inside `bundle`. Both sides are
/// canonicalized so a symlinked or aliased path cannot claim a bundle it is not
/// part of, and the bundle itself is never the executable.
pub(crate) fn executable_is_inside(executable: &Path, bundle: &Path) -> bool {
    let Ok(bundle) = bundle.canonicalize() else {
        return false;
    };
    let Ok(executable) = executable.canonicalize() else {
        return false;
    };
    executable != bundle && executable.starts_with(&bundle)
}

fn executable_path(pid: i32) -> Option<PathBuf> {
    let mut buffer = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let capacity = u32::try_from(buffer.len()).ok()?;
    let written = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), capacity) };
    if written <= 0 {
        return None;
    }
    let bytes = &buffer[..usize::try_from(written).ok()?];
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    Some(PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

fn read_path(pointer: *const c_char) -> Option<PathBuf> {
    let bytes = read_bytes(pointer)?;
    Some(PathBuf::from(OsStr::from_bytes(&bytes)))
}

fn read_string(pointer: *const c_char) -> Option<String> {
    String::from_utf8(read_bytes(pointer)?).ok()
}

fn read_bytes(pointer: *const c_char) -> Option<Vec<u8>> {
    if pointer.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
    (!bytes.is_empty()).then(|| bytes.to_vec())
}

#[cfg(test)]
#[path = "launch_target_verifier_tests.rs"]
mod tests;
