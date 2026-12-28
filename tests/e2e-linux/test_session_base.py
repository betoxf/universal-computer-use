from __future__ import annotations

import fcntl
import os
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

from runner import session_base

MODULE = ROOT / "runner" / "session_base.py"


def as_owner(meta, uid, mode=None):
    """Returns a stat result that looks like `meta` but is owned by `uid`."""
    return os.stat_result(
        (meta.st_mode if mode is None else mode, meta.st_ino, meta.st_dev, meta.st_nlink,
         uid, meta.st_gid, meta.st_size, meta.st_atime, meta.st_mtime, meta.st_ctime)
    )


def cap_fstat(inode, uid, mode=None):
    """Reports the open directory with `inode` as owned by `uid`."""
    real = os.fstat

    def fake(fd):
        meta = real(fd)
        return as_owner(meta, uid, mode) if meta.st_ino == inode else meta

    return fake


def root_symlinks(*names):
    """Reports the named symlink components as owned by root."""
    real = os.stat

    def fake(path, *args, **kwargs):
        meta = real(path, *args, **kwargs)
        if path in names and kwargs.get("follow_symlinks") is False:
            return as_owner(meta, 0)
        return meta

    return fake


def run_cli(*args, env=None):
    environment = dict(os.environ, **(env or {}))
    return subprocess.run(
        [sys.executable, "-I", str(MODULE), *args],
        capture_output=True, text=True, timeout=60, env=environment,
    )


class ResolveTests(unittest.TestCase):
    def test_the_documented_chain(self):
        fallback = Path("/tmp/agent-desktop-sessions-1234")
        runtime = Path("/runtime/agent-desktop-sessions")
        cases = (
            ({}, fallback),
            ({"XDG_RUNTIME_DIR": ""}, fallback),
            ({"AGENT_DESKTOP_SESSION_BASE": ""}, fallback),
            ({"XDG_RUNTIME_DIR": "/runtime"}, runtime),
            ({"AGENT_DESKTOP_SESSION_BASE": "", "XDG_RUNTIME_DIR": "/runtime"}, runtime),
            ({"AGENT_DESKTOP_SESSION_BASE": "/custom", "XDG_RUNTIME_DIR": "/runtime"},
             Path("/custom")),
            ({"AGENT_DESKTOP_SESSION_BASE": "/custom"}, Path("/custom")),
        )
        for env, expected in cases:
            with self.subTest(env=env), mock.patch.object(os, "geteuid", return_value=1234):
                self.assertEqual(session_base.resolve(env), expected)


