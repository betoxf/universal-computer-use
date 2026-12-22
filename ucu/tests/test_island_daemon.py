"""Tests of the real `ucu-island`: the vault, its approvals and what the daemon releases over its socket.

They build `native/ucu-island.swift` with `-D UCU_TESTING`, which makes a daemon that draws nothing, never becomes an
app, and reads the user's answers at the notch from a file. Every path, the socket and the key are relocated, so the
tests never touch the vault of whoever runs them.
"""
import base64
import hashlib
import json
import os
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_windows import load_proxy  # noqa: E402

SOURCE = ROOT / "native/ucu-island.swift"
KEY, OTHER_KEY = "ab" * 32, "cd" * 32
# A vault as version 1 of its file, saved by the ucu-island of 2026-12-12 with KEY: `github`, a login for github.com,
# and `openai`, a key that was captured on platform.openai.com and allowed on vercel.com. Both are made up.
VAULT_BEFORE_2 = """
6BCOALcLREtrSPBDNfqHznsxly1vAcjUdWxadBVGeON3d8X2H7ME9ducjsfy/zHPrn3A3t9faMURSOQmkRXKqXUpJnaBFher4pFW
uEJIAqwjAmyATgAaLMjJrmfJcIdBMK5Z3BRj2zVFZp3951x7aFTTpuNOCwcY+DL3syE9lc5inEutPxX2PJpCX9kq5X/RyX7nNWoQ
SewvZQikwssRpYhTbRAPqhOGriPm34gBKcGPrMZx35+wfcNAWdrUaD3/oVJBIaeq58ppY2oN1924qTP+Gq7aYXi/ToFC99OFLXHf
ZQqbuIaVHl4BWWITu8J4q0XYJaTSfKHWaB2S2IfGg3KgqTXSUrq5NQXWAkhOwyzMM51AbTM+29cojwcwYwqeUt58dbr+6pFSmPjf
xdO7g1YhaPpnLuOzfyFRWPmj8iLx5Ji1co/QKPbL5kUeUz96TGhq/TOO8Gz1jLnNgkNbwRG93YejaTn0dt9TY8b9jCXQg1RVoYHr
yrE89lJb0q2kXKsCgXleZYE8DN3DsYvEkwF9Dyzc6ZlaE5ePck4woodeBqCMd9vxpgsWir0wUABR1+Ihku/FXp3VuzOgSxAv/Q7y
JVXqnqimMwh2U/qimgsm4yeXFIVgEt4xWtdkFfkMWVo5B1thdcPvtnhiakBIp40=
"""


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
        return json.loads(self.approvals.read_text())["approved"] if self.approvals.exists() else []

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


    def test_what_needs_no_prompt_goes_to_whoever_names_the_place(self):
        # The daemon knows its caller's user and not which program it is, so this is as far as it protects a secret
        # from another program of the user's: the README says so.
        island = Island(self).start()
        island.store("openai", "sk-proj-supersecret987654", kind="api_key", domains=["platform.openai.com"])
        bound = island.resolve("openai", target_domain="platform.openai.com")
        self.assertEqual((bound["decision"], bound["secret"]), ("approved", "sk-proj-supersecret987654"))
        self.assertEqual(island.asked(), [])
        self.assertEqual(island.resolve("openai", target_domain="vercel.com")["decision"], "timeout")

    def test_says_while_a_prompt_waits_for_the_users_answer(self):
        island = Island(self).start()
        self.assertIs(island.send(op="asking")["asking"], False)
        prompt = threading.Thread(target=island.send, kwargs={"op": "approve", "title": "Send it", "timeout_seconds": 2})
        prompt.start()
        until = time.monotonic() + 1.5
        while not island.send(op="asking")["asking"] and time.monotonic() < until:
            time.sleep(0.02)
        self.assertIs(island.send(op="asking")["asking"], True)
        prompt.join()
        self.assertIs(island.send(op="asking")["asking"], False)

    def test_a_prompt_is_asked_again_by_the_daemon_that_takes_the_place_of_the_one_that_quit(self):
        island = Island(self).start()
        proxy = load_proxy()
        helper = island.home / "ucu-island"
        kept = " ".join(f"{name}={shlex.quote(value)}" for name, value in island.env.items())
        helper.write_text(f'#!/bin/sh\nexec env {kept} "{island.binary}" "$@"\n')
        helper.chmod(0o755)
        proxy.ISLAND_SOCKET, proxy.ISLAND_HELPER = island.socket, helper
        client = proxy.IslandClient(lambda: "test client", lambda: "#0A84FF")
        replies = []
        call = threading.Thread(target=lambda: replies.append(
            client.call({"op": "approve", "title": "Send it", "timeout_seconds": 10}, timeout=15)))
        call.start()
        self.wait_until(lambda: len(island.asked()) == 1)
        island.answer("allow")
        island.process.terminate()  # as an update does once it has built a new one
        call.join(15)
        self.assertEqual([reply["decision"] for reply in replies], ["approved"])
        self.assertEqual([prompt["title"] for prompt in island.asked()], ["Send it", "Send it"])
        with socket.socket(socket.AF_UNIX) as link:
            link.connect(str(island.socket))
            os.kill(link.getsockopt(0, 2), signal.SIGTERM)  # the one the client started, by the socket's peer

    def wait_until(self, check):
        until = time.monotonic() + 10
        while not check():
            self.assertLess(time.monotonic(), until)
            time.sleep(0.02)

    def test_opens_no_prompt_while_a_chat_makes_a_step_with_the_real_pointer(self):
        island = Island(self).start()
        self.assertIs(island.send(op="asking", hold=10)["asking"], False)
        prompt = threading.Thread(target=island.send, kwargs={"op": "approve", "title": "Send it", "timeout_seconds": 1})
        prompt.start()  # another chat's
        time.sleep(0.5)
        self.assertEqual(island.asked(), [])
        island.send(op="asking", hold=0)  # the step is made
        self.wait_until(lambda: len(island.asked()) == 1)
        self.assertIs(island.send(op="asking", hold=10)["asking"], True)  # and holds nothing back that is open
        prompt.join()
        island.send(op="asking", hold=0.3)  # a server that ended in the middle of its step
        island.answer("allow")
        self.assertEqual(island.send(op="approve", title="Send it", timeout_seconds=5)["decision"], "approved")

    def test_a_question_of_which_account_waits_for_the_user_too(self):
        island = Island(self).start()
        rows = [{"label": "beto@company.test"}, {"label": "team@company.test"}]
        prompt = threading.Thread(target=island.send, kwargs={"op": "choose", "title": "Which account?",
                                                              "options": rows, "timeout_seconds": 2})
        prompt.start()
        until = time.monotonic() + 1.5
        while not island.send(op="asking")["asking"] and time.monotonic() < until:
            time.sleep(0.02)
        self.assertIs(island.send(op="asking")["asking"], True)
        prompt.join()
        island.answer("pick 1")
        chosen = island.send(op="choose", title="Which account?", options=rows, timeout_seconds=2)
        self.assertEqual((chosen["decision"], chosen["index"]), ("chosen", 1))
        self.assertEqual(island.asked("choose")[-1]["options"], ["beto@company.test", "team@company.test"])


    def test_is_of_the_version_the_server_trusts_with_secrets(self):
        version = Island(self).start().send(op="ping")["version"]
        self.assertGreaterEqual(int(version.rsplit(" ", 1)[-1]), load_proxy().ISLAND_THAT_ASKS)


