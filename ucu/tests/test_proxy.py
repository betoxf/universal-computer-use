"""ucu-proxy.py against tests/fake_engine.py, talking JSON lines over stdio like Claude Code."""
import itertools
import json
import os
import queue
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROXY = ROOT / "scripts/ucu-proxy.py"
FAKE = ROOT / "tests/fake_engine.py"
ALERT = ("2026-10-31 14:32:01.598 Df systemsoundserverd[644:37dae] -> Incoming Request : actionID 4096, "
         "inClientPID 3959({}), inBehavior 0\n")


FAKE_LOG_COMMAND = """#!/bin/sh
exec tail -n 0 -f "$FAKE_ALERTS"
"""


class Proxy:
    """A running server around the fake engine. --stop-grace 0 stops the helpers as soon as a turn ends."""

    def __init__(self, test, policy=True, turn_idle=120):
        self.home = tempfile.TemporaryDirectory()
        self.engine_log = Path(self.home.name) / "engine.log"
        self.alert_file = Path(self.home.name) / "alerts.txt"
        self.alert_file.touch()
        self.window_log = Path(self.home.name) / "windows.log"
        self.window_reports = Path(self.home.name) / "window-reports.txt"
        self.window_reports.touch()
        self.tools = tools = Path(self.home.name) / "tools"
        tools.mkdir()
        (tools / "log").write_text(FAKE_LOG_COMMAND)
        (tools / "screencapture").write_text(
            '#!/bin/sh\necho "$@" > "$HOME/screencapture.args"\nfor last; do :; done\nprintf picture > "$last"\n')
        (tools / "sips").write_text('#!/bin/sh\necho "$@" > "$HOME/sips.args"\n'
                                    'while [ "$1" != "--out" ]; do last="$1"; shift; done\ncp "$last" "$2"\n')
        for tool in ("log", "screencapture", "sips"):
            (tools / tool).chmod(0o755)
        engine = Path(self.home.name) / ".local/bin/ucu-engine"
        engine.parent.mkdir(parents=True)
        engine.write_text(f'#!/bin/sh\nexec "{sys.executable}" -I "{FAKE}" "$@"\n')
        engine.chmod(0o755)
        env = {**os.environ, "HOME": self.home.name, "FAKE_ENGINE_LOG": str(self.engine_log),
               "CODEX_HOME": str(Path(self.home.name) / ".codex"), "UCU_AGENT": "", "AGENT_DESKTOP_AGENT_ID": "",
               "FAKE_ALERTS": str(self.alert_file), "FAKE_WINDOW_LOG": str(self.window_log),
               "FAKE_WINDOW_REPORTS": str(self.window_reports),
               "FAKE_SAFARI_STATE": str(Path(self.home.name) / "safari.json"), "PATH": f"{tools}:{os.environ['PATH']}"}
        folder = Path(self.home.name) / "My Project"
        folder.mkdir()
        updates_off = Path(self.home.name) / "Library/Application Support/ucu/no-auto-update"
        updates_off.parent.mkdir(parents=True)
        updates_off.touch()  # or the server would update the clone these tests run from
        self.process = subprocess.Popen([sys.executable, "-I", str(PROXY), "--stop-grace", "0",
                                         "--turn-idle", str(turn_idle)],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, cwd=folder)
        self.messages = queue.Queue()
        self.ids = itertools.count(1)
        self.notifications = []
        threading.Thread(target=self._read, daemon=True).start()
        test.addCleanup(self.close)
        if policy:
            self.policy(deny=[])

    def policy(self, **lists):
        path = Path(self.home.name) / "Library/Application Support/ucu/policy.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(lists))

    def window_helper(self):
        """Install the window watcher's stand-in before the first tool call."""
        path = Path(self.home.name) / ".local/bin/ucu-window"
        path.write_text(f'#!/bin/sh\nexec "{sys.executable}" -I "{ROOT / "tests/fake_ucu_window.py"}" "$@"\n')
        path.chmod(0o755)

    def approvals(self):
        path = Path(self.home.name) / "Library/Logs/ucu/approve.log"
        return [line.split(" ", 2)[2] for line in path.read_text().splitlines()] if path.exists() else []

    def _read(self):
        for line in self.process.stdout:
            self.messages.put(json.loads(line))

    def send(self, message):
        self.process.stdin.write((json.dumps({"jsonrpc": "2.0", **message}) + "\n").encode())
        self.process.stdin.flush()

    def receive(self):
        return self.messages.get(timeout=10)

    def request(self, method, params=None):
        request_id = next(self.ids)
        self.send({"id": request_id, "method": method, "params": params or {}})
        reply = self.receive()
        while "id" not in reply:  # a notification, such as that the tools may have changed
            self.notifications.append(reply)
            reply = self.receive()
        assert reply.get("id") == request_id, reply
        return reply

    def initialize(self, client="test client"):
        reply = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {"elicitation": {}},
                                            "clientInfo": {"name": client, "version": "1"}})
        self.send({"method": "notifications/initialized"})
        return reply

    def call(self, name, **arguments):
        return self.request("tools/call", {"name": name, "arguments": arguments})

    def look(self, app="Calculator", **arguments):
        return self.call("look", app=app, **arguments)

    def act(self, *steps, app="Calculator"):
        return self.call("act", app=app, steps=list(steps))

    def text(self, reply):
        return "\n".join(item.get("text", "") for item in reply["result"]["content"])

    def end_turn(self):
        self.process.send_signal(signal.SIGINFO)  # what the Stop hook sends

    def engine_calls(self, command=None):
        lines = self.engine_log.read_text().splitlines() if self.engine_log.exists() else []
        calls = [json.loads(line)["args"] for line in lines]
        return [call for call in calls if command in (None, call[0])]

    def batched(self):
        lines = self.engine_log.read_text().splitlines() if self.engine_log.exists() else []
        return [entry for call in map(json.loads, lines) if call["args"][0] == "batch"
                for entry in json.loads(call["stdin"])]

    def next_batch(self, *results, **details):
        self.engine_log.with_name("next-batch").write_text(json.dumps({"results": results, **details}))

    def wait_until(self, predicate):
        deadline = time.monotonic() + 10
        while not predicate():
            if time.monotonic() > deadline:
                raise AssertionError("timed out")
            time.sleep(0.05)

    def close(self):
        if self.process.poll() is None:
            self.process.stdin.close()
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
        self.process.stdout.close()
        self.home.cleanup()



