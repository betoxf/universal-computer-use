"""Validates the live-session base directory and holds its display lock."""

from __future__ import annotations

import errno
import fcntl
import os
import select
import stat
import sys
from pathlib import Path

BASE_ENV = "AGENT_DESKTOP_SESSION_BASE"
RUNTIME_ENV = "XDG_RUNTIME_DIR"
RUNTIME_LEAF = "agent-desktop-sessions"
LOCK_NAME = "display.lock"

_DIR_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
_LOCK_FLAGS = os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC
_MAX_LINKS = 16


class SessionBaseError(RuntimeError):
    """The session base or its display lock cannot be trusted."""


class _Missing(Exception):
    """A path component does not exist yet."""


class _Symlink(Exception):
    """A component is a symlink, carrying the facts that decide whether it is followed."""

    def __init__(self, name: str, owner: int, target: str) -> None:
        super().__init__(name)
        self.owner = owner
        self.target = target


def resolve(env=None) -> Path:
    """Returns the configured session base without reading the file system."""
    env = os.environ if env is None else env
    if env.get(BASE_ENV):
        return Path(env[BASE_ENV])
    if env.get(RUNTIME_ENV):
        return Path(env[RUNTIME_ENV]) / RUNTIME_LEAF
    return Path(f"/tmp/{RUNTIME_LEAF}-{os.geteuid()}")


def ensure_private(path, *, euid=None) -> Path:
    """Creates the base if missing and returns the verified canonical path.

    Every ancestor outside the base must be owned by this user or by root and
    free of group and world write permission, or be a root-owned sticky
    directory such as `/tmp`. The base itself must be a directory this user
    owns with no group or world write bit. A symlink is refused as the base and
    followed above it only when root owns it.
    """
    euid = os.geteuid() if euid is None else euid
    fd, walked = _open_chain(_segments(Path(path)), euid)
    os.close(fd)
    return Path("/").joinpath(*walked)


def verified(env=None) -> Path:
    """Ensures the base, exports the verified canonical path, and returns it."""
    base = ensure_private(resolve(env))
    os.environ[BASE_ENV] = str(base)
    return base


def _open_lock_file(base, euid: int) -> int:
    base_fd, _ = _open_chain(_segments(Path(base)), euid)
    try:
        try:
            fd = os.open(LOCK_NAME, _LOCK_FLAGS, 0o600, dir_fd=base_fd)
        except OSError as error:
            raise SessionBaseError(f"cannot open {base}/{LOCK_NAME}: {error}") from error
        try:
            _require_lock(os.fstat(fd), base, euid)
            os.fchmod(fd, 0o600)
        except BaseException:
            os.close(fd)
            raise
    finally:
        os.close(base_fd)
    return fd


def main(argv=None) -> int:
    """Runs the `ensure-base` and `hold-lock` helpers used by the shell wrappers."""
    args = list(sys.argv[1:] if argv is None else argv)
    try:
        if len(args) == 2 and args[0] == "ensure-base":
            print(ensure_private(args[1]))
        elif len(args) == 3 and args[0] == "hold-lock":
            _hold_lock(args[1], args[2])
        else:
            print("usage: session_base.py ensure-base PATH | hold-lock BASE READY",
                  file=sys.stderr)
            return 2
    except (OSError, SessionBaseError) as error:
        print(f"session-base: {error}", file=sys.stderr)
        return 1
    return 0


def _hold_lock(base: str, ready: str) -> None:
    """Takes the display lock unless standard input closes first, then holds it until it closes."""
    fd = _open_lock_file(base, os.geteuid())
    try:
        if not _wait_for_lock(fd):
            return
        _mark_ready(ready)
        _wait_for_parent()
    finally:
        os.close(fd)


def _wait_for_lock(fd: int) -> bool:
    while True:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            if _parent_gone():
                return False


def _parent_gone() -> bool:
    if sys.stdin is None:
        return True
    try:
        readable = select.select([sys.stdin], [], [], 0.05)[0]
    except (OSError, ValueError):
        return True
    return bool(readable) and sys.stdin.read(1) == ""