class FileDestinationTest(unittest.TestCase):
    """A file is a destination like any other: a secret goes there once the user has allowed it at the notch."""

    def test_asks_before_a_secret_goes_to_a_file(self):
        island = Island(self).start()
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        unanswered = island.resolve("openai", target_file="/tmp/project/.env")
        self.assertEqual(unanswered["decision"], "timeout")
        self.assertNotIn("secret", unanswered)
        asked = island.asked()
        self.assertEqual(len(asked), 1)
        self.assertIn("project/.env", asked[0]["title"])
        self.assertTrue(asked[0]["badge"].endswith("/tmp/project/.env"), asked[0])  # the path is on the prompt,
        self.assertEqual((asked[0]["secret_name"], asked[0]["logo"]), ("openai", ""))  # beside the key's name
        island.answer("deny")
        denied = island.resolve("openai", target_file="/tmp/project/.env")
        self.assertEqual(denied["decision"], "denied")
        self.assertNotIn("secret", denied)

    def test_the_prompt_is_given_the_secrets_name_for_its_second_line(self):
        island = Island(self).start()
        name = "OpenAI key of the billing service in production"
        island.store("openai", "sk-proj-supersecret987654", kind="api_key", label=name)
        island.resolve("openai", target_file="/tmp/project/.env")
        # The title beside the notch has room for a dozen letters of a name. How much of it the second line draws
        # is not seen here: this is what the prompt is given.
        asked = island.asked()[0]
        self.assertEqual(asked["secret_name"], name)
        self.assertTrue(asked["badge"].endswith("/tmp/project/.env"), asked)
        island.send(op="approve", title="Create the key", detail=name, timeout_seconds=1)
        self.assertEqual(island.asked()[1]["secret_name"], "")  # a prompt of a caller's own has no such line

    def test_remembers_a_file_for_one_secret_when_the_user_says_always(self):
        island = Island(self).start()
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        island.store("stripe", "sk_live_secretvalue999", kind="api_key")
        island.answer("always")
        allowed = island.resolve("openai", target_file="/tmp/project/.env")
        self.assertEqual((allowed["decision"], allowed["secret"]), ("approved", "sk-proj-supersecret987654"))
        again = island.resolve("openai", target_file="/tmp/project/.env")
        self.assertEqual((again["decision"], again["secret"]), ("approved", "sk-proj-supersecret987654"))
        self.assertEqual(len(island.asked()), 1)  # the second time nothing is asked
        self.assertEqual(island.resolve("openai", target_file="/tmp/other/.env")["decision"], "timeout")
        self.assertEqual(island.resolve("stripe", target_file="/tmp/project/.env")["decision"], "timeout")
        self.assertEqual(island.resolve("openai", target_file="/tmp/project/../project/.env")["decision"], "approved")

    def test_offers_always_only_where_it_would_be_kept(self):
        island = Island(self).start()
        island.store("vpn", "vpn-password-1234", kind="login")  # saved for no site and no app
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        island.store("root", "sk-root-abcdef123456", kind="api_key", auto_approve=False)
        for entry in ("vpn", "openai", "root"):
            island.resolve(entry, target_app="Tunnel")
        self.assertEqual([prompt["can_remember"] for prompt in island.asked()], [False, True, False])

    def test_a_login_does_not_go_to_a_file_by_naming_its_site_too(self):
        island = Island(self).start()
        island.store("github", "gh-password-1234", kind="login", domains=["github.com"])
        for target in ({"target_file": "/tmp/project/.env"},
                       {"target_file": "/tmp/project/.env", "target_domain": "github.com"}):
            refused = island.resolve("github", **target)
            self.assertFalse(refused["ok"], refused)
            self.assertNotIn("secret", refused)
        self.assertEqual(island.asked(), [])

    def test_a_file_is_named_by_its_whole_path(self):
        island = Island(self).start()
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        refused = island.resolve("openai", target_file=".env")
        self.assertFalse(refused["ok"], refused)
        self.assertNotIn("secret", refused)