class ServerTest(unittest.TestCase):
    def setUp(self):
        self.server = Proxy(self)
        self.server.window_helper()
        self.server.initialize()

    def test_answers_server_discover_with_method_not_found(self):
        reply = self.server.request("server/discover")
        self.assertEqual(reply["error"]["code"], -32601)

    def test_sends_the_usage_rules_and_lists_its_tools(self):
        server = Proxy(self)
        rules = server.initialize()["result"]["instructions"]
        self.assertIn("ucu rules:", rules)
        self.assertIn("confirmations", rules)
        names = [tool["name"] for tool in server.request("tools/list")["result"]["tools"]]
        self.assertEqual(names, ["look", "act", "list_windows", "focus_window", "move_to_desktop", "safari", "chrome",
                                 "ask_user", "vault"])
        # A client that reconnects after an update reads the tools again.
        self.assertIn({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}, server.notifications)

    def test_keeps_tool_definitions_and_rules_small(self):
        tools = json.dumps(self.server.request("tools/list")["result"]["tools"])
        self.assertLess(len(tools), 10600)  # two browser tools, notch approvals, blind vault and a page's dialogs

    def test_codex_budget_includes_the_rules_it_adds_to_each_tool(self):
        server = Proxy(self)
        rules = server.initialize("codex-mcp-client")["result"]["instructions"]
        tools = server.request("tools/list")["result"]["tools"]
        self.assertEqual(tools[-1]["name"], "end_turn")
        self.assertLess(len(rules) * len(tools), 12000)
        for instruction in ("ask_user", "vault", "clipboard", "paywalls", "CAPTCHAs", "permissions"):
            self.assertIn(instruction, rules)
        self.assertIn("error", self.server.call("end_turn", session_id="s", turn_id="t"))

    def test_shows_a_window_as_numbered_text(self):
        text = self.server.text(self.server.look())
        self.assertIn('Window: "Calculator".', text)
        self.assertIn("\t1 button Add", text)
        self.assertIn("2 textfield (focused) Note, Value: hi, Actions: SetValue", text)
        self.assertIn("statictext 0, Description: Display", text)

    def test_daily_stats_only_store_counts_and_timings(self):
        self.server.act({"do": "click", "name": "Fresh"}, app="Rebuilt")
        self.server.act({"do": "type", "name": "never recorded", "text": "private example"}, app="Nowhere")
        path = Path(self.server.home.name) / "Library/Logs/ucu/stats.json"
        data = json.loads(path.read_text())
        self.assertEqual(set(data), {"day", "tools"})
        row = data["tools"]["act"]
        self.assertGreater(row.pop("ms"), 0)
        self.assertEqual(data["tools"], {"act": {"calls": 2, "errors": 1, "retries": 1}})
        data["day"] = "1999-01-01"
        path.write_text(json.dumps(data))
        self.server.look()
        self.assertEqual(list(json.loads(path.read_text())["tools"]), ["look"])

    def test_stats_group_known_clients_without_recording_their_raw_names_or_threads(self):
        path = Path(self.server.home.name) / "Library/Logs/ucu/stats.json"
        self.server.look()
        for client in ("codex-mcp-client", "claude-code", "opencode"):
            self.server.initialize(client + "-private")
            self.server.request("tools/call", {"name": "look", "arguments": {"app": "Calculator"},
                                               "_meta": {"threadId": "private-thread"}})
        self.assertNotIn("private", path.read_text())
        data = json.loads(path.read_text())
        self.assertEqual(data["tools"]["look"]["calls"], 4)
        self.assertEqual({client: rows["look"]["calls"] for client, rows in data["clients"].items()},
                         {"codex": 1, "claude": 1, "opencode": 1})

    def test_says_when_nothing_changed_and_shows_all_when_asked(self):
        self.server.look()
        self.assertEqual(self.server.text(self.server.look()), 'No change in "Calculator".')
        self.assertIn("Window:", self.server.text(self.server.look(full=True)))

    def test_reads_only_what_changed_after_an_action(self):
        self.server.look()
        text = self.server.text(self.server.act({"do": "click", "on": 1}))
        self.assertIn("+ statictext 1, Description: Display", text)
        self.assertIn("- statictext 0, Description: Display", text)
        self.assertNotIn("button Add", text)
        self.assertEqual(self.server.batched()[0], {"command": "click", "args": {"ref_id": "@s1:e1"}})

    def test_runs_a_stretch_of_steps_in_one_engine_run(self):
        self.server.look()
        self.server.act({"do": "click", "on": 1}, {"do": "click", "on": 1}, {"do": "click", "on": 1})
        self.assertEqual(len(self.server.engine_calls("batch")), 1)
        self.assertEqual(len(self.server.batched()), 3)

    def test_looks_first_when_a_chat_acts_without_one(self):
        self.server.act({"do": "click", "on": 1})
        self.assertEqual(self.server.engine_calls()[1][0], "snapshot")

    def test_turns_each_kind_of_step_into_its_command(self):
        self.server.look()
        self.server.act({"do": "type", "on": 2, "text": "hello"}, {"do": "set-value", "on": 2, "text": "x"},
                        {"do": "scroll", "on": 1, "direction": "up", "amount": 2}, {"do": "press", "keys": "Return"})
        self.assertEqual(self.server.batched(), [
            {"command": "type", "args": {"ref_id": "@s1:e2", "text": "hello"}},
            {"command": "set-value", "args": {"ref_id": "@s1:e2", "value": "x"}},
            {"command": "scroll", "args": {"ref_id": "@s1:e1", "direction": "up", "amount": 2}},
            {"command": "press", "args": {"combo": "Return", "app": "Calculator"}}])

    def test_acts_on_an_element_by_its_name_without_a_look(self):
        reply = self.server.act({"do": "click", "name": "add"}, {"do": "type", "name": "Note", "text": "hello"})
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertIn('Window: "Calculator".\nwindow Calculator', self.server.text(reply))  # it never saw the window
        self.assertEqual(self.server.batched(), [{"command": "click", "args": {"ref_id": "@s1:e1"}},
                                                 {"command": "type", "args": {"ref_id": "@s1:e2", "text": "hello"}}])

    def test_finds_a_named_element_that_the_steps_before_bring(self):
        self.server.look()
        reply = self.server.act({"do": "click", "on": 1}, {"do": "click", "on": 1}, {"do": "click", "name": "Later"})
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(self.server.batched()[-1], {"command": "click", "args": {"ref_id": "@s1:e5"}})
        self.assertIn("+ 5 button Later", self.server.text(reply))  # all that changed since the look

    def test_finds_a_named_element_again_when_the_window_changed_under_it(self):
        reply = self.server.act({"do": "click", "name": "Fresh"}, {"do": "click", "name": "Add"}, app="Rebuilt")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual([entry["args"]["ref_id"] for entry in self.server.batched()],
                         ["@s1:e71", "@s1:e1", "@s1:e72", "@s1:e1"])

    def test_partial_typing_never_replays_the_string_or_sends_the_next_step(self):
        self.server.look()
        self.server.next_batch({"ok": False, "error": {
            "code": "TEXT_DROPPED", "message": "Only part arrived",
            "disposition": {"delivery": "delivered_unverified", "retry": "unsafe"},
            "details": {"confirmed_units": 1, "requested_units": 3}}})
        result = self.server.act({"do": "type", "name": "Note", "text": "abc"}, {"do": "press", "keys": "Return"})
        self.assertTrue(result["result"]["isError"])
        self.assertIn("missing text", self.server.text(result))
        self.assertEqual([step["command"] for step in self.server.batched()], ["type"])
        self.assertGreater(len(self.server.engine_calls("snapshot")), 1)

    def test_a_name_or_a_stale_ref_never_overrides_uncertain_delivery(self):
        for disposition in ({}, {"delivery": "delivery_uncertain", "retry": "unsafe"},
                            {"delivery": "unknown", "retry": "unknown"},
                            {"delivery": "delivered_verified", "retry": "safe"}):
            with self.subTest(disposition=disposition):
                before = len(self.server.batched())
                self.server.next_batch({"ok": False, "error": {
                    "code": "STALE_REF", "message": "Window changed", "disposition": disposition}})
                result = self.server.act({"do": "click", "name": "Add"})
                self.assertTrue(result["result"]["isError"])
                self.assertEqual(len(self.server.batched()), before + 1)

    def test_never_falls_back_to_coordinates_after_uncertain_delivery(self):
        self.server.next_batch({"ok": False, "error": {
            "code": "ACTION_NOT_SUPPORTED", "message": "Cannot click",
            "disposition": {"delivery": "delivery_uncertain", "retry": "unsafe"},
            "details": {"checks": [{"check": "supported_action", "status": "fail",
                                    "reason": "physical fallback is denied"}]}}})
        result = self.server.act({"do": "double-click", "on": 1})
        self.assertTrue(result["result"]["isError"])
        self.assertEqual([step["command"] for step in self.server.batched()], ["double-click"])

    def test_a_short_batch_reports_the_first_missing_step_without_repeating_anything(self):
        self.server.next_batch({"ok": True, "index": 0}, stopped={"reason": "deadline", "after_index": 0},
                               total_entries=2, completed_entries=1, not_started_entries=1)
        result = self.server.act({"do": "click", "name": "Add"}, {"do": "click", "name": "Add"})
        self.assertTrue(result["result"]["isError"])
        self.assertIn("Step 2 failed", self.server.text(result))
        self.assertEqual(len(self.server.engine_calls("batch")), 1)

    def test_a_rewritten_field_stops_before_return(self):
        for details in ({"typing": {"echo": "contradicted"}},
                        {"typing": {"echo": "confirmed"}, "verification_reason": "postcondition_mismatch"},
                        {"verification_reason": "postcondition_mismatch"}):
            with self.subTest(details=details):
                before = len(self.server.batched())
                self.server.next_batch({"ok": True, "data": {"details": details}})
                result = self.server.act({"do": "type", "name": "Note", "text": "xyz"},
                                         {"do": "press", "keys": "Return"})
                self.assertTrue(result["result"]["isError"])
                self.assertIn("different text", self.server.text(result))
                self.assertEqual([step["command"] for step in self.server.batched()[before:]], ["type"])

    def test_distinguishes_a_verified_click_from_one_with_no_observed_effect(self):
        self.server.next_batch({"ok": True, "data": {"effect": "observed",
                                "disposition": {"delivery": "delivered_verified", "retry": "unsafe"}}},
                               {"ok": True, "data": {"effect": "not_observed",
                                "disposition": {"delivery": "delivered_unverified", "retry": "unsafe"}}})
        result = self.server.act({"do": "click", "name": "Add"}, {"do": "click", "name": "Add"})
        self.assertFalse(result["result"]["isError"])
        self.assertIn("Step 2", self.server.text(result))
        self.assertNotIn("Step 1", self.server.text(result))
        self.assertEqual(len(self.server.batched()), 2)

    def test_batch_text_only_reaches_the_engine_on_stdin(self):
        text = "A line with spaces\nCafé and a quote \""
        result = self.server.act({"do": "type", "name": "Note", "text": text})
        self.assertFalse(result["result"]["isError"], self.server.text(result))
        self.assertEqual(self.server.engine_calls("batch"), [["batch", "-", "--stop-on-error"]])
        self.assertEqual(self.server.batched()[0]["args"]["text"], text)

    def test_unverified_click_without_an_effect_witness_still_gets_a_note(self):
        self.server.next_batch({"ok": True, "data": {
            "disposition": {"delivery": "delivered_unverified", "retry": "unsafe"}}})
        result = self.server.act({"do": "click", "name": "Add"})
        self.assertIn("Step 1", self.server.text(result))
        self.assertEqual(len(self.server.batched()), 1)

    def test_asks_which_one_when_a_name_fits_several(self):
        reply = self.server.act({"do": "click", "name": "Add"}, app="Twins")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn('Step 1 failed: 2 elements are named "Add": 1 button Add; 3 button Add', self.server.text(reply))
        self.assertEqual(self.server.batched(), [])

    def test_says_when_nothing_has_the_name(self):
        reply = self.server.act({"do": "click", "name": "Nowhere"})
        self.assertTrue(reply["result"]["isError"])
        self.assertIn('Nothing in "Calculator" is named "Nowhere"', self.server.text(reply))

    def test_waits_for_a_text_to_show(self):
        self.server.look()
        reply = self.server.act({"do": "click", "on": 1}, {"do": "wait", "text": "display"}, {"do": "click", "on": 1})
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(len(self.server.batched()), 2)
        late = self.server.act({"do": "wait", "text": "never there", "amount": 1})
        self.assertIn('didn\'t show "never there" within 1 seconds', self.server.text(late))

    def test_waits_for_the_app_instance_that_owns_the_seen_window(self):
        self.server.look()
        result = self.server.act({"do": "wait", "surface": "any", "amount": 3})
        self.assertFalse(result["result"]["isError"], self.server.text(result))
        self.assertIn("sheet", self.server.text(result))
        self.assertEqual(self.server.engine_calls("wait"), [
            ["wait", "--app", "Calculator", "--window-id", "w-1", "--surface", "any", "--timeout", "3000"]])

    def test_surface_wait_stops_on_timeout_and_distinguishes_an_unread_window(self):
        for kind, reason in (("popover", "didn't appear"), ("alert", "couldn't read")):
            result = self.server.act({"do": "wait", "surface": kind, "amount": 1}, {"do": "click", "name": "Add"})
            self.assertTrue(result["result"]["isError"])
            self.assertIn(reason, self.server.text(result))
        self.assertEqual(self.server.batched(), [])

    def test_a_sheet_cannot_satisfy_a_menu_wait(self):
        result = self.server.act({"do": "wait", "surface": "menu"}, app="Other surface")
        self.assertTrue(result["result"]["isError"])
        self.assertIn("couldn't confirm", self.server.text(result))

    def test_rejects_ambiguous_and_invalid_surface_waits_before_acting(self):
        for target in ({"surface": "menu", "text": "Open"}, {"surface": "bad"}, {"surface": "menu", "amount": -1}):
            result = self.server.act({"do": "click", "name": "Add"}, {"do": "wait", **target})
            self.assertTrue(result["result"]["isError"])
        self.assertEqual(self.server.engine_calls("wait"), [])
        self.assertEqual(self.server.batched(), [])

    def test_shows_only_the_lines_with_a_text(self):
        text = self.server.text(self.server.look(find="add"))
        self.assertEqual(text.splitlines(), ['Window: "Calculator". Lines with "add":', "window Calculator",
                                             "\t1 button Add"])
        self.assertEqual(self.server.text(self.server.look(find="zzz")), 'Nothing in "Calculator" contains "zzz".')
        self.assertIn("scroll it for its other rows", self.server.text(self.server.look("Processes", find="zzz")))

    def test_keeps_a_long_window_short_and_says_how_to_see_the_rest(self):
        lines = self.server.text(self.server.look("Long")).splitlines()
        self.assertEqual(len(lines), 301)
        self.assertIn("more lines. Call look with `find`", lines[-1])
        self.assertEqual(len(self.server.text(self.server.look("Long", full=True)).splitlines()), 405)
        reply = self.server.act({"do": "click", "name": "Item 400"}, app="Long")  # past what was shown
        self.assertEqual(self.server.batched()[0], {"command": "click", "args": {"ref_id": "@s1:e400"}})

    def test_refuses_a_number_the_window_doesnt_have_and_shows_what_the_steps_before_did(self):
        self.server.look()
        reply = self.server.act({"do": "click", "on": 1}, {"do": "click", "on": 7})
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("Step 2 failed: There is no element 7", self.server.text(reply))
        self.assertIn("The 1 before it ran", self.server.text(reply))
        self.assertIn("+ statictext 1, Description: Display", self.server.text(reply))  # no look needed to go on
        self.assertEqual(self.server.text(self.server.look()), 'No change in "Calculator".')

    def test_shows_the_whole_window_for_a_number_it_never_had(self):
        self.server.look()
        text = self.server.text(self.server.act({"do": "click", "on": 7}))
        self.assertIn('Step 1 failed: There is no element 7 in what you last read of this window.\nWindow: '
                      '"Calculator".\nwindow Calculator', text)

    def test_refuses_an_unknown_step_without_reading_the_window_again(self):
        self.server.look()
        reply = self.server.act({"do": "bounce", "on": 1})
        self.assertEqual(self.server.text(reply), "Step 1 failed: Unknown step bounce.")
        self.assertEqual(len(self.server.engine_calls("snapshot")), 1)

    def test_follows_a_numbered_element_into_a_rebuilt_window(self):
        self.server.look(app="Rebuilt")
        reply = self.server.act({"do": "click", "on": 71}, app="Rebuilt")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual([entry["args"]["ref_id"] for entry in self.server.batched()], ["@s1:e71", "@s1:e72"])

    def test_gives_a_number_the_element_it_had_when_the_agent_saw_it(self):
        self.server.look(app="Rebuilt")
        reply = self.server.act({"do": "wait", "text": "display"}, {"do": "click", "on": 71}, app="Rebuilt")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(self.server.batched()[0]["args"]["ref_id"], "@s1:e72")

    def test_shows_the_window_when_a_steps_element_is_gone(self):
        self.server.look(app="Stale")
        reply = self.server.act({"do": "click", "on": 99}, app="Stale")
        self.assertTrue(reply["result"]["isError"])
        self.assertEqual(self.server.text(reply), 'Step 1 failed: 99 button Old is gone or has moved.\n'
                         'Diff of "Stale" (+ new or changed, - gone):\n- 99 button Old')

    def test_says_an_engine_error_in_its_own_words(self):
        self.server.look()
        text = self.server.text(self.server.act({"do": "expand", "on": 1}))
        self.assertEqual(text, "Step 1 failed: 1 button Add can't do that: Expand is not available.")
        missing = self.server.text(self.server.look(app="Nowhere"))
        self.assertIn("No running application matches 'Nowhere'. Use the name the app shows in its menu bar", missing)
        self.assertNotIn("list-apps", missing)

    def test_double_clicks_where_an_element_is_when_it_takes_no_such_action(self):
        self.server.look()
        reply = self.server.act({"do": "double-click", "on": 1}, {"do": "click", "on": 1})
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(self.server.batched()[2:], [
            {"command": "mouse-click", "args": {"xy": "120,210", "app": "Calculator", "count": 2, "window_id": "w-1"}},
            {"command": "click", "args": {"ref_id": "@s1:e1"}}])

    def test_clicks_where_an_element_shows_when_the_engine_keeps_losing_it(self):
        reply = self.server.act({"do": "double-click", "name": "Shown"}, app="Ghost")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(self.server.batched()[-1],
                         {"command": "mouse-click",
                          "args": {"xy": "120,310", "app": "Ghost", "count": 2, "window_id": "w-1"}})
        typed = self.server.act({"do": "type", "name": "Shown", "text": "x"}, app="Ghost")
        self.assertIn("image Shown is no longer in the window", self.server.text(typed))

    def test_refuses_steps_without_a_helper_to_protect_the_users_screen(self):
        server = Proxy(self)
        server.initialize()
        for reply in (server.act({"do": "scroll", "xy": [10, 10], "direction": "down"}),
                      server.act({"do": "press", "keys": "cmd+n"}, app="File Browser")):
            self.assertIn("Update UCU", server.text(reply))
        self.assertEqual(server.engine_calls(), [])

    def test_cannot_type_by_position(self):
        typed = self.server.act({"do": "type", "xy": [10, 10], "text": "x"})
        self.assertIn("`xy` works with click", self.server.text(typed))

    def test_clicks_a_place_in_a_window_where_the_window_is_now(self):
        self.server.look(app="Moved")
        reply = self.server.act({"do": "click", "xy": [10, 20]}, app="Moved")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual(self.server.batched(),
                         [{"command": "mouse-click", "args": {"xy": "510,620", "app": "Moved", "window_id": "w-1"}}])

    def test_pauses_when_a_wait_names_no_text(self):
        self.server.look()
        started = time.monotonic()
        reply = self.server.act({"do": "click", "on": 1}, {"do": "wait", "amount": 0.5})
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertGreater(time.monotonic() - started, 0.5)
        self.assertIn("+ statictext 1, Description: Display", self.server.text(reply))

    def test_reads_a_window_without_a_change_once_more_and_no_more(self):
        self.server.look()
        started = time.monotonic()
        self.assertEqual(self.server.text(self.server.act({"do": "focus", "on": 1})), 'No change in "Calculator".')
        self.assertGreater(time.monotonic() - started, 0.4)  # the app had its moment to show a change
        self.assertEqual(len(self.server.engine_calls("snapshot")), 3)
        self.server.act({"do": "click", "on": 1})
        self.assertEqual(len(self.server.engine_calls("snapshot")), 4)

    def test_ends_on_the_reading_of_a_wait(self):
        self.server.look()
        text = self.server.text(self.server.act({"do": "click", "on": 1}, {"do": "wait", "text": "display"}))
        self.assertIn("+ statictext 1, Description: Display", text)
        self.assertEqual(len(self.server.engine_calls("snapshot")), 2)

    def test_says_that_the_steps_closed_the_window(self):
        self.server.look(app="Closing", window="Two")
        reply = self.server.call("act", app="Closing", window="Two", steps=[{"do": "click", "on": 1}])
        self.assertFalse(reply["result"]["isError"])
        self.assertEqual(self.server.text(reply), '"Closing" closed. Windows: "One", "Two"')

    def test_turns_screenshot_pixels_into_a_place_on_screen(self):
        self.server.look(screenshot=True)
        reply = self.server.act({"do": "click", "xy": [100, 60]}, {"do": "right-click", "xy": [0, 0]})
        self.assertFalse(reply["result"]["isError"])
        # the picture is the window at 100,200, a pixel to a point, and the click is for the window that was read
        self.assertEqual([entry["args"] for entry in self.server.batched()], [
            {"xy": "200,260", "app": "Calculator", "window_id": "w-1"},
            {"xy": "100,200", "app": "Calculator", "button": "right", "window_id": "w-1"}])

    def test_clicks_a_place_with_an_engine_that_takes_no_window_where_only_one_is_there(self):
        self.server.look(app="Dated", screenshot=True)
        reply = self.server.act({"do": "click", "xy": [100, 60]}, app="Dated")
        self.assertFalse(reply["result"]["isError"], self.server.text(reply))
        self.assertEqual([entry["args"] for entry in self.server.batched()], [
            {"xy": "200,260", "app": "Dated", "window_id": "w-1"}, {"xy": "200,260", "app": "Dated"}])

    def test_makes_no_click_with_such_an_engine_where_two_windows_of_the_app_share_the_place(self):
        self.server.look(app="Dated Twin", screenshot=True)
        reply = self.server.act({"do": "click", "xy": [100, 60]}, app="Dated Twin")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("this ucu-engine can't aim a click at one of two", self.server.text(reply))
        self.assertEqual(len(self.server.batched()), 1)  # the one the engine refused, and no other

    def test_adds_a_screenshot_the_size_of_the_window_when_asked(self):
        content = self.server.look(screenshot=True)["result"]["content"]
        self.assertEqual(content[1], {"type": "image", "data": "cGljdHVyZQ==", "mimeType": "image/jpeg"})
        home = Path(self.server.home.name)
        self.assertIn("-l1", (home / "screencapture.args").read_text().split())
        self.assertIn("-z 400 300", (home / "sips.args").read_text())

    def test_picks_a_window_by_title(self):
        self.server.look(app="Many", window="Two")
        self.assertEqual(self.server.engine_calls("snapshot")[0][-2:], ["--window-id", "w-2"])

    def test_takes_the_first_window_when_there_are_several(self):
        self.assertIn("button Add", self.server.text(self.server.look(app="Many")))

    def test_says_which_windows_there_are_when_a_title_matches_none(self):
        reply = self.server.look(app="Many", window="Three")
        self.assertIn('Windows: "One", "Two"', self.server.text(reply))

    def test_acts_in_a_window_picked_by_title(self):
        reply = self.server.call("act", app="Many", window="Two", steps=[{"do": "click", "on": 1}])
        self.assertFalse(reply["result"]["isError"])
        self.assertIn('Window: "Many".\nwindow Many\n\tstatictext 1, Description: Display', self.server.text(reply))
        self.assertTrue(all(call[-2:] == ["--window-id", "w-2"] for call in self.server.engine_calls("snapshot")))
        self.assertEqual(len(self.server.engine_calls("list-windows")), 1)  # found once, not at every read

    def test_answers_when_ucu_itself_fails(self):
        reply = self.server.look(app="Broken")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("ucu hit a bug", self.server.text(reply))
        self.assertIn("in render", self.server.text(reply))
        self.assertIn("button Add", self.server.text(self.server.look()))

    def test_gives_the_chat_an_engine_session_of_its_own_and_ends_it(self):
        self.server.look()
        lines = [json.loads(line) for line in self.server.engine_log.read_text().splitlines()]
        self.assertEqual(lines[0]["args"], ["session", "start", "--no-trace"])
        self.assertEqual(lines[1]["session"], "run-1")
        self.server.process.stdin.close()
        self.server.process.wait(10)
        self.assertIn(["session", "end", "run-1"], self.server.engine_calls("session"))

    def test_says_how_to_get_the_engine_when_it_is_missing(self):
        (Path(self.server.home.name) / ".local/bin/ucu-engine").unlink()
        reply = self.server.look()
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("`ucu install`", self.server.text(reply))

    def test_tells_the_agent_about_an_alert_sound_from_its_app(self):
        self.server.look()
        self.server.alert_file.write_text(ALERT.format("Calculator"))
        time.sleep(0.2)
        self.assertIn("played an alert sound", self.server.text(self.server.act({"do": "click", "on": 1})))

    def test_ignores_other_apps_sounds(self):
        self.server.look()
        self.server.alert_file.write_text(ALERT.format("Mail"))
        time.sleep(0.2)
        self.assertNotIn("alert sound", self.server.text(self.server.act({"do": "click", "on": 1})))

    def test_runs_the_window_tools(self):
        reply = self.server.call("focus_window", app="Calculator", title="Calculator")
        self.assertEqual(self.server.text(reply), "args: focus Calculator Calculator")

    def test_says_how_to_get_the_window_helper_when_it_is_missing(self):
        server = Proxy(self)
        server.initialize()
        reply = server.call("list_windows")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("`ucu install`", server.text(reply))

    def test_exits_when_the_client_goes(self):
        self.server.process.stdin.close()
        self.assertEqual(self.server.process.wait(10), 0)


if __name__ == "__main__":
    unittest.main()
