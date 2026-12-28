use std::path::{Path, PathBuf};

use crate::input::wayland::eis::valid_token;
use crate::system::app::app_names::{runtime_subdir, write_private_atomically};

const DIRECTORY: &str = "agent-desktop-portal";
const FILE: &str = "remote-desktop-restore-token";

/// The private directory that keeps the restore token the portal issued for
/// the last approved RemoteDesktop request.
pub(crate) fn token_dir() -> Option<PathBuf> {
    runtime_subdir(DIRECTORY)
}

pub(crate) fn read_in(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(FILE)).ok()?;
    let token = text.trim();
    valid_token(token).then(|| token.to_owned())
}

pub(crate) fn write_in(dir: &Path, token: &str) -> std::io::Result<()> {
    if !valid_token(token) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the restore token has characters outside the token alphabet",
        ));
    }
    write_private_atomically(dir, &dir.join(FILE), token.as_bytes())
}

/// A private file of the token directory under another name.
pub(crate) fn write_named(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    write_private_atomically(dir, &dir.join(name), bytes)
}

#[cfg(test)]
#[path = "grant_token_tests.rs"]
mod tests;