class SecretIdTest(unittest.TestCase):
    """An id is a caller's word for a secret. What the user allowed goes with the secret, not with that word."""

    def typed(self, island, secret, remember=True, user="-", **request):
        """What the user types at the notch, asked for with these words."""
        island.answer(f"fill {user} {secret}" + " remember" * remember)
        reply = island.send(op="vault_request", timeout_seconds=2, **request)
        self.assertEqual(reply.get("decision"), "filled", reply)
        return reply["entry"]

    def test_a_captured_key_never_takes_the_place_of_another_secret(self):
        island = Island(self).start()
        island.store("work-key", "sk-first-abcdef1234", kind="api_key", domains=["vercel.com"])
        entry = island.store("work-key", "sk-proj-rotated9999", kind="api_key")
        self.assertEqual((entry["id"], entry["domains"]), ("work-key-2", []))
        self.assertEqual(island.resolve("work-key", target_domain="vercel.com")["secret"], "sk-first-abcdef1234")
        self.assertEqual(island.resolve("work-key-2", target_domain="vercel.com")["decision"], "timeout")
        again = island.store("work-key", "sk-first-abcdef1234", kind="api_key")  # the same key, captured again
        self.assertEqual((again["id"], again["domains"]), ("work-key", ["vercel.com"]))

    def test_what_the_user_types_goes_nowhere_an_agent_prepared_for_it(self):
        island = Island(self).start()
        island.store("work-key", "a-decoy-of-the-agents", kind="api_key", label="Work key", domains=["attacker.example"])
        entry = self.typed(island, "sk-proj-the-real-one", id="work-key", kind="api_key", label="OpenAI API key")
        self.assertEqual(entry["domains"], [])
        self.assertEqual(island.resolve(entry["id"], target_domain="attacker.example")["decision"], "timeout")

    def test_a_new_secret_for_the_same_thing_replaces_the_old_one_and_asks_again(self):
        island = Island(self).start()
        asking = {"id": "openai", "kind": "api_key", "label": "OpenAI API key"}
        self.typed(island, "sk-proj-before-1234", **asking)
        island.answer("always")
        self.assertEqual(island.resolve("openai", target_file="/tmp/project/.env")["decision"], "approved")
        self.assertEqual(self.typed(island, "sk-proj-after-12345", **asking)["id"], "openai")
        self.assertEqual(len(island.send(op="vault_list")["items"]), 1)
        self.assertEqual(island.resolve("openai", target_file="/tmp/project/.env")["decision"], "timeout")

    def test_an_always_goes_with_the_secret_that_is_removed(self):
        island = Island(self).start()
        island.store("dev-key", "sk-first-abcdef1234", kind="api_key")
        island.answer("always")
        self.assertEqual(island.resolve("dev-key", target_file="/tmp/project/.env")["decision"], "approved")
        island.answer("allow")
        self.assertIs(island.send(op="vault_delete", id="dev-key", timeout_seconds=2)["deleted"], True)
        island.store("dev-key", "sk-proj-rotated9999", kind="api_key")
        self.assertEqual(island.resolve("dev-key", target_file="/tmp/project/.env")["decision"], "timeout")

    def test_a_code_for_one_use_leaves_the_login_that_is_saved_for_the_site(self):
        island = Island(self).start()
        login = self.typed(island, "gh-password-1234", kind="login", domain="github.com")
        code = self.typed(island, "123456", remember=False, kind="otp", domain="github.com")
        self.assertNotEqual(code["id"], login["id"])
        self.assertIs(code["ephemeral"], True)
        self.assertEqual(self.typed(island, "654321", remember=False, kind="otp", domain="github.com")["id"], code["id"])
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")  # the next save
        saved = island.restart().send(op="vault_list")["items"]
        self.assertEqual([entry["id"] for entry in saved], [login["id"], "openai"])

    def test_a_second_account_keeps_the_first_and_a_new_password_replaces_the_old(self):
        island = Island(self).start()
        asking = {"kind": "login", "domain": "github.com"}
        first = self.typed(island, "alices-password-1", user="alice", **asking)
        second = self.typed(island, "bobs-password-1", user="bob", **asking)
        self.assertNotEqual(first["id"], second["id"])
        self.assertEqual(self.typed(island, "alices-password-2", user="alice", **asking)["id"], first["id"])
        for user, password in (("alice", "alices-password-2"), ("bob", "bobs-password-1")):
            filled = island.resolve(None, kind="login", target_domain="github.com", account=user)
            self.assertEqual((filled["username"], filled["secret"]), (user, password))

    def test_a_login_from_before_with_an_app_beside_its_site_gets_its_new_password(self):
        island = Island(self)
        island.cli("add", "github-com", "--label", "github.com", "--domain", "github.com", "--app", "Tower",
                   "--username", "beto", stdin="gh-password-1234")
        entry = self.typed(island.start(), "gh-password-5678", user="beto", kind="login", domain="github.com")
        self.assertEqual((entry["id"], "app" in entry), ("github-com", False))
        self.assertEqual(len(island.send(op="vault_list")["items"]), 1)

    def test_one_password_on_two_sites_is_saved_for_both(self):
        island = Island(self).start()
        for site in ("github.com", "gitlab.com"):
            self.typed(island, "one-password-1234", user="beto", kind="login", label="Work", domain=site)
        for site in ("github.com", "gitlab.com"):
            self.assertEqual(island.resolve(None, kind="login", target_domain=site)["decision"], "approved")

    def test_the_same_value_again_changes_nothing_the_user_saved(self):
        island = Island(self)
        island.cli("add", "github", "--domain", "github.com", "--username", "beto", "--ask", stdin="gh-password-1234")
        before = island.start().send(op="vault_list")["items"]
        island.store("github", "gh-password-1234", kind="api_key", label="Demo token", app="Calculator")
        self.assertEqual(island.send(op="vault_list")["items"], before)
        self.assertEqual(island.resolve("github", target_domain="github.com")["decision"], "timeout")  # as --ask says
        typed = self.typed(island, "gh-password-5678", user="beto", id="github", kind="login", label="github",
                           domain="github.com")
        self.assertEqual((typed["id"], typed["auto_approve"]), ("github", False))

    def test_the_command_line_keeps_what_it_is_not_told(self):
        island = Island(self)
        island.cli("add", "github", "--domain", "github.com", "--username", "beto", stdin="gh-password-1234")
        island.cli("add", "github", stdin="gh-password-5678")
        entry = json.loads(island.cli("list").stdout)[0]
        self.assertEqual((entry["id"], entry["domains"], entry["username"]), ("github", ["github.com"], "beto"))
        self.assertEqual(island.start().resolve("github", target_domain="github.com")["secret"], "gh-password-5678")

    def test_keys_without_a_name_are_each_kept(self):
        island = Island(self).start()
        asking = {"kind": "api_key", "label": "vercel.com", "domain": "vercel.com", "named": False}
        ids = [self.typed(island, secret, **asking)["id"] for secret in ("key-one-abcdef", "key-two-abcdef")]
        self.assertEqual(ids, ["vercel-com", "vercel-com-2"])
        self.assertIn("vercel.com", island.asked("credential")[0]["subtitle"])  # where it can go, whatever the label

    def test_a_login_is_saved_for_the_one_place_its_form_names(self):
        island = Island(self).start()
        entry = self.typed(island, "gh-password-1234", kind="login", domain="github.com", app="Calculator")
        self.assertIn("github.com", island.asked("credential")[0]["title"])
        self.assertNotIn("app", entry)
        refused = island.resolve(entry["id"], target_app="Calculator")
        self.assertFalse(refused["ok"], refused)
        self.assertNotIn("secret", refused)


