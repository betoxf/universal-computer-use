import os
import pwd
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

import interaction_lock


PROBE = """
import fcntl, os, sys
fd = os.open(sys.argv[1], os.O_RDWR)
try:
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    raise SystemExit(23)
raise SystemExit(0)
"""


class InteractionLockTests(unittest.TestCase):
    def probe(self, path):
        return subprocess.run(
            [sys.executable, "-c", PROBE, path],
            check=False,
        ).returncode

    def test_outsider_contention_and_inherited_child_crash(self):
        with tempfile.TemporaryDirectory() as root:
            fd = interaction_lock.acquire(root)
            self.assertIsNotNone(fd)
            _, path = interaction_lock.canonical_lock_path(root)
            self.assertEqual(self.probe(path), 23)

            subprocess.run(
                [sys.executable, "-c", "import os; os._exit(71)"],
                pass_fds=(fd,),
                check=False,
            )
            self.assertEqual(self.probe(path), 23)

            os.close(fd)
            self.assertEqual(self.probe(path), 0)

    def test_inherited_holder_can_forward_lease_to_a_child(self):
        with tempfile.TemporaryDirectory() as root:
            fd = interaction_lock.acquire(root)
            self.assertIsNotNone(fd)
            environment = os.environ.copy()
            environment[interaction_lock.LEASE_FD_ENV] = str(fd)
            forwarder = """
import os, subprocess, sys
fd = int(os.environ['AGENT_DESKTOP_INTERACTION_LEASE_FD'])
subprocess.run(
    [sys.executable, '-c', 'import os,sys; os.fstat(int(sys.argv[1]))', str(fd)],
    pass_fds=(fd,),
    check=True,
)
"""
            subprocess.run(
                [sys.executable, "-c", forwarder],
                env=environment,
                pass_fds=(fd,),
                check=True,
            )
            os.close(fd)


class LinuxLockRootTests(unittest.TestCase):
    def setUp(self):
        self.uid = os.geteuid()
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = self.tmp.name
        self.run_user = os.path.join(self.root, "run-user")
        self.seats = os.path.join(self.root, "seats")
        self.home = os.path.join(self.root, "home")
        self.parent = os.path.join(self.root, "parent")
        os.mkdir(self.run_user)
        os.mkdir(self.home)
        os.mkdir(self.parent)
        os.mkdir(os.path.join(self.parent, "home"))
        os.chmod(self.home, 0o755)

    def resolve(self, uid=None, home_of=None):
        if home_of is None:

            def home_of(_uid):
                return self.home

        return interaction_lock.linux_lock_root(
            self.uid if uid is None else uid,
            home_of=home_of,
            guest=False,
            run_user=self.run_user,
            seats=self.seats,
        )

    def reown(self, path, owner):
        if self.uid == 0:
            os.lchown(path, owner, -1)

    def test_the_runtime_directory_wins_and_a_missing_session_is_refused(self):
        session = os.path.join(self.run_user, str(self.uid))
        os.mkdir(self.seats)
        with self.assertRaisesRegex(RuntimeError, "does not exist"):
            self.resolve()
        os.mkdir(session)
        os.chmod(session, 0o700)
        self.assertEqual(self.resolve(), session)
        os.chmod(session, 0o755)
        with self.assertRaises(RuntimeError):
            self.resolve()
        os.rmdir(session)
        os.symlink(self.run_user, session)
        with self.assertRaises(RuntimeError):
            self.resolve()

    def test_a_host_without_logind_locks_in_the_passwd_home(self):
        expected = os.path.join(self.home, interaction_lock.LOCK_DIR_NAME)
        self.assertEqual(self.resolve(), expected)
        metadata = os.lstat(expected)
        self.assertTrue(stat.S_ISDIR(metadata.st_mode))
        self.assertEqual(metadata.st_uid, self.uid)
        self.assertEqual(stat.S_IMODE(metadata.st_mode) & 0o077, 0)

        os.chmod(expected, 0o755)
        self.assertEqual(self.resolve(), expected)
        self.assertEqual(stat.S_IMODE(os.lstat(expected).st_mode) & 0o077, 0)

    def test_the_passwd_fallback_refuses_anything_it_cannot_anchor(self):
        def missing(_uid):
            raise RuntimeError("no passwd entry exists for uid")

        with self.assertRaisesRegex(RuntimeError, "no passwd entry"):
            self.resolve(home_of=missing)
        with self.assertRaisesRegex(RuntimeError, "absolute"):
            self.resolve(home_of=lambda _uid: "relative/home")
        with self.assertRaisesRegex(RuntimeError, "absolute"):
            self.resolve(home_of=lambda _uid: "/tmp/../etc")
        with self.assertRaisesRegex(RuntimeError, "inspect"):
            self.resolve(home_of=lambda _uid: os.path.join(self.root, "absent"))
        with self.assertRaisesRegex(RuntimeError, "owned by uid"):
            self.resolve(uid=self.uid + 1)

    def test_a_group_or_world_writable_home_is_refused(self):
        for mode in (0o770, 0o707, 0o777):
            os.chmod(self.home, mode)
            with self.assertRaisesRegex(RuntimeError, "writable"):
                self.resolve()
        os.chmod(self.home, 0o750)
        self.assertEqual(
            self.resolve(), os.path.join(self.home, interaction_lock.LOCK_DIR_NAME)
        )
        os.chmod(self.home, 0o755)

    def test_a_search_only_ancestor_is_traversed(self):
        gate = os.path.join(self.root, "gate")
        os.makedirs(os.path.join(gate, "home"))
        os.chmod(gate, 0o711)
        self.reown(gate, 0)
        self.assertEqual(
            self.resolve(home_of=lambda _uid: os.path.join(gate, "home")),
            os.path.join(gate, "home", interaction_lock.LOCK_DIR_NAME),
        )

    def test_a_writable_or_symlinked_ancestor_is_refused(self):
        os.symlink(self.home, os.path.join(self.root, "home-link"))
        with self.assertRaisesRegex(RuntimeError, "symlink"):
            self.resolve(home_of=lambda _uid: os.path.join(self.root, "home-link"))
        stranger = 65534 if self.uid == 0 else self.uid
        parent_link = os.path.join(self.root, "parent-link")
        os.symlink(self.parent, parent_link)
        self.reown(parent_link, stranger)
        with self.assertRaisesRegex(RuntimeError, "symlink"):
            self.resolve(uid=stranger, home_of=lambda _uid: os.path.join(parent_link, "home"))
        os.chmod(self.parent, 0o777)
        with self.assertRaisesRegex(RuntimeError, "ancestor.*writable"):
            self.resolve(home_of=lambda _uid: os.path.join(self.parent, "home"))
        os.chmod(self.parent, 0o1777)
        self.reown(self.parent, stranger)
        with self.assertRaisesRegex(RuntimeError, "ancestor.*writable"):
            self.resolve(uid=stranger, home_of=lambda _uid: os.path.join(self.parent, "home"))
        self.reown(self.parent, self.uid)
        os.chmod(self.parent, 0o755)
        self.assertEqual(
            self.resolve(home_of=lambda _uid: os.path.join(self.parent, "home")),
            os.path.join(self.parent, "home", interaction_lock.LOCK_DIR_NAME),
        )

    def test_an_unusable_lock_dir_is_refused(self):
        root = os.path.join(self.home, interaction_lock.LOCK_DIR_NAME)
        self.resolve()
        os.rmdir(root)
        os.symlink(self.home, root)
        with self.assertRaisesRegex(RuntimeError, "lock root"):
            self.resolve()
        os.unlink(root)
        with open(root, "w", encoding="utf-8"):
            pass
        with self.assertRaisesRegex(RuntimeError, "lock root"):
            self.resolve()


