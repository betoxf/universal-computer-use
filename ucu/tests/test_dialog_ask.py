"""A dialog of macOS's own, such as a password or permission prompt: the agent is told which it is and when it went,
and asks the user at the notch to answer it. ucu presses nothing in one."""
import json
import sys
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_island_vault import FakeIslandProxy  # noqa: E402

PROMPT = {"event": "window", "app": "UserNotificationCenter", "kind": "system dialog", "title": "",
          "text": "“Notes” would like to access your contacts.", "buttons": ["Don’t Allow", "Allow"]}


class DialogAskTest(unittest.TestCase):
    def proxy(self, version=2):
        proxy = FakeIslandProxy(self)
        proxy.island_version = f"fake-island {version}"
        proxy.look()
        return proxy

    def told(self, proxy, **more):
        """The helper reports a dialog, and the agent reads of it in its next result."""
        proxy.report(**{**PROMPT, **more})
        return " ".join(proxy.notes(proxy.look()))

    def notices(self, proxy):
        return [(event.get("active"), event.get("mark")) for event in proxy.passkey_events]

    def test_tells_the_agent_how_to_ask_and_when_the_dialog_went(self):
        proxy = self.proxy()
        proxy.report(**PROMPT, dialog=7)
        notes = " ".join(proxy.notes(proxy.look()))
        self.assertIn("UserNotificationCenter opened a system dialog", notes)
        self.assertIn('`ask_user` with kind "dialog"', notes)
        proxy.report(gone="dialog", app="UserNotificationCenter", dialog=7)
        notes = " ".join(proxy.notes(proxy.look()))
        self.assertIn("The dialog that UserNotificationCenter opened is gone", notes)
        self.assertEqual(proxy.notes(proxy.look()), [])  # told once
        proxy.report(gone="dialog", app="UserNotificationCenter", dialog=8)  # one it was never told of
        self.assertEqual(proxy.notes(proxy.look()), [])

    def test_a_helper_from_before_keeps_its_old_advice(self):
        proxy = self.proxy()
        proxy.report(**PROMPT)
        self.assertIn("you can't count on reaching it.]", " ".join(proxy.notes(proxy.look())))
        refused = proxy.call("ask_user", title="Answer the prompt", kind="dialog")
        self.assertTrue(refused["result"]["isError"])  # nothing says when such a dialog goes
        self.assertIn("No dialog of macOS's that ucu told you of is open", proxy.text(refused))

    def test_asks_at_the_notch_and_returns_once_the_dialog_is_gone(self):
        proxy = self.proxy()
        self.told(proxy, dialog=7)
        answer = {}
        asking = threading.Thread(target=lambda: answer.update(
            json.loads(proxy.text(proxy.call("ask_user", title="Answer the prompt", kind="dialog")))))
        asking.start()
        proxy.wait_until(lambda: self.notices(proxy) == [(True, "dialog")])
        lit = proxy.passkey_events[-1]
        self.assertEqual((lit["label"], lit["detail"]), ("macOS asks", PROMPT["text"]))
        time.sleep(0.5)
        self.assertTrue(asking.is_alive())  # it waits for the dialog, not for a press at the notch
        proxy.report(gone="dialog", app="UserNotificationCenter", dialog=7)
        asking.join(5)
        self.assertEqual((answer["kind"], answer["answered"]), ("dialog", True))
        proxy.wait_until(lambda: self.notices(proxy) == [(True, "dialog"), (False, "dialog")])  # the notice goes too
        self.assertEqual([request for request in proxy.island_requests if request["op"] == "approve"], [])
        self.assertEqual(proxy.notes(proxy.look()), [])  # the call's answer said it: no second note

    def test_says_so_when_the_dialog_stays_and_tells_of_it_going_later(self):
        proxy = self.proxy()
        self.told(proxy, dialog=7)
        answer = json.loads(proxy.text(proxy.call("ask_user", title="Answer the prompt", kind="dialog",
                                                  timeout_seconds=1)))
        self.assertIs(answer["answered"], False)
        self.assertIn("still open after 1 seconds", answer["note"])
        proxy.wait_until(lambda: self.notices(proxy) == [(True, "dialog"), (False, "dialog")])
        proxy.report(gone="dialog", app="UserNotificationCenter", dialog=7)
        self.assertIn("is gone", " ".join(proxy.notes(proxy.look())))

    def test_a_dialog_the_user_cant_see_isnt_asked_about(self):
        proxy = self.proxy()
        proxy.report(**PROMPT, dialog=7, outOfSight=True)
        notes = " ".join(proxy.notes(proxy.look()))
        self.assertIn("on your private desktop, where the user can't see it", notes)
        self.assertNotIn("ask_user", notes)
        refused = proxy.call("ask_user", title="Answer the prompt", kind="dialog")
        self.assertTrue(refused["result"]["isError"])
        self.assertIn("tell them in your reply what it asks", proxy.text(refused))
        self.assertEqual(proxy.passkey_events, [])

    def test_picks_the_dialog_of_the_app_named_or_the_last(self):
        proxy = self.proxy()
        self.told(proxy, dialog=7)
        self.told(proxy, app="CoreServicesUIAgent", text="Open this app?", dialog=9)
        refused = proxy.call("ask_user", title="Answer", kind="dialog", app="SecurityAgent")
        self.assertIn("No dialog of macOS's", proxy.text(refused))
        proxy.call("ask_user", title="Answer", kind="dialog", timeout_seconds=1)
        self.assertEqual(proxy.passkey_events[0]["detail"], "Open this app?")  # the one that came last
        proxy.call("ask_user", title="Answer", kind="dialog", app="UserNotificationCenter", timeout_seconds=1)
        self.assertEqual(proxy.passkey_events[2]["detail"], PROMPT["text"])

    def test_a_dialog_that_asks_for_a_touch_or_a_password_keeps_the_notchs_own_banner(self):
        proxy = self.proxy()
        notes = self.told(proxy, app="SecurityAgent", text="Enter your password", dialog=7)
        self.assertIn("you can't count on reaching it.]", notes)  # the helper lights the notch for these itself
        self.assertNotIn("ask_user", notes)
        answer = {}
        asking = threading.Thread(target=lambda: answer.update(
            json.loads(proxy.text(proxy.call("ask_user", title="Enter the password", kind="dialog")))))
        asking.start()
        time.sleep(0.5)
        self.assertEqual(self.notices(proxy), [])  # asked anyway, it is waited for and nothing more is lit
        proxy.report(gone="dialog", app="SecurityAgent", dialog=7)
        asking.join(5)
        self.assertIs(answer["answered"], True)
        self.assertEqual(self.notices(proxy), [])

    def test_a_helper_that_stops_says_nothing_of_the_dialog(self):
        proxy = self.proxy()
        self.told(proxy, dialog=7)
        answer = {}
        asking = threading.Thread(target=lambda: answer.update(
            json.loads(proxy.text(proxy.call("ask_user", title="Answer the prompt", kind="dialog")))))
        asking.start()
        proxy.wait_until(lambda: self.notices(proxy) == [(True, "dialog")])
        proxy.report(quit=True)
        asking.join(5)
        self.assertIs(answer["answered"], False)
        self.assertIn("helper stopped", answer["note"])

    def test_with_a_notch_app_from_before_the_user_says_at_the_notch_that_they_answered(self):
        proxy = self.proxy(version=1)
        self.told(proxy, dialog=7)
        answer = json.loads(proxy.text(proxy.call("ask_user", title="Let Notes read contacts", kind="dialog",
                                                  detail="Continue with Google", domain="a.test",
                                                  remember_key="contacts")))
        self.assertEqual(answer["decision"], "approved")
        self.assertIn("press Approve once they had", answer["note"])
        asked = [request for request in proxy.island_requests if request["op"] == "approve"][0]
        self.assertEqual((asked["title"], asked["detail"]),
                         ("Answer the dialog macOS shows, then approve here", "Continue with Google"))
        self.assertFalse({"remember_key", "global_key"} & set(asked))  # nothing remembered answers for a dialog
        self.assertEqual(proxy.passkey_events, [])  # its banner would have asked for a touch


if __name__ == "__main__":
    unittest.main()