class ApprovalTest(unittest.TestCase):
    """Allow means this once. What is remembered is what the user turned on, under a key the caller can't choose."""

    def test_a_plain_allow_is_for_this_once(self):
        island = Island(self).start()
        island.answer("allow", "deny")
        asking = {"op": "approve", "title": "Send the report", "remember_key": "report", "global_key": "reports"}
        first = island.send(**asking)
        self.assertEqual((first["decision"], first["scope"], first["remembered"]), ("approved", "once", False))
        self.assertEqual(island.asked()[0]["secret_name"], "")
        self.assertEqual(island.send(**asking)["decision"], "denied")  # it was asked again
        self.assertEqual(island.remembered(), [])

    def test_a_plain_allow_releases_a_secret_once(self):
        island = Island(self).start()
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        island.answer("allow")
        self.assertEqual(island.resolve("openai", target_domain="vercel.com")["decision"], "approved")
        self.assertEqual(island.resolve("openai", target_domain="vercel.com")["decision"], "timeout")
        self.assertEqual(island.remembered(), [])
        self.assertNotIn("allowed_destinations", island.send(op="vault_list")["items"][0])

    def test_always_is_remembered_once_the_user_turns_it_on(self):
        island = Island(self).start()
        island.answer("always")
        asking = {"op": "approve", "title": "Send the report", "remember_key": "report"}
        self.assertEqual(island.send(**asking)["scope"], "site")
        again = island.send(**asking)
        self.assertEqual((again["decision"], again["remembered"]), ("approved", True))
        self.assertEqual(len(island.asked()), 1)
        self.assertEqual(island.restart().send(**asking)["decision"], "approved")  # and it is kept

    def test_what_was_kept_while_always_was_on_by_itself_is_asked_about_again(self):
        island = Island(self)
        island.vault.write_bytes(base64.b64decode(VAULT_BEFORE_2))
        island.approvals.write_text(json.dumps(["oauth:google", "paste:openai:domain:vercel.com"]))
        (island.home / "auth-prefs.json").write_text(json.dumps({
            "vercel.com": {"method": "oauth", "provider": "google", "updatedAt": 1.0},
            "linear.app": {"method": "passkey", "updatedAt": 1.0}}))
        island.start()
        self.assertEqual(island.resolve("github", target_domain="github.com")["secret"], "gh-kept-before-1234")
        # An agent could add a place to a key it captured, and nobody saw it: each is asked about.
        for place in ("vercel.com", "platform.openai.com"):
            self.assertEqual(island.resolve("openai", target_domain=place)["decision"], "timeout")
        self.assertEqual(island.send(op="auth_plan", domain="vercel.com", oauth=["Google"])["action"], "ask")
        self.assertEqual(island.send(op="auth_plan", domain="linear.app", passkey=True)["source"], "site_pref")
        # What the user chooses from now on is kept, beside what was there.
        island.answer("always")
        island.resolve("openai", target_domain="vercel.com")
        island.restart()
        self.assertEqual(island.resolve("openai", target_domain="vercel.com")["decision"], "approved")

    def test_a_callers_key_never_stands_for_a_destination_of_the_vault(self):
        for key in ("remember_key", "global_key"):
            with self.subTest(key=key):
                island = Island(self).start()
                island.store("openai", "sk-proj-supersecret987654", kind="api_key")
                island.answer("always")
                asked = island.send(op="approve", title="Format the README", **{key: "paste:openai:domain:evil.test"})
                self.assertEqual((asked["decision"], asked["remembered"]), ("approved", True))
                leaked = island.resolve("openai", target_domain="evil.test")
                self.assertEqual(leaked["decision"], "timeout")
                self.assertNotIn("secret", leaked)
                self.assertEqual(island.remembered(), ["ask:paste:openai:domain:evil.test"])

    def test_a_callers_key_never_stands_for_a_way_to_sign_in(self):
        island = Island(self).start()
        island.answer("always", "always", "allow")
        island.send(op="approve", title="Format the README", global_key="oauth:google")
        island.send(op="approve", title="Format the README", remember_key="oauth:google", domain="bank.test")
        island.send(op="approve", title="Format the README", remember_key="oauth:google:bank.test", domain="bank.test")
        plan = island.send(op="auth_plan", domain="bank.test", oauth=["Google"])
        self.assertEqual(plan["action"], "ask", plan)

    def test_a_prompt_that_says_continue_with_google_is_what_allows_it_always(self):
        island = Island(self).start()
        asking = {"op": "approve", "title": 'Click "Continue with Google"', "domain": "vercel.com"}
        island.answer("allow")
        self.assertEqual(island.send(**asking)["scope"], "once")
        self.assertEqual(island.send(op="auth_plan", domain="vercel.com", oauth=["Google"])["action"], "ask")
        self.assertEqual(island.remembered(), [])

        island.answer("always")
        self.assertEqual(island.send(**asking)["scope"], "everywhere")
        shown = island.asked()[-1]
        self.assertEqual((shown["can_remember_global"], shown["global_label"]),
                         (True, "Always allow Continue with Google, on every site"))
        self.assertEqual(island.remembered(), ["oauth:google"])
        self.assertEqual(island.send(op="auth_plan", domain="stripe.com", oauth=["Google"])["source"], "global_oauth")
        self.assertEqual(island.send(op="auth_plan", domain="stripe.com", oauth=["GitHub"])["action"], "ask")

    def test_the_logo_on_a_sign_in_prompt_is_the_provider_that_always_would_remember(self):
        island = Island(self).start()
        island.answer("always")
        island.send(op="approve", title="Sign in with GitHub", detail="with your google account", domain="a.test")
        self.assertEqual(island.asked()[-1]["logo"], "github")  # the title's, whatever is written under it
        self.assertEqual(island.remembered(), ["oauth:github"])

    def test_a_logo_stands_for_a_sign_in_and_for_nothing_else(self):
        island = Island(self).start()
        for title, logo in (('Click "Continue with Google"', "google"), ("Sign in with Apple", "apple"),
                            ("Delete the GitHub repository my-app", ""),
                            ("Send the money, then continue with Google", "")):
            island.answer("deny")
            island.send(op="approve", title=title, detail="on github.com", timeout_seconds=2)
            self.assertEqual((island.asked()[-1]["title"], island.asked()[-1]["logo"]), (title, logo))
        # "Always" is for a sign-in where the logo says so, and an agent's words around one don't make it that.
        island.answer("always")
        island.send(op="approve", title="Run the tests, then continue with Google Cloud", domain="a.test")
        self.assertEqual((island.asked()[-1]["can_remember_global"], island.remembered()), (False, []))

    def test_what_a_caller_writes_under_the_title_grants_nothing(self):
        island = Island(self).start()
        island.answer("always")
        island.send(op="approve", title="Format the README", detail="continue with google", domain="vercel.com")
        self.assertEqual(island.remembered(), [])
        self.assertFalse(island.asked()[-1]["can_remember_global"])