class SandboxGuestLockRootTests(unittest.TestCase):
    def setUp(self):
        self.uid = os.geteuid()
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.runtime = os.path.join(self.tmp.name, "guest-runtime")
        os.mkdir(self.runtime)
        os.chmod(self.runtime, 0o700)
        self.host = os.path.join(self.tmp.name, "host-runtime")
        os.mkdir(self.host)
        os.chmod(self.host, 0o700)

    def test_a_guest_locks_in_its_own_private_runtime_directory(self):
        resolved = interaction_lock.linux_lock_root(
            self.uid, guest=True, runtime=self.runtime, run_user=self.host
        )
        self.assertEqual(resolved, self.runtime)
        with mock.patch.dict(
            os.environ,
            {
                interaction_lock.SANDBOX_GUEST_ENV: "1",
                interaction_lock.XDG_RUNTIME_DIR_ENV: self.runtime,
            },
        ):
            self.assertEqual(interaction_lock.linux_lock_root(self.uid), self.runtime)

    def test_a_guest_without_a_runtime_directory_is_refused(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "no XDG_RUNTIME_DIR"):
                interaction_lock.linux_lock_root(self.uid, guest=True)

    def test_an_unsafe_guest_runtime_directory_is_refused(self):
        os.chmod(self.runtime, 0o750)
        with self.assertRaises(RuntimeError):
            interaction_lock.linux_lock_root(
                self.uid, guest=True, runtime=self.runtime, run_user=self.host
            )
        os.chmod(self.runtime, 0o700)
        link = os.path.join(self.tmp.name, "guest-link")
        os.symlink(self.runtime, link)
        with self.assertRaises(RuntimeError):
            interaction_lock.linux_lock_root(
                self.uid, guest=True, runtime=link, run_user=self.host
            )


class PasswdHomeTests(unittest.TestCase):
    def test_a_symlink_target_may_not_climb_with_parent_directories(self):
        with self.assertRaises(RuntimeError):
            interaction_lock._link_parts("../etc", "/home/user/link")
        with self.assertRaises(RuntimeError):
            interaction_lock._link_parts("a/../b", "/home/user/link")
        parts, absolute = interaction_lock._link_parts("/run/./x", "/home/user/link")
        self.assertTrue(absolute)
        self.assertEqual(parts, ["run", "x"])

    def test_the_passwd_home_ignores_the_home_environment_variable(self):
        with tempfile.TemporaryDirectory() as decoy:
            with mock.patch.dict(os.environ, {"HOME": decoy}):
                home = interaction_lock._passwd_home(os.geteuid())
        self.assertEqual(home, pwd.getpwuid(os.geteuid()).pw_dir)
        self.assertNotEqual(home, decoy)

    def test_a_missing_or_relative_passwd_home_is_refused(self):
        with mock.patch.object(
            interaction_lock.pwd, "getpwuid", side_effect=KeyError(4242)
        ):
            with self.assertRaisesRegex(RuntimeError, "no passwd entry"):
                interaction_lock._passwd_home(4242)
        for pw_dir in ("", "relative/home"):
            entry = mock.Mock(pw_dir=pw_dir)
            with mock.patch.object(
                interaction_lock.pwd, "getpwuid", return_value=entry
            ):
                with self.assertRaisesRegex(RuntimeError, "not an absolute path"):
                    interaction_lock._passwd_home(4242)

    def test_an_unknown_platform_refuses_instead_of_shared_tmp(self):
        with mock.patch.object(sys, "platform", "freebsd13"):
            with self.assertRaisesRegex(RuntimeError, "no interaction lock root"):
                interaction_lock.default_lock_root()


if __name__ == "__main__":
    unittest.main()
