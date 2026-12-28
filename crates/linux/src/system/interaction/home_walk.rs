use std::collections::VecDeque;
use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

pub(super) const LOCK_DIR_NAME: &str = ".agent-desktop";
const MAX_SYMLINK_HOPS: u32 = 16;
const MAX_SYMLINK_TARGET: usize = 4096 * 4;
const PATH_FLAGS: libc::c_int =
    libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
const READ_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// A validated lock root under the passwd home, with `.agent-desktop` held
/// open so no path component can be swapped before the lease opens its file.
#[derive(Debug)]
pub(super) struct AnchoredRoot {
    pub(super) path: PathBuf,
    pub(super) lock_dir: OwnedFd,
}

/// Anchors the passwd home from `/` one component at a time, creates or
/// validates `.agent-desktop` inside it, and returns the canonical path it
/// walked together with the verified directory descriptor.
pub(super) fn anchored_lock_root(home: &Path, uid: u32) -> Result<AnchoredRoot, String> {
    let (home_fd, home_path) = walk_home(home, uid)?;
    let lock_dir = ensure_lock_dir_at(home_fd.as_raw_fd(), uid)?;
    Ok(AnchoredRoot {
        path: home_path.join(LOCK_DIR_NAME),
        lock_dir,
    })
}

fn walk_home(home: &Path, uid: u32) -> Result<(OwnedFd, PathBuf), String> {
    let mut pending = checked_components(home)?;
    let mut dir =
        open_descriptor(unsafe { libc::openat(libc::AT_FDCWD, c"/".as_ptr(), PATH_FLAGS) })?;
    let mut current = PathBuf::from("/");
    let mut hops = 0;
    while let Some(name) = pending.pop_front() {
        let last = pending.is_empty();
        let site = current.join(&name);
        let opened = match open_at(dir.as_raw_fd(), &name, &site, PATH_FLAGS) {
            Ok(opened) => opened,
            Err(err) => {
                let link = stat_at(dir.as_raw_fd(), &name, &site)?;
                if !is_symlink(&link) {
                    return Err(format!("Could not open {}: {err}", site.display()));
                }
                if last {
                    return Err(format!(
                        "Passwd home {} is a symlink; the lock root needs a real directory",
                        site.display()
                    ));
                }
                if link.st_uid != 0 {
                    return Err(format!(
                        "Passwd home ancestor {} is a symlink that root does not own",
                        site.display()
                    ));
                }
                hops += 1;
                if hops > MAX_SYMLINK_HOPS {
                    return Err(format!(
                        "Passwd home {} resolves through more than {MAX_SYMLINK_HOPS} symlinks",
                        site.display()
                    ));
                }
                let target = read_link_at(dir.as_raw_fd(), &name, &site)?;
                let (mut parts, absolute) = link_parts(&target, &site)?;
                if absolute {
                    dir = open_descriptor(unsafe {
                        libc::openat(libc::AT_FDCWD, c"/".as_ptr(), PATH_FLAGS)
                    })?;
                    current = PathBuf::from("/");
                }
                parts.append(&mut pending);
                pending = parts;
                continue;
            }
        };
        let stat = fstat(opened.as_raw_fd(), &site)?;
        if last {
            if let Some(detail) = home_refusal(&stat, uid, &site) {
                return Err(detail);
            }
            return Ok((opened, current.join(&name)));
        }
        if let Some(detail) = ancestor_refusal(&stat, uid, &site) {
            return Err(detail);
        }
        dir = opened;
        current = site;
    }
    Err(format!(
        "Passwd home {} has no directory below the root",
        home.display()
    ))
}

fn checked_components(home: &Path) -> Result<VecDeque<OsString>, String> {
    if home.is_absolute() {
        let mut parts = VecDeque::new();
        for component in home.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => parts.push_back(name.to_owned()),
                _ => return Err(not_clean(home)),
            }
        }
        if !parts.is_empty() {
            return Ok(parts);
        }
    }
    Err(not_clean(home))
}

/// Rejects a symlink target that climbs with `..`, and reports whether it is
/// absolute, so the walk can restart from `/` or stay beside the link.
pub(super) fn link_parts(target: &Path, site: &Path) -> Result<(VecDeque<OsString>, bool), String> {
    let mut parts = VecDeque::new();
    for component in target.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => parts.push_back(name.to_owned()),
            _ => {
                return Err(format!(
                    "Symlink {} points through a parent directory; the lock root cannot anchor it",
                    site.display()
                ));
            }
        }
    }
    Ok((parts, target.is_absolute()))
}

fn not_clean(home: &Path) -> String {
    format!(
        "Passwd home {} is not a clean absolute path; fix the account's home directory",
        home.display()
    )
}

