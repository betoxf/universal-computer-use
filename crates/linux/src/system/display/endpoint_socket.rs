//! The kernel's table of unix sockets, read as the exact bytes it prints, the
//! verified open of a socket file, and the pid the kernel attests on a live
//! connection to one.
//!
//! A row names an abstract socket with a leading `@`, so only a row whose name
//! starts with `/` can be the file a session names, and that name is compared
//! byte for byte. A record ends at `\n` alone: a carriage return is part of a
//! name, not a terminator, and splitting on whitespace would fold repeated
//! spaces and tabs of a real path into one.

use std::collections::{HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{CWD, FileType, Mode, OFlags, fstat, openat, readlinkat};
use rustix::io::Errno;

const LISTENING: u32 = 0x0001_0000;
const COLUMNS_BEFORE_PATH: usize = 7;
const FLAGS: usize = 3;
const INODE: usize = 6;

/// The most symlinked directories a session path may pass through. A path that
/// needs more is refused rather than followed further.
const MAX_SYMLINK_HOPS: usize = 16;

/// The pid the kernel attests at the other end of `socket`. A pid that is not
/// positive is no pid, so it is refused rather than folded into a positive one.
pub(crate) fn attested_pid(socket: impl AsFd) -> Option<u32> {
    let credentials = rustix::net::sockopt::socket_peercred(socket).ok()?;
    u32::try_from(credentials.pid.as_raw_nonzero().get()).ok()
}

/// Opens the socket file `path` names, or `None` when it is not one. Every
/// directory on the way is opened relative to the one before it and never
/// through a symlink, except a symlinked directory owned by root such as
/// `/var/run`, and the entry itself is opened without following it at all, so
/// the descriptor names the very inode that was verified and a later
/// connection through it cannot be moved to another file.
pub(crate) fn open_socket(path: &Path) -> Option<OwnedFd> {
    if !path.is_absolute() {
        return None;
    }
    let mut steps = steps_of(path)?;
    let mut dir = root()?;
    let mut hops = 0;
    loop {
        let name = steps.pop_front()?;
        if steps.is_empty() {
            return socket_entry(&dir, &name);
        }
        match open_directory(&dir, &name) {
            Ok(next) => dir = next,
            Err(Errno::LOOP | Errno::NOTDIR) => {
                hops += 1;
                if hops > MAX_SYMLINK_HOPS {
                    return None;
                }
                let target = root_owned_target(&dir, &name)?;
                if target.is_absolute() {
                    dir = root()?;
                }
                let mut expanded = steps_of(&target)?;
                if expanded.is_empty() {
                    return None;
                }
                expanded.append(&mut steps);
                steps = expanded;
            }
            Err(_) => return None,
        }
    }
}

/// The socket file `name` in `dir`, pinned without following a symlink and
/// verified by its own mode, which a symlink can never satisfy.
fn socket_entry(dir: &OwnedFd, name: &OsStr) -> Option<OwnedFd> {
    let fd = pin_entry(dir, name)?;
    let stat = fstat(&fd).ok()?;
    (FileType::from_raw_mode(stat.st_mode) == FileType::Socket).then_some(fd)
}

/// `name` in `dir`, pinned so the descriptor names exactly the inode a later
/// read examines, and never a symlink standing in for it.
fn pin_entry(dir: &OwnedFd, name: &OsStr) -> Option<OwnedFd> {
    openat(
        dir,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
}

fn open_directory(dir: impl AsFd, name: &OsStr) -> Result<OwnedFd, Errno> {
    openat(
        dir,
        name,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

fn root() -> Option<OwnedFd> {
    open_directory(CWD, OsStr::new("/")).ok()
}

/// The target of `name` in `dir` when that entry is a symlink owned by root:
/// the one kind of link a session path may pass through, as `/var/run` is. The
/// entry is pinned once and both facts and the target are read from that one
/// descriptor, so the link cannot be swapped between the check and the read.
fn root_owned_target(dir: &OwnedFd, name: &OsStr) -> Option<PathBuf> {
    let link = pin_entry(dir, name)?;
    let stat = fstat(&link).ok()?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Symlink || stat.st_uid != 0 {
        return None;
    }
    let target = readlinkat(&link, "", Vec::new()).ok()?;
    Some(PathBuf::from(
        OsStr::from_bytes(target.to_bytes()).to_os_string(),
    ))
}

/// The components of `path` below the root, or `None` for a path that is not
/// absolute or climbs with `..`.
fn steps_of(path: &Path) -> Option<VecDeque<OsString>> {
    let mut steps = VecDeque::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => steps.push_back(name.to_os_string()),
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    Some(steps)
}

/// The inodes of the sockets listening on the socket file at `path`.
pub(crate) fn listening_inodes(table: &[u8], path: &Path) -> HashSet<String> {
    let wanted = path.as_os_str().as_bytes();
    rows(table)
        .filter(|row| row.listens_on(wanted))
        .filter_map(|row| Some(format!("socket:[{}]", std::str::from_utf8(row.inode).ok()?)))
        .collect()
}

/// Whether the table names a listener on the socket file at `path`.
pub(crate) fn is_listening(table: &[u8], path: &Path) -> bool {
    let wanted = path.as_os_str().as_bytes();
    rows(table).any(|row| row.listens_on(wanted))
}

impl Row<'_> {
    fn listens_on(&self, path: &[u8]) -> bool {
        self.flags & LISTENING != 0 && self.name == path
    }
}

/// One row of the table: the flags the socket is bound with, its inode and the
/// exact bytes of the name it is bound to.
struct Row<'a> {
    flags: u32,
    inode: &'a [u8],
    name: &'a [u8],
}

/// The rows of the table that name a filesystem socket, header excluded.
fn rows(table: &[u8]) -> impl Iterator<Item = Row<'_>> {
    table
        .split(|byte| *byte == b'\n')
        .skip(1)
        .filter_map(row_of)
}

/// The row `line` spells, or `None` for a row that names no filesystem socket.
fn row_of(line: &[u8]) -> Option<Row<'_>> {
    let mut rest = line;
    let mut columns: [&[u8]; COLUMNS_BEFORE_PATH] = [&[]; COLUMNS_BEFORE_PATH];
    for column in &mut columns {
        *column = next_column(&mut rest)?;
    }
    let name = rest.strip_prefix(b" ")?;
    let flags = u32::from_str_radix(std::str::from_utf8(columns[FLAGS]).ok()?, 16).ok()?;
    name.starts_with(b"/").then_some(Row {
        flags,
        inode: columns[INODE],
        name,
    })
}

/// The next whitespace-delimited column of `line`, leaving `rest` at the
/// whitespace that follows it.
fn next_column<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let start = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
    *rest = &rest[start..];
    let end = rest.iter().position(u8::is_ascii_whitespace)?;
    let column = &rest[..end];
    *rest = &rest[end..];
    Some(column)
}

#[cfg(test)]
#[path = "endpoint_socket_tests.rs"]
mod tests;
