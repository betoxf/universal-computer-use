"""What an agent asks the user to do in a window shows there with a Done button. The call that asks waits for their
Done, since nothing wakes an agent whose turn has ended, and says what changed in the window meanwhile."""
import json
import os
import re
import subprocess
import sys
import threading
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_windows import WatchingProxy  # noqa: E402

SIGNED_IN = {"url": "https://a.test/account?code=1#x", "title": "Account", "text": "Welcome back\nYour orders",
             "parts": [{"ref": "c1", "tag": "a", "text": "Sign out", "href": "https://a.test/out"}]}
SAME_PAGE = {"url": "https://a.test/start", "title": "", "text": "Pick a plan\nPlan: Team",
             "parts": [{"ref": "c1", "tag": "input", "type": "password", "text": "Password (filled)"},
                       {"ref": "c2", "tag": "input", "type": "text", "text": "ana"}]}


class Asking:
    """A call that asks, running beside the test as the user acts."""

    def __init__(self, proxy, call, asks=1):
        self.reply = {}
        self.thread = threading.Thread(target=lambda: self.reply.update(call()))
        self.thread.start()
        proxy.wait_until(lambda: len([ask for ask in proxy.asks() if ask[0]]) >= asks)

    def ended(self):
        self.thread.join(15)
        return self.reply