def _mark_ready(ready: str) -> None:
    temporary = f"{ready}.{os.getpid()}"
    try:
        with open(temporary, "w", encoding="ascii") as stream:
            stream.write("LOCKED\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, ready)
    except OSError as error:
        raise SessionBaseError(f"cannot report the lock in {ready}: {error}") from error


def _wait_for_parent() -> None:
    try:
        while sys.stdin.read(4096):
            continue
    except (OSError, ValueError):
        return


def _segments(path: Path) -> list[str]:
    text = os.fspath(path)
    if not text.startswith("/"):
        raise SessionBaseError(f"the session base must be an absolute path: {text}")
    if ".." in Path(text).parts:
        raise SessionBaseError(f"the session base must not contain '..': {text}")
    parts = [part for part in os.path.normpath(text).split("/") if part]
    if not parts:
        raise SessionBaseError(f"the session base cannot be the filesystem root: {text}")
    return parts


def _open_chain(segments: list[str], euid: int) -> tuple[int, list[str]]:
    path = Path("/").joinpath(*segments)
    pending = list(segments)
    walked: list[str] = []
    fd = os.open("/", _DIR_FLAGS)
    here = Path("/")
    hops = 0
    try:
        while pending:
            name = pending[0]
            leaf = len(pending) == 1
            try:
                child = _open_child(fd, name, euid, leaf, path)
            except _Missing:
                parent = fd
                fd = -1
                fd, created = _create_rest(parent, pending, euid, path)
                os.fchmod(fd, 0o700)
                return fd, walked + created
            except _Symlink as link:
                if leaf:
                    raise SessionBaseError(f"{path} is a symlink at {name!r}") from None
                hops += 1
                if hops > _MAX_LINKS:
                    raise SessionBaseError(
                        f"{path} follows more than {_MAX_LINKS} symlinks"
                    ) from None
                if link.owner != 0:
                    raise SessionBaseError(
                        f"{path} is a symlink at {name!r} owned by uid {link.owner}"
                    ) from None
                rest = _link_segments(here, link.target, path) + pending[1:]
                if not rest:
                    raise SessionBaseError(f"{path} resolves to the filesystem root") from None
                os.close(fd)
                fd = -1
                fd = os.open("/", _DIR_FLAGS)
                here = Path("/")
                walked = []
                pending = rest
                continue
            os.close(fd)
            fd = -1
            fd = child
            here = here / name
            walked.append(name)
            pending.pop(0)
        os.fchmod(fd, 0o700)
        return fd, walked
    except BaseException:
        if fd >= 0:
            os.close(fd)
        raise


def _create_rest(parent: int, names: list[str], euid: int, path: Path) -> tuple[int, list[str]]:
    fd = parent
    created: list[str] = []
    for position, name in enumerate(names):
        try:
            _make(fd, name, path)
            made = _open_child(fd, name, euid, position == len(names) - 1, path)
        except BaseException:
            os.close(fd)
            raise
        os.close(fd)
        fd = made
        created.append(name)
    return fd, created


def _open_child(parent: int, name: str, euid: int, leaf: bool, path: Path) -> int:
    try:
        fd = os.open(name, _DIR_FLAGS, dir_fd=parent)
    except FileNotFoundError:
        raise _Missing(name) from None
    except OSError as error:
        if error.errno in (errno.ELOOP, errno.ENOTDIR):
            raise _symlink(parent, name, path) from None
        raise SessionBaseError(f"{path} cannot be opened at {name!r}: {error}") from error
    try:
        _require_verified(os.fstat(fd), path, name, euid, leaf)
    except BaseException:
        os.close(fd)
        raise
    return fd


def _symlink(parent: int, name: str, path: Path) -> _Symlink:
    try:
        meta = os.stat(name, dir_fd=parent, follow_symlinks=False)
        if not stat.S_ISLNK(meta.st_mode):
            raise SessionBaseError(f"{path} is not a directory at {name!r}") from None
        target = os.readlink(name, dir_fd=parent)
    except OSError as error:
        raise SessionBaseError(f"{path} cannot be inspected at {name!r}: {error}") from error
    return _Symlink(name, meta.st_uid, target)


def _link_segments(here: Path, target: str, path: Path) -> list[str]:
    if ".." in Path(target).parts:
        raise SessionBaseError(f"{path} has a symlink target with '..': {target}")
    resolved = target if os.path.isabs(target) else f"{here}/{target}"
    return [part for part in resolved.split("/") if part]


def _make(parent: int, name: str, path: Path) -> None:
    try:
        os.mkdir(name, 0o700, dir_fd=parent)
    except FileExistsError:
        return
    except OSError as error:
        raise SessionBaseError(f"{path} cannot be created at {name!r}: {error}") from error


def _require_verified(meta, path: Path, name: str, euid: int, leaf: bool) -> None:
    if not stat.S_ISDIR(meta.st_mode):
        raise SessionBaseError(f"{path} is not a directory at {name!r}")
    mode = stat.S_IMODE(meta.st_mode)
    if leaf:
        if meta.st_uid != euid:
            raise SessionBaseError(f"{path} is owned by uid {meta.st_uid}, not {euid}")
        if mode & 0o022:
            raise SessionBaseError(f"{path} is group- or world-writable (mode {mode:04o})")
        return
    if meta.st_uid == 0 and (mode & 0o022 == 0 or mode & stat.S_ISVTX):
        return
    if meta.st_uid == euid and mode & 0o022 == 0:
        return
    raise SessionBaseError(
        f"{path} has an ancestor {name!r} that uid {meta.st_uid} owns with mode {mode:04o}"
    )


def _require_lock(meta, base, euid: int) -> None:
    if not stat.S_ISREG(meta.st_mode):
        raise SessionBaseError(f"{base}/{LOCK_NAME} is not a regular file")
    if meta.st_uid != euid:
        raise SessionBaseError(f"{base}/{LOCK_NAME} is owned by uid {meta.st_uid}, not {euid}")
    if meta.st_nlink != 1:
        raise SessionBaseError(f"{base}/{LOCK_NAME} has {meta.st_nlink} hard links")


if __name__ == "__main__":
    raise SystemExit(main())
