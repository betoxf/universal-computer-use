"""The notch's list of what ucu needs: when a chat's server sends it, reads it again, and puts it off."""
import json
import os
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_proxy import Proxy  # noqa: E402

ALL = {"host": "Terminal", "accessibility": True, "screen_recording": True,
       "automation": {"Safari": "granted", "Google Chrome": "not installed"}}
PUT_OFF = "Library/Application Support/ucu/permissions-put-off.json"


class ListingProxy(Proxy):
    """A server whose ucu-window answers `permissions` from a file, beside a stand-in for the notch app that answers
    the list as `answers` says: one reply for each time it is sent, the last one from then on."""

    def __init__(self, test, report, answers=({"ok": True, "showing": True, "closed": False},), island=True):
        usual, tempfile.tempdir = tempfile.tempdir, "/tmp"  # a Unix socket's path has to be short
        try:
            with mock.patch.dict(os.environ, {"UCU_PERMISSIONS_EVERY": "0.1", "UCU_PERMISSIONS_WATCH": "1.5"}):
                super().__init__(test)
        finally:
            tempfile.tempdir = usual
        self.root = Path(self.home.name)
        self.report(report)
        helper = self.root / ".local/bin/ucu-window"
        helper.write_text(f'#!/bin/sh\n[ "$1" = permissions ] && cat "{self.root}/permissions.json"\nexit 0\n')
        helper.chmod(0o755)
        started = self.root / ".local/bin/ucu-island"  # the notch app, were the server to start one
        started.write_text(f'#!/bin/sh\ntouch "{self.root}/island-started"\n')
        started.chmod(0o755)
        self.answers, self.listed = list(answers), []
        if island:
            path = self.root / "Library/Application Support/ucu/island.sock"
            self.listener = socket.socket(socket.AF_UNIX)
            self.listener.bind(str(path))
            self.listener.listen()
            test.addCleanup(self.listener.close)
            threading.Thread(target=self.serve, daemon=True).start()

    def report(self, report):
        (self.root / "permissions.json").write_text(json.dumps(report))

    def serve(self):
        while True:
            try:
                link, _ = self.listener.accept()
            except OSError:
                return
            with link:
                line = link.makefile().readline()
                if not line:
                    continue
                asked = json.loads(line)
                reply = {"ok": True}
                if asked.get("op") == "permissions":
                    self.listed.append(asked)
                    reply = self.answers.pop(0) if len(self.answers) > 1 else self.answers[0]
                link.sendall((json.dumps(reply) + "\n").encode())

    def states(self, sent):
        return {row["key"]: row["state"] for row in sent["rows"]}

    def settle(self, seconds=0.6):
        time.sleep(seconds)
        return list(self.listed)

    def put_off(self):
        try:
            return json.loads((self.root / PUT_OFF).read_text())
        except OSError:
            return None


