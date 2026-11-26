"""Tests of the real `ucu-island`: the vault, its approvals and what the daemon releases over its socket.

They build `native/ucu-island.swift` with `-D UCU_TESTING`, which makes a daemon that draws nothing, never becomes an
app, and reads the user's answers at the notch from a file. Every path, the socket and the key are relocated, so the
tests never touch the vault of whoever runs them.
"""
import hashlib
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "native/ucu-island.swift"
KEY, OTHER_KEY = "ab" * 32, "cd" * 32


def built_island():
    """The test build of the island, compiled once for each version of its source."""
    swiftc = shutil.which("swiftc")
    if not swiftc:
        raise unittest.SkipTest("swiftc is not installed")
    digest = hashlib.sha256(SOURCE.read_bytes()).hexdigest()[:16]
    folder = Path(tempfile.gettempdir()) / "ucu-island-tests"
    target = folder / f"ucu-island-{digest}"
    if not target.exists():
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.iterdir():  # builds of other versions, unless another checkout's tests may be running them
            if time.time() - old.stat().st_mtime > 86400:
                old.unlink(missing_ok=True)
        building = folder / f"building-{os.getpid()}"
        done = subprocess.run([swiftc, "-D", "UCU_TESTING", "-Onone", str(SOURCE), "-o", str(building)],
                              capture_output=True, text=True)
        if done.returncode:
            raise AssertionError(f"ucu-island does not build:\n{done.stderr[-3000:]}")
        os.replace(building, target)
    return target


class Island:
    """A scratch vault and, once started, a daemon serving it."""

    def __init__(self, test, key=KEY):
        self.test, self.binary = test, built_island()
        self.home = Path(tempfile.mkdtemp(prefix="ucu-i-", dir="/tmp"))  # a socket's path is short
        test.addCleanup(shutil.rmtree, self.home, True)
        self.socket = self.home / "island.sock"
        self.vault, self.approvals = self.home / "vault.enc", self.home / "approvals.json"
        self.answers, self.prompts = self.home / "answers", self.home / "prompts"
        self.keychain = self.home / "keychain"
        self.keychain.mkdir()
        security = self.home / "security"
        security.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{ROOT / "tests/fake_security.py"}" "$@"\n')
        security.chmod(0o755)
        self.env = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": str(self.home),
            "CFFIXED_USER_HOME": str(self.home),  # where the daemon looks for anything it has no variable for
            "UCU_ISLAND_SOCKET": str(self.socket), "UCU_ISLAND_LOCK": str(self.home / "island.lock"),
            "UCU_VAULT_PATH": str(self.vault), "UCU_APPROVALS_PATH": str(self.approvals),
            "UCU_AUTH_PREFS_PATH": str(self.home / "auth-prefs.json"),
            "UCU_ACCOUNTS_PATH": str(self.home / "accounts.json"),
            "UCU_KEYCHAIN_SERVICE": f"com.ucu.vault.test-{self.home.name}",
            "UCU_ISLAND_TEST_ANSWERS": str(self.answers), "UCU_ISLAND_TEST_PROMPTS": str(self.prompts),
            "UCU_SECURITY_TOOL": str(security), "FAKE_KEYCHAIN": str(self.keychain),
        }
        self.use_key(key)
        self.process = None

    def use_key(self, key):
        """Give the vault a key directly, or with None have it read and make its key in the (fake) Keychain."""
        self.env.pop("UCU_VAULT_TEST_KEY", None)
        if key:
            self.env["UCU_VAULT_TEST_KEY"] = key

    # --- the daemon ---------------------------------------------------------
    def start(self):
        self.process = subprocess.Popen([str(self.binary), "serve"], env=self.env, stdin=subprocess.DEVNULL,
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.test.addCleanup(self.stop)
        until = time.monotonic() + 10
        while time.monotonic() < until:
            try:
                if self.send(op="ping").get("ok"):
                    return self
            except OSError:
                time.sleep(0.02)
        raise AssertionError("ucu-island did not start")

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            self.process.wait(5)
        self.process = None

    def restart(self):
        self.stop()
        return self.start()

    def send(self, **request):
        with socket.socket(socket.AF_UNIX) as link:
            link.settimeout(15)
            link.connect(str(self.socket))
            link.sendall((json.dumps(request) + "\n").encode())
            return json.loads(link.makefile().readline())

    def answer(self, *answers):
        """What the user will answer at the notch to the prompts that come next."""
        self.answers.write_text("\n".join(answers) + "\n")

    def asked(self, kind="approve"):
        """The prompts the notch has shown so far."""
        if not self.prompts.exists():
            return []
        shown = [json.loads(line) for line in self.prompts.read_text().splitlines()]
        return [prompt for prompt in shown if prompt["kind"] == kind]

    def store(self, entry_id, secret, **more):
        reply = self.send(op="vault_store", id=entry_id, secret=secret, toast=False, **more)
        self.test.assertTrue(reply.get("ok"), reply)
        return reply["entry"]

    def resolve(self, entry_id, **target):
        return self.send(op="vault_resolve", id=entry_id, timeout_seconds=1, **target)

    def remembered(self):
        return json.loads(self.approvals.read_text()) if self.approvals.exists() else []

    # --- the command line, which opens the vault without a daemon ------------
    def cli(self, *arguments, stdin=""):
        return subprocess.run([str(self.binary), "vault", *arguments], env=self.env, input=stdin,
                              capture_output=True, text=True, timeout=30)

    def listed(self):
        done = self.cli("list")
        self.test.assertEqual(done.returncode, 0, done.stderr)
        return [entry["id"] for entry in json.loads(done.stdout)]


class DaemonTest(unittest.TestCase):
    def test_keeps_a_secret_and_types_it_only_where_it_belongs(self):
        island = Island(self).start()
        entry = island.store("github", "gh-password-1234", kind="login", domains=["github.com"], username="beto")
        self.assertEqual((entry["id"], entry["preview"]), ("github", "••••••••"))
        self.assertNotIn("gh-password-1234", json.dumps(island.send(op="vault_list")))
        there = island.resolve("github", target_domain="gist.github.com")
        self.assertEqual((there["decision"], there["secret"], there["username"]), ("approved", "gh-password-1234", "beto"))
        elsewhere = island.resolve("github", target_domain="evilgithub.com")
        self.assertFalse(elsewhere["ok"])
        self.assertNotIn("secret", elsewhere)
        self.assertEqual(island.asked(), [])  # its own site needs no prompt, and nothing was drawn to ask
        self.assertEqual(island.restart().send(op="vault_list")["items"][0]["id"], "github")  # it was saved


if __name__ == "__main__":
    unittest.main()
