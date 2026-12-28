use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(in crate::system) const NAMES_DIR: &str = "agent-desktop-app-names";

/// Text kept in a private directory of the runtime dir, one entry per file
/// stem. A stem names a key and a process instance (`named_stem`,
/// `instance_stem`), so the entry a stopped process left is read back by key.
pub(in crate::system) struct RuntimeTextStore {
    dir: PathBuf,
}

impl RuntimeTextStore {
    pub(in crate::system) fn in_runtime_dir(subdir: &str) -> Option<Self> {
        runtime_subdir(subdir).map(Self::at)
    }

    pub(in crate::system) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(in crate::system) fn remember(&self, stem: &str, text: &str) {
        let path = self.dir.join(stem);
        if read_private_text(&path).is_some_and(|known| known == text) {
            return;
        }
        let _ = write_private_atomically(&self.dir, &path, text.as_bytes());
    }

    pub(in crate::system) fn recall(&self, stem: &str) -> Option<String> {
        read_private_text(&self.dir.join(stem)).filter(|text| !text.is_empty())
    }

    pub(in crate::system) fn forget(&self, stem: &str) {
        let _ = std::fs::remove_file(self.dir.join(stem));
    }

    pub(in crate::system) fn dir(&self) -> &Path {
        &self.dir
    }
}

static NEXT_PENDING: AtomicU64 = AtomicU64::new(0);

const MAX_ENTRY_BYTES: u64 = 64 * 1024;

/// A directory of this name in the runtime directory, or `None` when the
/// session has no runtime directory or it is a symlink, another user's, or
/// open to group or other users: an entry another user could plant there
/// would be trusted on read.
pub(in crate::system) fn runtime_subdir(name: &str) -> Option<PathBuf> {
    runtime_subdir_in(std::env::var_os("XDG_RUNTIME_DIR"), name)
}

pub(crate) fn runtime_subdir_in(named: Option<std::ffi::OsString>, name: &str) -> Option<PathBuf> {
    let runtime = PathBuf::from(named.filter(|dir| !dir.is_empty())?);
    let uid = rustix::process::geteuid().as_raw();
    (runtime.is_absolute()
        && crate::system::overlay::renderer::endpoint::private_directory(&runtime, uid))
    .then(|| runtime.join(name))
}

/// An entry read without following a symlink and only up to a size no real
/// entry reaches.
pub(in crate::system) fn read_private(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_ENTRY_BYTES).then_some(bytes)
}

pub(in crate::system) fn read_private_text(path: &Path) -> Option<String> {
    String::from_utf8(read_private(path)?).ok()
}

fn token(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The file stem of an entry kept for one client and one process instance:
/// the client in hexadecimal and the instance token with every character that
/// is not alphanumeric replaced.
pub(in crate::system) fn instance_stem(client: u32, instance: &str) -> String {
    format!("{client:08x}-{}", token(instance))
}

/// The file stem of an entry kept under a caller-chosen key and one process
/// instance: the key and the instance token with every character that is not
/// alphanumeric replaced.
pub(in crate::system) fn named_stem(key: &str, instance: &str) -> String {
    format!("{}-{}", token(key), token(instance))
}

fn create_pending(path: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    loop {
        let sequence = NEXT_PENDING.fetch_add(1, Ordering::Relaxed);
        let pending = path.with_extension(format!("{}.{sequence}.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&pending)
        {
            Ok(file) => return Ok((pending, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

/// Writes `bytes` to `path` through a pending file beside it that is renamed
/// into place, in a private directory (mode 0700, file 0600). A failed write
/// leaves no pending file behind.
pub(in crate::system) fn write_private_atomically(
    dir: &Path,
    path: &Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let (pending, mut file) = create_pending(path)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| std::fs::rename(&pending, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&pending);
    }
    written
}

#[cfg(test)]
#[path = "app_names_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "runtime_store_tests.rs"]
mod runtime_store_tests;
