"""How ucu-proxy.py applies policy.json and logs what it decides."""
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_proxy import Proxy  # noqa: E402


class PolicyTest(unittest.TestCase):
    def server(self, **deny):
        server = Proxy(self)
        server.policy(**deny)
        server.initialize()
        return server

    def test_uses_every_app_except_those_denied(self):
        server = self.server(deny=["Mail"])
        self.assertFalse(server.look()["result"]["isError"])
        reply = server.look(app="Mail")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("deny list", server.text(reply))

    def test_never_reads_or_touches_a_denied_app(self):
        server = self.server(deny=["Mail"])
        server.look(app="Mail")
        server.act({"do": "press", "keys": "Return"}, app="Mail")
        self.assertEqual(server.engine_calls(), [])

    def test_denies_names_with_invisible_marks_and_any_case(self):
        server = self.server(deny=["\u200eWhatsApp"])
        self.assertTrue(server.look(app="whatsapp")["result"]["isError"])

    def test_refuses_a_name_with_nothing_visible_in_it(self):
        server = self.server(deny=[])
        server.window_helper()
        for name in ("\u200e", " ", "\u200b\n", "\u0890", "\u0378"):  # the last is in no Unicode so far
            for reply in (server.look(app=name), server.call("list_windows", app=name),
                          server.call("focus_window", app=name, title="x"), server.call("move_to_desktop", app=name)):
                self.assertTrue(reply["result"]["isError"], (name, server.text(reply)))
                self.assertIn("Name an app.", server.text(reply))
        self.assertEqual(server.engine_calls(), [])

    def test_never_reads_or_touches_its_own_notch_app_whatever_the_policy_says(self):
        server = self.server(deny=[])
        server.window_helper()
        for name in ("ucu-island", "UCU-Island", "\u200eucu-island", "/Users/me/.local/bin/ucu-island",
                     "ucu-\u0890island", "ucu-\u0378island"):  # marks from after Python 3.9, and in no Unicode so far
            for reply in (server.look(app=name), server.act({"do": "click", "on": 1}, app=name),
                          server.call("focus_window", app=name, title="Allow", activate=True),
                          server.call("list_windows", app=name), server.call("move_to_desktop", app=name),
                          server.call("vault", op="capture", **{"from": "app"}, app=name, label="x")):
                self.assertTrue(reply["result"]["isError"], (name, server.text(reply)))
                self.assertIn("ucu's own notch app", server.text(reply))
        self.assertEqual(server.engine_calls(), [])
        self.assertEqual(server.approvals(), [])  # it was never a question for the deny list
        self.assertFalse(server.look(app="Island")["result"]["isError"])  # another app's name is its own

    def test_never_presses_the_keys_that_answer_a_prompt_at_the_notch(self):
        server = self.server(deny=[])
        server.window_helper()
        for keys in ("ctrl+alt+Return", "Control+Option+Enter", "option+ctrl+escape", "alt+control+Esc",
                     "ctrl + opt + return", "ctrl+alt+re turn", "c trl+alt+esc ape"):
            reply = server.act({"do": "click", "on": 1}, {"do": "press", "keys": keys})
            self.assertTrue(reply["result"]["isError"], keys)
            self.assertIn("how the user answers a prompt at the notch", server.text(reply))
        self.assertEqual(server.engine_calls("batch"), [])  # nor the step before it
        for keys in ("ctrl+alt+shift+Return", "ctrl+Return", "Return"):  # other keys are the app's
            self.assertFalse(server.act({"do": "press", "keys": keys})["result"]["isError"], keys)

    def test_refuses_every_app_when_the_policy_cannot_be_read(self):
        server = Proxy(self, policy=False)
        server.initialize()
        self.assertTrue(server.look()["result"]["isError"])
        self.assertEqual(server.engine_calls(), [])

    def test_logs_each_app_once_with_who_asked(self):
        server = self.server(deny=["Mail"])
        server.look()
        server.look()
        server.look(app="Mail")
        self.assertEqual(server.approvals(), ["test-client:My-Project allowed Calculator",
                                              "test-client:My-Project denied Mail"])

    def test_starts_a_new_log_when_it_is_full(self):
        server = self.server(deny=[])
        log = Path(server.home.name) / "Library/Logs/ucu/approve.log"
        log.parent.mkdir(parents=True)
        log.write_text("x" * 1_000_001)
        server.look()
        self.assertTrue(log.with_name("approve.log.1").exists())
        self.assertEqual(len(server.approvals()), 1)


if __name__ == "__main__":
    unittest.main()
