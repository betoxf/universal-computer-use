#!/usr/bin/env python3
import ctypes
import fcntl
import os
import pwd
import stat
import subprocess
import sys


LEASE_FD_ENV = "AGENT_DESKTOP_INTERACTION_LEASE_FD"
SANDBOX_GUEST_ENV = "AGENT_DESKTOP_SANDBOX_GUEST"
XDG_RUNTIME_DIR_ENV = "XDG_RUNTIME_DIR"
LOCK_DIR_NAME = ".agent-desktop"
LOCK_NAME = "interaction.lock"
RUN_USER = "/run/user"
LOGIND_SEATS = "/run/systemd/seats"
MAX_SYMLINK_HOPS = 16
DIR_FLAGS = getattr(os, "O_PATH", os.O_RDONLY) | os.O_DIRECTORY | os.O_NOFOLLOW
READ_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def _tighten(name, dir_fd):
    fd = os.open(name, READ_FLAGS, dir_fd=dir_fd)
    try:
        os.fchmod(fd, 0o700)
    finally:
        os.close(fd)


def _private_runtime_dir(path, uid, label):
    metadata = os.lstat(path)
    shared = stat.S_ISLNK(metadata.st_mode) or not stat.S_ISDIR(metadata.st_mode)
    if shared or metadata.st_uid != uid or metadata.st_mode & 0o077:
        raise RuntimeError(f"{label} {path} is not a private user-owned directory")
    return path


def _darwin_cache_dir(uid=None):
    if uid is None:
        uid = os.geteuid()
    libc = ctypes.CDLL(None)
    libc.confstr.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_size_t)
    libc.confstr.restype = ctypes.c_size_t
    buf = ctypes.create_string_buffer(1024)
    written = libc.confstr(65538, buf, len(buf))
    if written == 0 or written > len(buf):
        raise RuntimeError("could not resolve Darwin per-user cache directory")
    path = os.fsdecode(buf.value)
    marker = path.find("/C/")
    if marker != -1:
        return _private_runtime_dir(path[: marker + 2], uid, "Darwin cache directory")
    if path.endswith("/C"):
        return _private_runtime_dir(path, uid, "Darwin cache directory")
    raise RuntimeError(f"Darwin cache path {path} has no /C component")


def _passwd_home(uid):
    try:
        home = pwd.getpwuid(uid).pw_dir
    except KeyError as error:
        raise RuntimeError(f"no passwd entry exists for uid {uid}") from error
    if not home or not os.path.isabs(home):
        raise RuntimeError(f"passwd home {home!r} for uid {uid} is not an absolute path")
    return home


def _checked_components(home):
    if not os.path.isabs(home):
        raise RuntimeError(f"passwd home {home!r} is not a clean absolute path")
    parts = [part for part in home.split(os.sep) if part not in ("", ".")]
    if not parts or ".." in parts:
        raise RuntimeError(f"passwd home {home!r} is not a clean absolute path")
    return parts


def _step(dir_fd, name, site):
    try:
        return os.open(name, DIR_FLAGS, dir_fd=dir_fd), None
    except OSError as error:
        try:
            metadata = os.stat(name, dir_fd=dir_fd, follow_symlinks=False)
        except OSError as stat_error:
            raise RuntimeError(f"could not inspect {site}: {stat_error}") from error
        if not stat.S_ISLNK(metadata.st_mode):
            raise RuntimeError(f"could not open {site}: {error}") from error
        return None, metadata


def _link_parts(target, site):
    parts = [part for part in target.split(os.sep) if part not in ("", ".")]
    if ".." in parts:
        raise RuntimeError(f"symlink {site} points through a parent directory")
    return parts, os.path.isabs(target)


def _home_refusal(metadata, uid, site):
    if not stat.S_ISDIR(metadata.st_mode):
        return f"passwd home {site} is not a directory"
    if metadata.st_uid != uid:
        return f"passwd home {site} is owned by uid {metadata.st_uid}, not {uid}"
    if metadata.st_mode & 0o022:
        return f"passwd home {site} is writable by group or other users"
    return None


def _ancestor_refusal(metadata, uid, site):
    if not stat.S_ISDIR(metadata.st_mode):
        return f"passwd home ancestor {site} is not a directory"
    mode = metadata.st_mode
    if metadata.st_uid == 0:
        if mode & 0o022 and not mode & stat.S_ISVTX:
            return f"passwd home ancestor {site} is writable by group or other users without a sticky bit"
        return None
    if metadata.st_uid != uid:
        return f"passwd home ancestor {site} is owned by uid {metadata.st_uid}"
    if mode & 0o022:
        return f"passwd home ancestor {site} is writable by group or other users"
    return None