class PermissionListTest(unittest.TestCase):
    def test_nothing_missing_sends_no_list_and_starts_no_notch_app(self):
        proxy = ListingProxy(self, ALL, island=False)
        self.assertIn("instructions", proxy.initialize()["result"])
        time.sleep(0.6)
        self.assertFalse((proxy.root / "island-started").exists())

    def test_a_helper_that_cannot_say_sends_no_list(self):
        proxy = ListingProxy(self, {})
        (proxy.root / "permissions.json").write_text("args: permissions\n")  # as a helper from before it could say
        proxy.initialize()
        self.assertEqual(proxy.settle(), [])

    def test_control_macos_has_not_asked_about_is_no_reason_for_the_list(self):
        proxy = ListingProxy(self, {**ALL, "automation": {"Safari": "not asked", "Google Chrome": "not installed"}})
        proxy.initialize()
        self.assertEqual(proxy.settle(), [])

    def test_something_missing_is_listed_once_and_read_again_until_it_is_granted(self):
        proxy = ListingProxy(self, {**ALL, "screen_recording": False})
        started = time.monotonic()
        proxy.initialize()
        self.assertLess(time.monotonic() - started, 1.0)  # the chat's start doesn't wait for the list
        proxy.wait_until(lambda: len(proxy.listed) >= 2)
        first, second = proxy.listed[:2]
        self.assertEqual(first["host"], "Terminal")
        self.assertNotIn("update", first)
        self.assertEqual(proxy.states(first)["screen_recording"], "missing")
        self.assertTrue(second["update"])
        self.assertEqual(second["session_id"], first["session_id"])
        self.assertEqual(first["who"], second["who"])  # the notch says whose list it is

        proxy.send({"method": "notifications/initialized"})  # a client that connects again gets no second list
        time.sleep(0.5)
        self.assertEqual(sum(1 for said in proxy.listed if not said.get("update")), 1)
        proxy.report(ALL)
        proxy.wait_until(lambda: proxy.states(proxy.listed[-1])["screen_recording"] == "granted")
        sent = len(proxy.listed)
        self.assertEqual(len(proxy.settle()), sent)  # all granted: the notch app takes the list down by itself
        self.assertEqual(sum(1 for said in proxy.listed if not said.get("update")), 1)
        self.assertIsNone(proxy.put_off())

    def test_a_row_that_can_no_longer_be_read_stays_missing(self):
        proxy = ListingProxy(self, {**ALL, "screen_recording": False, "automation": {"Safari": "denied"}})
        proxy.initialize()
        proxy.wait_until(lambda: len(proxy.listed) >= 2)
        (proxy.root / "permissions.json").write_text("")  # the helper fails for once
        sent = len(proxy.listed)
        proxy.wait_until(lambda: len(proxy.listed) >= sent + 2)
        proxy.report({**ALL, "screen_recording": False, "automation": {"Safari": "not running"}})  # the browser quit
        sent = len(proxy.listed)
        proxy.wait_until(lambda: len(proxy.listed) >= sent + 2)
        for said in proxy.listed:
            self.assertEqual(said["host"], "Terminal")
            states = proxy.states(said)
            self.assertEqual((states["screen_recording"], states["automation_safari"]), ("missing", "missing"), said)

    def test_closed_by_the_user_what_is_missing_is_put_off_for_that_host(self):
        closed = {"ok": True, "showing": False, "closed": True}
        proxy = ListingProxy(self, {**ALL, "screen_recording": False, "automation": {"Safari": "denied"}},
                             answers=[{"ok": True, "showing": True, "closed": False}, closed])
        proxy.initialize()
        proxy.wait_until(lambda: proxy.put_off() is not None)
        self.assertEqual(proxy.put_off(), {"Terminal": ["automation_safari", "screen_recording"]})
        self.assertEqual(len(proxy.settle()), 2)  # and it is read no more

        again = ListingProxy(self, {**ALL, "screen_recording": False})
        (again.root / PUT_OFF).write_text(json.dumps(proxy.put_off()))
        again.initialize()
        self.assertEqual(again.settle(), [])  # put off: the next chat doesn't list it

        other = ListingProxy(self, {**ALL, "accessibility": False, "screen_recording": False})
        (other.root / PUT_OFF).write_text(json.dumps(proxy.put_off()))
        other.initialize()
        other.wait_until(lambda: other.listed)  # something newly missing brings the list back

        host = ListingProxy(self, {**ALL, "host": "Claude", "screen_recording": False})
        (host.root / PUT_OFF).write_text(json.dumps(proxy.put_off()))
        host.initialize()
        host.wait_until(lambda: host.listed)  # each app that runs an agent has grants of its own

    def test_a_list_that_goes_unanswered_is_not_put_off(self):
        gone = {"ok": True, "showing": False, "closed": False}
        proxy = ListingProxy(self, {**ALL, "screen_recording": False},
                             answers=[{"ok": True, "showing": True, "closed": False}, gone])
        proxy.initialize()
        proxy.wait_until(lambda: len(proxy.listed) == 2)
        self.assertEqual(len(proxy.settle()), 2)
        self.assertIsNone(proxy.put_off())

    def test_a_notch_app_from_before_the_list_is_asked_once_and_nothing_is_put_off(self):
        for old in ({"ok": False, "error": "unknown op"}, {"ok": True}):
            proxy = ListingProxy(self, {**ALL, "screen_recording": False}, answers=[old])
            proxy.initialize()
            proxy.wait_until(lambda: proxy.listed)
            self.assertEqual(len(proxy.settle()), 1)
            self.assertIsNone(proxy.put_off())

    def test_the_list_is_read_again_for_a_bounded_time_only(self):
        proxy = ListingProxy(self, {**ALL, "screen_recording": False})
        proxy.initialize()
        time.sleep(2.2)  # UCU_PERMISSIONS_WATCH is 1.5 s here
        sent = len(proxy.listed)
        self.assertGreater(sent, 3)
        self.assertEqual(len(proxy.settle()), sent)
        self.assertIsNone(proxy.put_off())


if __name__ == "__main__":
    unittest.main()