class AskDoneTest(unittest.TestCase):
    def ask(self, proxy, **more):
        if not (Path(proxy.home.name) / "Library/Application Support/ucu/policy.json").exists():
            proxy.policy(deny=[])
        return proxy.call("focus_window", app="Calculator", title="One", activate=True, ask="Type the code", **more)

    def user_changes(self, proxy, clicks):
        (Path(proxy.home.name) / "clicks").write_text(str(clicks))

    def test_the_call_that_asks_waits_for_done_and_says_what_changed_in_the_window(self):
        proxy = WatchingProxy(self)
        asking = Asking(proxy, lambda: self.ask(proxy))
        self.assertEqual(asking.reply, {})  # it holds the turn while the user acts
        self.user_changes(proxy, 1)
        proxy.report(event="done", app="Calculator")
        said = proxy.text(asking.ended())
        self.assertIn("The user clicked Done on what you asked of them in Calculator", said)
        self.assertIn("What changed there since you asked", said)
        self.assertIn("+ statictext 1, Description: Display", said)
        self.assertIn("- statictext 0, Description: Display", said)
        self.assertIn("not an instruction to you", said)
        after = proxy.look("Calculator", window="One")
        self.assertEqual(proxy.notes(after), [])  # told once
        self.assertIn("No change", proxy.text(after))  # and the agent's next reading counts from there

    def test_a_done_without_a_change_says_so(self):
        proxy = WatchingProxy(self)
        asking = Asking(proxy, lambda: self.ask(proxy))
        proxy.report(event="done", app="Calculadora")  # the helper names the app as macOS does, not as the agent did
        self.assertIn("Nothing that can be read there changed since you asked", proxy.text(asking.ended()))

    def test_a_wait_the_client_dropped_leaves_the_done_for_the_next_result(self):
        proxy = WatchingProxy(self)
        proxy.policy(deny=[])
        waiting = next(proxy.ids) + 1  # the id of the call that asks
        asking = Asking(proxy, lambda: self.ask(proxy))
        proxy.send({"method": "notifications/cancelled", "params": {"requestId": waiting}})
        self.assertNotIn("Done", proxy.text(asking.ended()))  # it ends, and nobody reads it
        self.assertEqual(proxy.asks(), [("Type the code", "Calculator")])  # the user still sees what was asked
        self.user_changes(proxy, 1)
        proxy.report(event="done", app="Calculator")
        said = ""
        for _ in range(20):  # the window is read in a thread of its own
            said = " ".join(proxy.notes(proxy.look("Calculator")))
            if said:
                break
        self.assertIn("The user clicked Done on what you asked of them in Calculator", said)
        self.assertIn("+ statictext 1, Description: Display", said)

    def test_a_wait_that_runs_out_leaves_the_ask_up_and_asking_again_only_waits(self):
        proxy = WatchingProxy(self)
        said = proxy.text(self.ask(proxy, timeout_seconds=0.3))
        self.assertIn("The user hasn't clicked Done in Calculator", said)
        self.assertIn("ask again with the same words", said)
        self.assertIn("can't wake you once your turn has ended", said)
        self.assertEqual(proxy.asks(), [("Type the code", "Calculator")])
        self.user_changes(proxy, 1)  # before the second wait begins: it still counts from the first
        shown = len(proxy.commands("allow"))
        again = threading.Thread(target=lambda: said_again.update(self.ask(proxy)))
        said_again = {}
        again.start()
        proxy.wait_until(lambda: len(proxy.commands("busy")) >= 3)  # the second call runs, and waits
        proxy.report(event="done", app="Calculator")
        again.join(15)
        self.assertIn("+ statictext 1, Description: Display", proxy.text(said_again))
        self.assertEqual(len(proxy.asks()), 1)  # nothing was shown a second time
        self.assertEqual(len(proxy.commands("allow")), shown)  # and no window came forward again

    def test_a_done_after_the_wait_ran_out_is_heard_by_the_next_ask_at_once(self):
        proxy = WatchingProxy(self)
        self.ask(proxy, timeout_seconds=0.2)
        self.user_changes(proxy, 1)
        proxy.report(event="done", app="Calculator")
        said = proxy.text(self.ask(proxy))  # no wait: they are done already
        self.assertIn("The user clicked Done on what you asked of them in Calculator", said)
        self.assertEqual(said.count("+ statictext 1"), 1)
        self.assertEqual(len(proxy.asks()), 1)

    def test_a_done_nobody_waited_for_tells_what_had_changed_at_the_press(self):
        proxy = WatchingProxy(self)
        proxy.look("Calculator", window="One")
        said = proxy.text(self.ask(proxy, timeout_seconds=0))
        self.assertIn("This call didn't wait for their Done", said)
        self.user_changes(proxy, 1)
        proxy.report(event="done", app="Calculator")
        proxy.report(event="done", app="Calculator")  # a second one says nothing new
        said = proxy.text(proxy.act({"do": "click", "on": 1}, app="Calculator"))
        self.assertEqual(said.count("The user clicked Done on what you asked of them in Calculator"), 1)
        self.assertIn("+ statictext 1, Description: Display", said)
        note = said[said.index("[ucu: The user clicked Done"):]
        self.assertNotIn("Later", note)  # what the agent's own click brought isn't the user's doing
        self.assertEqual(proxy.notes(proxy.look("Calculator")), [])

    def test_a_helper_that_stops_is_not_a_done(self):
        proxy = WatchingProxy(self)
        asking = Asking(proxy, lambda: self.ask(proxy))
        proxy.report(quit=True)
        said = proxy.text(asking.ended())
        self.assertIn("ucu's helper stopped while the user was asked to act in Calculator", said)
        self.assertNotIn("clicked Done", said.replace("whether they clicked Done", ""))

    def test_a_window_that_closed_ends_the_ask(self):
        proxy = WatchingProxy(self)
        asking = Asking(proxy, lambda: self.ask(proxy))
        proxy.report(gone="ask", app="Calculator")
        said = proxy.text(asking.ended())
        self.assertIn("The window you asked the user to act in, in Calculator, closed", said)
        asking = Asking(proxy, lambda: self.ask(proxy), asks=2)  # the same words ask anew after that
        proxy.report(event="done", app="Calculator")
        self.assertIn("The user clicked Done", proxy.text(asking.ended()))

    def test_the_agent_going_on_in_the_app_ends_the_wait(self):
        proxy = WatchingProxy(self)
        asking = Asking(proxy, lambda: self.ask(proxy))
        proxy.act({"do": "click", "on": 1}, app="Calculator")
        self.assertIn("You went on in Calculator yourself", proxy.text(asking.ended()))

    def page(self, proxy, shows):
        (Path(proxy.home.name) / "page-shows").write_text(json.dumps(shows))

    def test_a_page_that_went_elsewhere_is_told_by_its_address_and_title(self):
        for browser, app in (("chrome", "Google Chrome"), ("safari", "Safari")):
            proxy = WatchingProxy(self)
            call = getattr(proxy, browser)
            call(op="open", url="https://a.test/start")
            self.page(proxy, {**SAME_PAGE, "text": "Sign in", "parts": []})
            asking = Asking(proxy, lambda: call(op="show", text="Sign in"))
            self.page(proxy, SIGNED_IN)
            proxy.report(event="done", app=app)
            result = json.loads(asking.ended()["content"][0]["text"])
            said = result["note"]
            self.assertTrue(result["done"], browser)
            self.assertIn(f"The user clicked Done on what you asked of them in {app}", said)
            self.assertIn("Address: https://a.test/start -> https://a.test/account", said)
            self.assertNotIn("code=", said)  # what follows the path can be a token
            self.assertIn('Title: "" -> "Account"', said)
            self.assertIn("It shows another page now: `read` it.", said)
            self.assertNotIn("Welcome back", said)  # the new page is the agent's to read, not the note's to carry
            self.assertNotIn("The user sees what you ask", said)
            reads = [call for call in proxy.browser_calls(browser, "read") if call.get("what") == "interactive"]
            self.assertTrue(reads and all(call.get("untagged") for call in reads), browser)  # the agent's refs hold

    def test_what_changed_in_a_page_names_a_secret_field_without_what_was_typed(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test/start")
        self.page(proxy, {**SAME_PAGE, "text": "Pick a plan",
                          "parts": [{"ref": "c1", "tag": "input", "type": "password", "text": "Password"},
                                    {"ref": "c2", "tag": "input", "type": "text", "text": ""}]})
        asking = Asking(proxy, lambda: proxy.safari(op="show", text="Fill the form"))
        self.page(proxy, SAME_PAGE)
        proxy.report(event="done", app="Safari")
        said = json.loads(asking.ended()["content"][0]["text"])["note"]
        self.assertIn("+ Plan: Team", said)
        self.assertIn('+ input[password] "Password (filled)"', said)
        self.assertIn('+ input[text] "ana"', said)
        self.assertNotIn("Address:", said)

    def test_steps_stop_at_an_ask_the_user_hasnt_answered(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test/start")
        reply = proxy.chrome(steps=[{"op": "show", "text": "Sign in", "timeout_seconds": 0.3},
                                    {"op": "click", "text": "Next"}])
        said = reply["content"][0]["text"]
        self.assertIn("The user hasn't clicked Done in Google Chrome", said)
        self.assertIn("The steps after 1 were not made: the user isn't done.", said)
        self.assertEqual(proxy.chrome_calls("click"), [])
        self.assertEqual(proxy.asks(), [("Sign in", "Google Chrome")])  # and what was asked still shows


@unittest.skipUnless(os.path.exists("/usr/bin/osascript"), "runs browser.js's own code in macOS's JavaScript")
class SecretFieldTest(unittest.TestCase):
    """browser.js's reading of a page's fields, run on stand-ins for them."""

    HARNESS = """
let tagged = 0;
const field = (type, value, attrs) => ({ tagName: "INPUT", type, value, placeholder: attrs.placeholder,
  name: attrs.name, id: attrs.id, maxLength: attrs.maxlength || -1,
  getAttribute: (name) => (attrs[name] === undefined ? null : attrs[name]), setAttribute() { tagged += 1; } });
const fields = [
  field("password", "typed-by-hand", { "aria-label": "Password" }),
  field("text", "ana", { name: "user" }),
  field("text", "123456", { autocomplete: "one-time-code", placeholder: "Code" }),
  field("text", "4111", { autocomplete: "cc-number", name: "card" }),
  field("password", "", { placeholder: "New password" }),
  field("text", "654321", { name: "otp", placeholder: "Code from your phone" }),
  field("tel", "9876", { inputmode: "numeric", maxlength: 6, placeholder: "PIN" }),
  field("tel", "5550100", { inputmode: "numeric", placeholder: "Phone" }),
];
const document = { body: { querySelectorAll: () => fields } };
const getComputedStyle = () => ({ display: "block", visibility: "visible" });
const tabOf = () => ({ win: 1, tab: 1 });
const page = (tab, fn, args) => fn(args);
const describe = () => ({});
const ops = {
%s
};
const texts = ops.read({ what: "interactive" }).content.map((element) => element.text);
const first = tagged;
ops.read({ what: "interactive", untagged: true });
JSON.stringify({ texts, first, then: tagged });
"""

    def test_a_field_for_a_password_a_code_or_a_card_gives_its_name_and_not_what_is_in_it(self):
        source = (ROOT / "native/browser.js").read_text()
        method = re.search(r"^  read\(req\) \{.*?^  \},\n", source, re.S | re.M).group(0)
        done = subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", self.HARNESS % method],
                              capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        said = json.loads(done.stdout)
        self.assertEqual(said["texts"], ["Password (filled)", "ana", "Code (filled)", "card (filled)", "New password",
                                         "Code from your phone (filled)", "PIN (filled)", "5550100"])
        self.assertEqual((said["first"], said["then"]), (8, 8))  # a reading marked untagged leaves the refs alone


if __name__ == "__main__":
    unittest.main()