def _walk_home(home, uid):
    pending = _checked_components(home)
    dir_fd = os.open(os.sep, DIR_FLAGS)
    current = os.sep
    hops = 0
    try:
        while pending:
            name = pending.pop(0)
            last = not pending
            site = os.path.join(current, name)
            opened, link = _step(dir_fd, name, site)
            if link is not None:
                if last:
                    raise RuntimeError(f"passwd home {site} is a symlink; the lock root needs a real directory")
                if link.st_uid != 0:
                    raise RuntimeError(f"passwd home ancestor {site} is a symlink that root does not own")
                hops += 1
                if hops > MAX_SYMLINK_HOPS:
                    raise RuntimeError(f"passwd home {site} resolves through more than {MAX_SYMLINK_HOPS} symlinks")
                parts, absolute = _link_parts(os.readlink(name, dir_fd=dir_fd), site)
                if absolute:
                    os.close(dir_fd)
                    dir_fd, current = None, os.sep
                    dir_fd = os.open(current, DIR_FLAGS)
                pending = parts + pending
                continue
            metadata = os.fstat(opened)
            refusal = _home_refusal(metadata, uid, site) if last else _ancestor_refusal(metadata, uid, site)
            if refusal:
                os.close(opened)
                raise RuntimeError(refusal)
            if last:
                os.close(dir_fd)
                dir_fd = None
                return opened, os.path.join(current, name)
            os.close(dir_fd)
            dir_fd = opened
            current = site
    except BaseException:
        if dir_fd is not None:
            os.close(dir_fd)
        raise
    if dir_fd is not None:
        os.close(dir_fd)
    raise RuntimeError(f"passwd home {home!r} has no directory below the root")


def _ensure_lock_dir(home_fd, uid):
    try:
        os.mkdir(LOCK_DIR_NAME, 0o700, dir_fd=home_fd)
    except FileExistsError:
        pass
    except OSError as error:
        raise RuntimeError(f"could not create the lock root: {error}") from error
    try:
        fd = os.open(LOCK_DIR_NAME, DIR_FLAGS, dir_fd=home_fd)
    except OSError as error:
        raise RuntimeError(f"lock root {LOCK_DIR_NAME} is not a real directory: {error}") from error
    metadata = os.fstat(fd)
    if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != uid or metadata.st_mode & 0o022:
        os.close(fd)
        raise RuntimeError(f"lock root {LOCK_DIR_NAME} is not a directory only you own and write; remove it and retry")
    if metadata.st_mode & 0o077:
        _tighten(LOCK_DIR_NAME, home_fd)
    return fd


def _passwd_lock_root(uid, home_of):
    home = home_of(uid)
    home_fd, home_path = _walk_home(home, uid)
    try:
        root_fd = _ensure_lock_dir(home_fd, uid)
    finally:
        os.close(home_fd)
    return os.path.join(home_path, LOCK_DIR_NAME), root_fd


def _linux_binding(uid=None, home_of=None, guest=None, runtime=None, run_user=RUN_USER, seats=LOGIND_SEATS):
    if uid is None:
        uid = os.geteuid()
    if home_of is None:
        home_of = _passwd_home
    if guest is None:
        guest = os.environ.get(SANDBOX_GUEST_ENV) == "1"
    if guest:
        runtime_dir = os.environ.get(XDG_RUNTIME_DIR_ENV) if runtime is None else runtime
        if not runtime_dir:
            raise RuntimeError("the sandbox guest has no XDG_RUNTIME_DIR for its interaction lease")
        try:
            return _private_runtime_dir(runtime_dir, uid, "sandbox runtime path"), None
        except OSError as error:
            raise RuntimeError(f"sandbox runtime path {runtime_dir} is not a private user-owned directory: {error}") from error
    session = os.path.join(run_user, str(uid))
    try:
        return _private_runtime_dir(session, uid, "user runtime path"), None
    except FileNotFoundError:
        pass
    try:
        marker = os.lstat(seats)
    except FileNotFoundError:
        return _passwd_lock_root(uid, home_of)
    if stat.S_ISDIR(marker.st_mode):
        raise RuntimeError(f"user runtime directory {session} does not exist")
    raise RuntimeError(f"logind marker {seats} is not a directory")