class EnsureTests(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.directory = Path(self.root.name)

    def symlinked(self):
        target = self.directory / "target"
        target.mkdir()
        link = self.directory / "sessions"
        link.symlink_to(target, target_is_directory=True)
        return link

    def test_missing_directories_are_created_private(self):
        base = self.directory / "one" / "two" / "sessions"
        self.assertEqual(session_base.ensure_private(base), Path(os.path.realpath(base)))
        for directory in (base.parent.parent, base.parent, base):
            self.assertEqual(stat.S_IMODE(directory.stat().st_mode), 0o700)

    def test_an_existing_base_is_tightened_and_revalidated(self):
        base = self.directory / "sessions"
        base.mkdir()
        base.chmod(0o755)
        first = session_base.ensure_private(base)
        self.assertEqual(stat.S_IMODE(base.stat().st_mode), 0o700)
        base.chmod(0o755)
        self.assertEqual(session_base.ensure_private(first), Path(os.path.realpath(base)))
        self.assertEqual(stat.S_IMODE(base.stat().st_mode), 0o700)

    def test_a_group_or_world_writable_base_is_refused(self):
        base = self.directory / "sessions"
        base.mkdir()
        for mode in (0o775, 0o777):
            with self.subTest(mode=oct(mode)):
                base.chmod(mode)
                with self.assertRaises(session_base.SessionBaseError):
                    session_base.ensure_private(base)

    def test_a_malformed_path_is_refused_before_anything_is_opened(self):
        (self.directory / "a").mkdir()
        unopened = mock.Mock(side_effect=AssertionError("no path may be opened"))
        cases = ("/", "//", "//.", "///", "relative/sessions", f"{self.directory}/a/../b")
        with mock.patch.object(os, "open", unopened):
            for text in cases:
                with self.subTest(path=text):
                    with self.assertRaises(session_base.SessionBaseError):
                        session_base.ensure_private(text)
        unopened.assert_not_called()

    def test_a_non_directory_in_the_path_is_refused(self):
        blocker = self.directory / "blocker"
        blocker.write_text("a file cannot hold a base")
        for path in (blocker, blocker / "sessions"):
            with self.subTest(path=str(path.relative_to(self.directory))):
                with self.assertRaises(session_base.SessionBaseError):
                    session_base.ensure_private(path)

    def test_a_base_owned_by_another_user_is_refused(self):
        base = self.directory / "sessions"
        base.mkdir()
        with mock.patch.object(os, "fstat",
                               side_effect=cap_fstat(base.stat().st_ino, os.geteuid() + 1)):
            with self.assertRaises(session_base.SessionBaseError):
                session_base.ensure_private(base)

    def test_a_symlink_is_refused_as_the_base(self):
        link = self.symlinked()
        for path in (link, f"{link}/"):
            with self.subTest(path=str(path)):
                with self.assertRaises(session_base.SessionBaseError):
                    session_base.ensure_private(path)

    def test_a_root_owned_symlink_is_refused_as_the_base(self):
        with mock.patch.object(os, "stat", side_effect=root_symlinks("sessions")):
            with self.assertRaises(session_base.SessionBaseError):
                session_base.ensure_private(self.symlinked())

    def test_a_non_sticky_writable_ancestor_is_refused(self):
        parent = self.directory / "shared"
        parent.mkdir()
        for mode in (0o770, 0o777):
            with self.subTest(mode=oct(mode)):
                parent.chmod(mode)
                with self.assertRaises(session_base.SessionBaseError):
                    session_base.ensure_private(parent / "sessions")

    def test_a_sticky_ancestor_owned_by_a_regular_user_is_refused(self):
        parent = self.directory / "shared"
        parent.mkdir()
        parent.chmod(0o1777)
        euid = os.geteuid() or 1
        with mock.patch.object(os, "fstat",
                               side_effect=cap_fstat(parent.stat().st_ino, euid, 0o41777)):
            with self.assertRaises(session_base.SessionBaseError):
                session_base.ensure_private(parent / "sessions", euid=euid)

    def test_a_root_owned_sticky_ancestor_is_accepted(self):
        parent = self.directory / "shared"
        parent.mkdir()
        parent.chmod(0o1777)
        with mock.patch.object(os, "fstat",
                               side_effect=cap_fstat(parent.stat().st_ino, 0, 0o41777)):
            session_base.ensure_private(parent / "sessions")
        self.assertEqual(stat.S_IMODE((parent / "sessions").stat().st_mode), 0o700)

    def test_a_trusted_ancestor_link_resolves_and_is_exported(self):
        real = self.directory / "real"
        real.mkdir()
        link = self.directory / "link"
        link.symlink_to("real", target_is_directory=True)
        env = {session_base.BASE_ENV: str(link / "sessions")}
        with mock.patch.object(os, "stat", side_effect=root_symlinks("link")), \
                mock.patch.dict(os.environ, {}, clear=False):
            resolved = session_base.verified(env)
            self.assertEqual(os.environ[session_base.BASE_ENV], str(resolved))
        self.assertEqual(resolved, Path(os.path.realpath(real / "sessions")))
        self.assertEqual(stat.S_IMODE((real / "sessions").stat().st_mode), 0o700)

    def test_an_ancestor_link_to_dotdot_is_refused(self):
        (self.directory / "real").mkdir()
        link = self.directory / "link"
        link.symlink_to("../real", target_is_directory=True)
        with mock.patch.object(os, "stat", side_effect=root_symlinks("link")):
            with self.assertRaises(session_base.SessionBaseError):
                session_base.ensure_private(link / "sessions")

    def test_the_symlink_hop_cap_is_enforced(self):
        first = self.directory / "first"
        second = self.directory / "second"
        first.symlink_to("second", target_is_directory=True)
        second.symlink_to("first", target_is_directory=True)
        with mock.patch.object(os, "stat", side_effect=root_symlinks("first", "second")):
            with self.assertRaises(session_base.SessionBaseError) as raised:
                session_base.ensure_private(first / "sessions")
        self.assertIn("symlinks", str(raised.exception))

    def test_a_base_inside_the_system_temporary_directory_is_accepted(self):
        with tempfile.TemporaryDirectory(dir="/tmp") as fixture:
            base = Path(fixture) / "sessions"
            session_base.ensure_private(base)
            self.assertEqual(stat.S_IMODE(base.stat().st_mode), 0o700)


class CliTests(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.directory = Path(self.root.name)

    def test_ensure_base_creates_and_refuses(self):
        base = self.directory / "sessions"
        created = run_cli("ensure-base", str(base))
        self.assertEqual(created.returncode, 0, created.stderr)
        self.assertEqual(created.stdout.strip(), os.path.realpath(base))
        self.assertEqual(stat.S_IMODE(base.stat().st_mode), 0o700)
        base.chmod(0o777)
        refused = run_cli("ensure-base", str(base))
        self.assertEqual(refused.returncode, 1)
        self.assertIn("group- or world-writable", refused.stderr)

    def test_hold_lock_takes_a_private_exclusive_lock(self):
        base = session_base.ensure_private(self.directory / "sessions")
        lock = base / session_base.LOCK_NAME
        lock.write_bytes(b"keep me")
        holder = self.holder(base)
        self.assertEqual(self.await_ready(holder), b"LOCKED")
        self.assertEqual(stat.S_IMODE(lock.stat().st_mode), 0o600)
        self.assertEqual(lock.read_bytes(), b"keep me")
        with self.probe(base) as probe, self.assertRaises(BlockingIOError):
            fcntl.flock(probe, fcntl.LOCK_EX | fcntl.LOCK_NB)
        holder.stdin.close()
        self.assertEqual(holder.wait(timeout=30), 0, self.stderr(holder))
        with self.probe(base) as probe:
            fcntl.flock(probe, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_hold_lock_exits_when_its_parent_closes_while_the_lock_is_held(self):
        base = session_base.ensure_private(self.directory / "sessions")
        (base / session_base.LOCK_NAME).write_bytes(b"")
        blocker = self.probe(base)
        self.addCleanup(blocker.close)
        fcntl.flock(blocker, fcntl.LOCK_EX)
        holder = self.holder(base)
        time.sleep(0.5)
        self.assertIsNone(holder.poll(), "the holder must still wait for the lock")
        holder.stdin.close()
        self.assertEqual(holder.wait(timeout=30), 0)
        self.assertFalse(self.ready.exists())

    def test_hold_lock_exits_at_once_on_an_unsafe_base(self):
        base = session_base.ensure_private(self.directory / "sessions")
        base.chmod(0o777)
        holder = self.holder(base)
        self.assertEqual(holder.wait(timeout=30), 1)
        self.assertIn("group- or world-writable", self.stderr(holder))
        self.assertFalse(self.ready.exists())
        self.assertFalse((base / session_base.LOCK_NAME).exists())

    def test_hold_lock_refuses_a_symlinked_lock_without_touching_its_target(self):
        base = session_base.ensure_private(self.directory / "sessions")
        target = self.directory / "operator-file"
        target.write_bytes(b"keep me")
        (base / session_base.LOCK_NAME).symlink_to(target)
        holder = self.holder(base)
        self.assertEqual(holder.wait(timeout=30), 1)
        self.assertIn("cannot open", self.stderr(holder))
        self.assertEqual(target.read_bytes(), b"keep me")
        self.assertFalse(self.ready.exists())

    def test_hold_lock_refuses_an_unusable_lock_file(self):
        base = session_base.ensure_private(self.directory / "sessions")
        lock = base / session_base.LOCK_NAME
        lock.mkdir()
        for kind in ("directory", "hard link"):
            if kind == "hard link":
                lock.rmdir()
                lock.write_bytes(b"")
                os.link(lock, self.directory / "elsewhere")
            with self.subTest(kind=kind):
                holder = self.holder(base)
                code = holder.wait(timeout=30)
                reason = self.stderr(holder)
                self.assertEqual(code, 1, reason)
                self.assertTrue(reason, "the refusal must name its reason")
                self.assertFalse(self.ready.exists())

    def test_a_lock_owned_by_another_user_is_refused(self):
        base = session_base.ensure_private(self.directory / "sessions")
        lock = base / session_base.LOCK_NAME
        lock.write_bytes(b"")
        with mock.patch.object(os, "fstat",
                               side_effect=cap_fstat(lock.stat().st_ino, os.geteuid() + 1)):
            with self.assertRaises(session_base.SessionBaseError):
                os.close(session_base._open_lock_file(base, os.geteuid()))

    def probe(self, base):
        return os.fdopen(os.open(base / session_base.LOCK_NAME, os.O_RDWR), "r")

    def holder(self, base):
        self.ready = self.directory / "ready"
        holder = subprocess.Popen(
            [sys.executable, "-I", str(MODULE), "hold-lock", str(base), str(self.ready)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.addCleanup(self.stop, holder)
        return holder

    def await_ready(self, holder):
        deadline = time.monotonic() + 30
        while not self.ready.exists() and holder.poll() is None and time.monotonic() < deadline:
            time.sleep(0.05)
        if not self.ready.exists():
            holder.kill()
            holder.wait(timeout=30)
            self.fail(f"the lock holder reported nothing: {self.stderr(holder)}")
        return self.ready.read_bytes().strip()

    def stderr(self, holder):
        return holder.stderr.read().decode() if holder.stderr is not None else ""

    def stop(self, holder):
        if holder.poll() is None:
            holder.kill()
        holder.wait(timeout=30)
        for stream in (holder.stdin, holder.stdout, holder.stderr):
            if stream is not None:
                stream.close()


if __name__ == "__main__":
    unittest.main()