fn home_refusal(stat: &libc::stat, uid: u32, site: &Path) -> Option<String> {
    if !is_dir(stat) {
        return Some(format!("Passwd home {} is not a directory", site.display()));
    }
    if stat.st_uid != uid {
        return Some(format!(
            "Passwd home {} is owned by uid {}, not {uid}",
            site.display(),
            stat.st_uid
        ));
    }
    shared_write(stat).then(|| {
        format!(
            "Passwd home {} is writable by group or other users",
            site.display()
        )
    })
}

fn ancestor_refusal(stat: &libc::stat, uid: u32, site: &Path) -> Option<String> {
    if !is_dir(stat) {
        return Some(format!(
            "Passwd home ancestor {} is not a directory",
            site.display()
        ));
    }
    if stat.st_uid == 0 {
        return (shared_write(stat) && !is_sticky(stat)).then(|| {
            format!(
                "Passwd home ancestor {} is writable by group or other users without a sticky bit",
                site.display()
            )
        });
    }
    if stat.st_uid != uid {
        return Some(format!(
            "Passwd home ancestor {} is owned by uid {}",
            site.display(),
            stat.st_uid
        ));
    }
    shared_write(stat).then(|| {
        format!(
            "Passwd home ancestor {} is writable by group or other users",
            site.display()
        )
    })
}

fn ensure_lock_dir_at(home: RawFd, uid: u32) -> Result<OwnedFd, String> {
    let name =
        CString::new(LOCK_DIR_NAME).map_err(|_| "the lock directory has a NUL".to_owned())?;
    if unsafe { libc::mkdirat(home, name.as_ptr(), 0o700) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(format!("Could not create the lock root: {err}"));
        }
    }
    let site = Path::new(LOCK_DIR_NAME);
    let opened = open_at(home, OsStr::new(LOCK_DIR_NAME), site, PATH_FLAGS)
        .map_err(|err| format!("Lock root {LOCK_DIR_NAME} is not a real directory: {err}"))?;
    let stat = fstat(opened.as_raw_fd(), site)?;
    if !is_dir(&stat) || stat.st_uid != uid || shared_write(&stat) {
        return Err(format!(
            "Lock root {LOCK_DIR_NAME} is not a directory only you own and write; remove it and retry"
        ));
    }
    if stat.st_mode & 0o077 != 0 {
        let readable = open_at(home, OsStr::new(LOCK_DIR_NAME), site, READ_FLAGS)?;
        if unsafe { libc::fchmod(readable.as_raw_fd(), 0o700) } != 0 {
            return Err(format!(
                "Could not make the lock root {LOCK_DIR_NAME} private: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(opened)
}

fn open_at(dir: RawFd, name: &OsStr, site: &Path, flags: libc::c_int) -> Result<OwnedFd, String> {
    open_descriptor(unsafe { libc::openat(dir, c_name(name, site)?.as_ptr(), flags) })
}

fn open_descriptor(raw: RawFd) -> Result<OwnedFd, String> {
    if raw < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

fn read_link_at(dir: RawFd, name: &OsStr, site: &Path) -> Result<PathBuf, String> {
    let name = c_name(name, site)?;
    let mut buf = vec![0u8; 256];
    loop {
        let len =
            unsafe { libc::readlinkat(dir, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if len < 0 {
            return Err(inspect_error(site));
        }
        let len = len as usize;
        if len < buf.len() {
            buf.truncate(len);
            return Ok(PathBuf::from(OsString::from_vec(buf)));
        }
        if buf.len() >= MAX_SYMLINK_TARGET {
            return Err(format!("Symlink {} target is too long", site.display()));
        }
        buf.resize(buf.len() * 2, 0);
    }
}

fn stat_at(dir: RawFd, name: &OsStr, site: &Path) -> Result<libc::stat, String> {
    let name = c_name(name, site)?;
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(inspect_error(site));
    }
    Ok(stat)
}

fn fstat(fd: RawFd, site: &Path) -> Result<libc::stat, String> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(inspect_error(site));
    }
    Ok(stat)
}

fn inspect_error(site: &Path) -> String {
    format!(
        "Could not inspect {}: {}",
        site.display(),
        std::io::Error::last_os_error()
    )
}

fn c_name(name: &OsStr, site: &Path) -> Result<CString, String> {
    CString::new(name.as_bytes())
        .map_err(|_| format!("{} has a NUL in one path component", site.display()))
}

fn is_dir(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFDIR
}

fn is_symlink(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFLNK
}

fn is_sticky(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_ISVTX != 0
}

fn shared_write(stat: &libc::stat) -> bool {
    stat.st_mode & 0o022 != 0
}