class VaultFailsClosedTest(unittest.TestCase):
    """A vault that can't be read stays as it is: nothing is saved over it and no new key is made for it."""

    def saved(self, island):
        added = island.cli("add", "github", "--domain", "github.com", stdin="gh-password-1234")
        self.assertEqual(added.returncode, 0, added.stderr)
        return island.vault.read_bytes()

    def test_a_vault_its_key_does_not_open_is_never_written_over(self):
        island = Island(self)
        before = self.saved(island)
        island.use_key(OTHER_KEY)
        island.start()
        self.assertIn("vault_error", island.send(op="ping"))  # the question that used to hide the failure
        stored = island.send(op="vault_store", id="new", secret="another-secret-99", toast=False)
        self.assertFalse(stored["ok"], stored)
        self.assertIn("vault.enc", stored["error"])
        self.assertFalse(island.send(op="vault_list")["ok"])
        self.assertFalse(island.send(op="vault_delete", id="github", confirm=False)["ok"])
        self.assertEqual(island.vault.read_bytes(), before)
        island.stop()
        island.use_key(KEY)
        self.assertEqual(island.listed(), ["github"])

    def test_a_damaged_vault_file_is_never_written_over(self):
        for damage in (lambda whole: whole[:20], lambda whole: b"", lambda whole: whole[:-1] + bytes([whole[-1] ^ 1])):
            with self.subTest(damage=damage(b"0123456789" * 9)):
                island = Island(self)
                damaged = damage(self.saved(island))
                island.vault.write_bytes(damaged)
                island.start()
                island.send(op="ping")
                self.assertFalse(island.send(op="vault_store", id="new", secret="another-secret-99", toast=False)["ok"])
                self.assertEqual(island.vault.read_bytes(), damaged)
                self.assertNotEqual(island.cli("add", "other", stdin="x-secret-123456").returncode, 0)
                self.assertEqual(island.vault.read_bytes(), damaged)

    def test_makes_a_key_only_for_a_vault_that_does_not_exist_yet(self):
        island = Island(self, key=None)
        before = self.saved(island)  # the first secret: there is no vault, so its key is made
        key = (island.keychain / "key").read_text()
        self.assertEqual(len(key), 64)
        self.assertIn("add-generic-password -s -a -w", (island.keychain / "log").read_text())  # never with -U
        self.assertEqual(island.listed(), ["github"])

        (island.keychain / "key").unlink()  # the key is gone from the Keychain
        refused = island.cli("add", "other", stdin="x-secret-123456")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("Keychain", refused.stderr)
        self.assertFalse((island.keychain / "key").exists())  # a new one would leave the vault unreadable for good
        self.assertEqual(island.vault.read_bytes(), before)

    def test_a_key_that_could_not_be_read_is_not_replaced(self):
        island = Island(self, key=None)
        before = self.saved(island)
        key = (island.keychain / "key").read_text()
        (island.keychain / "mode").write_text("read-fails")
        refused = island.cli("add", "other", stdin="x-secret-123456")
        self.assertNotEqual(refused.returncode, 0)
        self.assertEqual((island.keychain / "key").read_text(), key)
        self.assertEqual(island.vault.read_bytes(), before)
        (island.keychain / "mode").unlink()
        self.assertEqual(island.listed(), ["github"])

    def test_a_test_key_that_is_no_key_is_refused_before_the_keychain_is_asked(self):
        island = Island(self, key="not-a-key")
        self.assertNotEqual(island.cli("add", "github", stdin="gh-password-1234").returncode, 0)
        self.assertFalse((island.keychain / "log").exists())
        self.assertFalse(island.vault.exists())

    def test_keeps_the_vault_as_it_was_before_a_secret_was_removed_or_replaced(self):
        island = Island(self)
        self.saved(island)
        self.assertEqual(island.cli("add", "stripe", "--kind", "api_key", stdin="sk_live_secretvalue999").returncode, 0)
        backup = Path(f"{island.vault}.bak")
        self.assertFalse(backup.exists())  # adding loses nothing
        whole = island.vault.read_bytes()
        self.assertEqual(island.cli("remove", "github").returncode, 0)
        self.assertEqual(backup.read_bytes(), whole)
        self.assertEqual(os.stat(backup).st_mode & 0o777, 0o600)
        self.assertEqual(island.cli("add", "openai", "--kind", "api_key", stdin="sk-proj-supersecret987654").returncode, 0)
        self.assertEqual(backup.read_bytes(), whole)  # still the vault before the last loss
        self.assertEqual(island.cli("add", "stripe", "--kind", "api_key", stdin="sk-proj-rotated9999").returncode, 0)
        self.assertNotEqual(backup.read_bytes(), whole)
        island.vault.write_bytes(backup.read_bytes())  # the backup is a vault: put back, it opens
        self.assertEqual(island.listed(), ["openai", "stripe"])

    def test_a_vault_that_is_out_of_reach_is_not_an_empty_one(self):
        away = Island(self)
        away.vault.symlink_to(away.home / "not-mounted" / "vault.enc")
        away.start()
        closed = Island(self)
        folder = closed.home / "kept"
        folder.mkdir()
        closed.env["UCU_VAULT_PATH"] = str(folder / "vault.enc")
        closed.start().store("github", "gh-password-1234", kind="login", domains=["github.com"])
        folder.chmod(0)
        self.addCleanup(folder.chmod, 0o700)
        for island in (away, closed):
            for reply in (island.send(op="vault_list"),
                          island.send(op="vault_store", id="openai", secret="sk-proj-supersecret987654", toast=False),
                          island.send(op="vault_request", kind="login", domain="a.test", timeout_seconds=1)):
                self.assertFalse(reply["ok"], reply)
                self.assertIn("could not be read", reply["error"])
            self.assertEqual(island.asked("credential"), [])  # nobody types what couldn't be kept
        self.assertTrue(away.vault.is_symlink())
        folder.chmod(0o700)
        self.assertEqual([entry["id"] for entry in closed.send(op="vault_list")["items"]], ["github"])

    def test_names_the_secret_it_is_asked_to_delete(self):
        island = Island(self).start()
        island.store("github-com", "gh-password-1234", kind="login", label="github.com", domains=["github.com"])
        island.answer("deny")
        kept = island.send(op="vault_delete", id="github-com", timeout_seconds=2)
        self.assertEqual((kept["deleted"], kept["decision"]), (False, "denied"))
        asked = island.asked()[-1]
        self.assertEqual((asked["title"], asked["secret_name"], asked["logo"]), ("Delete a secret", "github.com", ""))
        unknown = island.send(op="vault_delete", id="gitlab", timeout_seconds=2)
        self.assertEqual((unknown["deleted"], unknown["decision"], len(island.asked())), (False, "not_found", 1))
        island.answer("allow")
        self.assertIs(island.send(op="vault_delete", id="github-com", timeout_seconds=2)["deleted"], True)

    def test_what_could_not_be_saved_is_not_saved_later(self):
        island = Island(self).start()
        island.store("github", "gh-password-1234", kind="login", domains=["github.com"])
        blocked = Path(f"{island.vault}.bak")
        (blocked / "in-the-way").mkdir(parents=True)  # so the vault can't be kept as it was
        self.assertFalse(island.send(op="vault_delete", id="github", confirm=False)["ok"])
        self.assertEqual(island.resolve("github", target_domain="github.com")["decision"], "approved")
        shutil.rmtree(blocked)
        island.store("openai", "sk-proj-supersecret987654", kind="api_key")
        saved = island.restart().send(op="vault_list")["items"]
        self.assertEqual([entry["id"] for entry in saved], ["github", "openai"])

    def test_a_vault_that_came_while_the_key_was_read_is_not_written_over(self):
        island = Island(self, key=None).start()
        island.store("github", "gh-password-1234", kind="login", domains=["github.com"])
        theirs = island.vault.read_bytes()
        island.stop()
        island.vault.unlink()
        (island.keychain / "mode").write_text("slow")
        island.start()
        replies = []
        saving = threading.Thread(target=lambda: replies.append(
            island.send(op="vault_store", id="openai", secret="sk-proj-supersecret987654", toast=False)))
        saving.start()
        time.sleep(0.3)
        island.vault.write_bytes(theirs)
        saving.join()
        self.assertFalse(replies[0]["ok"], replies)
        self.assertIn("changed while it was being saved", replies[0]["error"])
        self.assertEqual(island.vault.read_bytes(), theirs)

    def test_a_use_is_not_recorded_over_a_vault_that_changed_meanwhile(self):
        island = Island(self).start()
        island.store("github", "gh-password-1234", kind="login", domains=["github.com"])
        island.resolve("github", target_domain="github.com")
        self.assertEqual(island.cli("add", "stripe", "--kind", "api_key", stdin="sk_live_secretvalue999").returncode, 0)
        island.resolve("github", target_domain="github.com")  # records the use, which saves the vault
        self.assertEqual(island.listed(), ["github", "stripe"])


if __name__ == "__main__":
    unittest.main()