def _unpinned(binding):
    root, pin = binding
    if pin is not None:
        os.close(pin)
    return root


def linux_lock_root(uid=None, home_of=None, guest=None, runtime=None, run_user=RUN_USER, seats=LOGIND_SEATS):
    return _unpinned(_linux_binding(uid, home_of, guest, runtime, run_user, seats))


def default_lock_binding():
    if sys.platform == "darwin":
        return _darwin_cache_dir(), None
    if sys.platform.startswith("linux"):
        return _linux_binding()
    raise RuntimeError(f"unsupported platform {sys.platform}: no interaction lock root")


def default_lock_root():
    return _unpinned(default_lock_binding())


def canonical_lock_path(root=None):
    if root is None:
        root = default_lock_root()
    directory = os.path.join(root, f"agent-desktop-{os.geteuid()}")
    return directory, os.path.join(directory, LOCK_NAME)


def _leaf_directory(root, pin, uid, create):
    name = f"agent-desktop-{uid}"
    owns_root = pin is None
    root_fd = os.open(root, DIR_FLAGS) if owns_root else pin
    try:
        if create:
            try:
                os.mkdir(name, 0o700, dir_fd=root_fd)
            except FileExistsError:
                pass
        try:
            leaf_fd = os.open(name, READ_FLAGS, dir_fd=root_fd)
        except OSError as error:
            raise RuntimeError(f"interaction lease parent is not a real directory: {error}") from error
    finally:
        if owns_root:
            os.close(root_fd)
    metadata = os.fstat(leaf_fd)
    if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != uid:
        os.close(leaf_fd)
        raise RuntimeError("interaction lease parent is not owned by this user")
    if metadata.st_mode & 0o077:
        os.fchmod(leaf_fd, 0o700)
    return leaf_fd


def acquire(root=None):
    uid = os.geteuid()
    if root is None:
        root, pin = default_lock_binding()
    else:
        pin = None
    try:
        leaf_fd = _leaf_directory(root, pin, uid, create=True)
    finally:
        if pin is not None:
            os.close(pin)
    try:
        flags = os.O_RDWR | os.O_CREAT
        if hasattr(os, "O_NOFOLLOW"):
            flags |= os.O_NOFOLLOW
        fd = os.open(LOCK_NAME, flags, 0o600, dir_fd=leaf_fd)
        metadata = os.fstat(fd)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != uid:
            os.close(fd)
            raise RuntimeError("interaction lease is not a private user-owned regular file")
        if metadata.st_nlink != 1:
            os.close(fd)
            raise RuntimeError("interaction lease has an unexpected link count")
        os.fchmod(fd, 0o600)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            os.close(fd)
            return None
        os.set_inheritable(fd, True)
        return fd
    finally:
        os.close(leaf_fd)


def verify_inherited(raw_fd, root=None):
    fd = int(raw_fd)
    if fd < 0:
        raise ValueError("interaction lease FD must be nonnegative")
    metadata = os.fstat(fd)
    uid = os.geteuid()
    if root is None:
        root, pin = default_lock_binding()
    else:
        pin = None
    try:
        leaf_fd = _leaf_directory(root, pin, uid, create=False)
    finally:
        if pin is not None:
            os.close(pin)
    try:
        canonical = os.stat(LOCK_NAME, dir_fd=leaf_fd, follow_symlinks=False)
    finally:
        os.close(leaf_fd)
    if (metadata.st_dev, metadata.st_ino) != (canonical.st_dev, canonical.st_ino):
        raise RuntimeError("interaction lease FD does not identify the canonical lock")
    return fd


def run(command):
    fd = acquire()
    if fd is None:
        print("SKIP (blocked): canonical desktop interaction lease is held", file=sys.stderr)
        return 2
    try:
        environment = os.environ.copy()
        environment[LEASE_FD_ENV] = str(fd)
        return subprocess.run(command, env=environment, pass_fds=(fd,), check=False).returncode
    finally:
        os.close(fd)


def main():
    if len(sys.argv) >= 3 and sys.argv[1] == "run":
        raise SystemExit(run(sys.argv[2:]))
    if len(sys.argv) == 3 and sys.argv[1] == "verify":
        verify_inherited(sys.argv[2])
        return
    raise SystemExit("usage: interaction_lock.py run COMMAND... | verify FD")


if __name__ == "__main__":
    main()
