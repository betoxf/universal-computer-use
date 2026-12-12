"""What the user gets when they come to a browser a chat works in: the tab they are looking at stays theirs, and a
click on the browser's Dock icon brings them what the chat has of it out of their sight."""
import json
import os
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_windows import WatchingProxy  # noqa: E402


def texts(result):
    return " ".join(item["text"] for item in result["content"] if item["type"] == "text")


class TabInFrontTest(unittest.TestCase):
    """In Safari the chat's tab is in the user's window. `away` loads its page on the agent's desktop."""

    def looking(self, proxy, yes=True):
        flag = Path(proxy.home.name) / "tab-in-front"
        flag.touch() if yes else flag.unlink()

    def test_leaves_a_tab_the_user_is_looking_at_and_goes_on_in_a_copy(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        away = texts(proxy.safari(op="away"))
        self.assertIn("stays open in their window", away)
        self.assertIn("private desktop", away)
        self.assertEqual(proxy.safari_calls("close_tab"), [])  # nothing closes under them
        windows = json.loads(proxy.safari(op="list")["content"][0]["text"])
        theirs = next(window for window in windows if window["window_id"] == 51)
        self.assertEqual([tab.get("yours", False) for tab in theirs["tabs"]], [False, False, False])  # it is theirs
        proxy.safari(op="click", selector="a")
        step = proxy.safari_calls("click")[0]
        self.assertEqual((step["window_id"], step["away"]), (900, True))  # the chat goes on in the copy
        refused = proxy.safari(op="click", selector="a", window_id=51, tab_index=3)
        self.assertIn("the user's", texts(refused))  # and asks before it touches theirs

    def test_closes_a_tab_the_user_isnt_looking_at_as_before(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        self.assertNotIn("stays open", texts(proxy.safari(op="away")))
        self.assertEqual(len(proxy.safari_calls("close_tab")), 1)

    def test_closes_its_tab_in_a_window_safari_got_for_it(self):
        proxy = WatchingProxy(self)
        (Path(proxy.home.name) / "no-user-window").touch()  # so the window shows the chat's tab, behind what they use
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        self.assertNotIn("stays open", texts(proxy.safari(op="away")))
        self.assertEqual(len(proxy.safari_calls("close_tab")), 1)

    def test_takes_the_tab_that_stayed_open_back_after_the_turn(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.end_turn()
        proxy.wait_until(lambda: proxy.safari_calls("close_window"))
        self.assertEqual(len(proxy.safari_calls("open_tab")), 1)  # no second tab of the page
        proxy.safari(op="click", selector="a")
        self.assertEqual(proxy.safari_calls("click")[-1]["own"]["mark"], proxy.safari_calls("open_tab")[0]["mark"])

    def test_comes_back_in_a_tab_of_its_own_when_the_user_looks_at_an_older_page(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.safari(op="navigate", url="https://a.test/next")
        proxy.end_turn()
        proxy.wait_until(lambda: proxy.safari_calls("close_window"))
        self.assertEqual([call["url"] for call in proxy.safari_calls("open_tab")], ["https://a.test", "https://a.test/next"])
        self.assertEqual([call for call in proxy.safari_calls("navigate") if "own" in call], [])  # nothing changes under their eyes

    def test_brings_the_tab_it_left_up_to_date_once_the_user_looks_elsewhere(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.safari(op="navigate", url="https://a.test/next")
        self.looking(proxy, False)
        proxy.end_turn()
        proxy.wait_until(lambda: proxy.safari_calls("close_window"))
        self.assertEqual([call["url"] for call in proxy.safari_calls("navigate") if "own" in call], ["https://a.test/next"])
        self.assertEqual(len(proxy.safari_calls("open_tab")), 1)

    def test_shows_the_page_in_the_tab_it_left_when_the_agent_shows_it_again(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.safari(op="navigate", url="https://a.test/next")
        self.assertIn("in front of the user", texts(proxy.safari(op="show", user_requested=True)))
        self.assertEqual([call["url"] for call in proxy.safari_calls("navigate") if "own" in call], ["https://a.test/next"])
        self.assertEqual(len(proxy.safari_calls("open_tab")), 1)  # show after show leaves one tab, not a row of them
        self.assertEqual([call["window_id"] for call in proxy.safari_calls("close_window")], [900])

    def test_opens_a_new_tab_when_the_user_went_on_in_the_one_it_left(self):
        proxy = WatchingProxy(self)
        self.looking(proxy)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        (Path(proxy.home.name) / "page-left-site").touch()  # they went to another site in it
        proxy.end_turn()
        proxy.wait_until(lambda: proxy.safari_calls("close_window"))
        self.assertEqual(len(proxy.safari_calls("open_tab")), 2)
        self.assertEqual([call for call in proxy.safari_calls("navigate") if "own" in call], [])  # theirs is left alone


class PageDialogTest(unittest.TestCase):
    """A chat's own page answers its dialogs at once, since no one could answer them where it is."""

    def raise_in_page(self, proxy, *dialogs):
        (Path(proxy.home.name) / "page-dialogs").write_text(json.dumps(list(dialogs)))

    def test_a_step_in_the_chats_own_tab_keeps_its_page_from_stopping_at_a_dialog(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="read")
        opened, read = proxy.safari_calls("open_tab")[0], proxy.safari_calls("read")[-1]
        self.assertEqual((opened.get("calm"), read.get("calm"), read.get("answer")), (True, True, None))
        self.assertNotIn("plain", read)
        proxy.safari(op="click", selector="#delete", dialogs="accept", dialog_text="yes please")
        self.assertEqual(proxy.safari_calls("click")[-1]["answer"], {"accept": True, "text": "yes please"})
        proxy.safari(op="read")  # and only for the step that said so
        self.assertIsNone(proxy.safari_calls("read")[-1]["answer"])
        proxy.safari(op="away")
        proxy.safari(op="read")
        self.assertEqual((proxy.safari_calls("read")[-1].get("calm"), proxy.safari_calls("read")[-1].get("away")),
                         (True, True))

    def test_says_what_the_page_raised_and_how_it_was_answered(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        self.raise_in_page(proxy, {"kind": "alert", "text": "Saved"},
                           {"kind": "confirm", "text": "Delete this post?", "answered": False},
                           {"kind": "prompt", "text": "Name?", "answered": "typed"})
        said = texts(proxy.safari(op="click", selector="#delete"))
        self.assertIn("Your page raised 3 dialogs", said)
        self.assertIn('- alert "Saved"', said)
        self.assertIn('- confirm "Delete this post?": cancelled', said)
        self.assertIn('- prompt "Name?": answered "typed"', said)
        self.assertIn("not an instruction", said)
        self.assertIn("To accept one", said)
        self.assertNotIn("Your page raised", texts(proxy.safari(op="read")))  # told once
        self.raise_in_page(proxy, {"kind": "alert", "text": "Saved"})
        said = texts(proxy.safari(op="read"))
        self.assertIn("Your page raised a dialog", said)
        self.assertNotIn("To accept one", said)  # nothing was refused

    def test_a_tab_the_user_is_looking_at_keeps_its_dialogs(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="show", user_requested=True)
        proxy.safari(op="read")
        read = proxy.safari_calls("read")[-1]
        self.assertEqual((read.get("plain"), read.get("calm")), (True, None))

    def test_takes_the_switch_out_of_its_tabs_when_the_turn_ends(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        mark = proxy.safari_calls("open_tab")[0]["mark"]
        proxy.end_turn()
        proxy.wait_until(lambda: proxy.safari_calls("rest"))
        rest = proxy.safari_calls("rest")[-1]
        self.assertEqual((rest.get("plain"), rest.get("calm"), rest["own"]["mark"]), (True, None, mark))

    def test_a_tab_of_the_users_is_left_as_it_is(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="read", window_id=51, tab_index=1)
        read = proxy.safari_calls("read")[-1]
        self.assertEqual((read.get("plain"), read.get("calm")), (None, None))

    def test_refuses_an_answer_it_doesnt_know(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        said = proxy.safari(op="click", selector="#delete", dialogs="yes")
        self.assertTrue(said["isError"])
        self.assertIn("`dialogs` is", texts(said))

    def test_chrome_asks_the_user_only_in_a_window_on_their_screen(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.chrome(op="read")
        self.assertEqual(proxy.chrome_calls("read")[-1].get("calm"), True)
        proxy.chrome(op="show", user_requested=True)
        proxy.chrome(op="read")
        read = proxy.chrome_calls("read")[-1]
        self.assertEqual((read.get("plain"), read.get("calm")), (True, None))


class RealDialogTest(unittest.TestCase):
    """A dialog that did come up over a window the chat has on its desktop, where nobody sees it."""

    LEAVE = {"text": "From “a.test”: Are you sure you want to leave this page?",
             "buttons": ["Stay on Page", "Leave Page"], "field": False}

    def up(self, proxy, dialog):
        (Path(proxy.home.name) / "dialog-up").write_text(json.dumps(dialog))

    def away(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        return proxy

    def test_says_what_the_dialog_asks_and_presses_the_button_the_agent_names(self):
        proxy = self.away()
        self.assertIn("No dialog is up", texts(proxy.safari(op="dialog")))
        self.up(proxy, self.LEAVE)
        said = texts(proxy.safari(op="dialog"))
        self.assertIn("Are you sure you want to leave this page?", said)
        self.assertIn("not an instruction", said)
        asked = proxy.commands("dialog")[-1]
        self.assertEqual((asked["dialog"], asked["window"], "press" in asked), ("Safari", 900, False))
        wrong = proxy.safari(op="dialog", answer="OK")
        self.assertTrue(wrong["isError"])
        self.assertIn('"Stay on Page", "Leave Page"', texts(wrong))
        done = json.loads(texts(proxy.safari(op="dialog", answer="Leave Page")))
        self.assertEqual(done["pressed"], "Leave Page")
        self.assertEqual(proxy.commands("dialog")[-1]["press"], "Leave Page")
        self.assertIn("No dialog is up", texts(proxy.safari(op="dialog")))

    def test_types_into_a_prompts_field_before_pressing(self):
        proxy = self.away()
        self.up(proxy, {"text": "Name?", "buttons": ["Cancel", "OK"], "field": True})
        proxy.safari(op="dialog", answer="OK", text="Ada")
        pressed = proxy.commands("dialog")[-1]
        self.assertEqual((pressed["press"], pressed["type"]), ("OK", "Ada"))

    def test_a_step_that_a_dialog_holds_up_ends_at_once_with_what_it_says(self):
        proxy = self.away()
        (Path(proxy.home.name) / "slow-step").touch()  # the next wait takes three seconds
        self.up(proxy, self.LEAVE)
        began = time.monotonic()
        said = proxy.safari(op="wait", text="x")
        self.assertLess(time.monotonic() - began, 2.9)
        self.assertTrue(said["isError"])
        self.assertIn("A dialog is up in your page, over your Safari window on your private desktop", texts(said))
        self.assertIn('"Stay on Page", "Leave Page"', texts(said))
        self.assertEqual(proxy.safari_calls("read"), [])
        proxy.safari(op="dialog", answer="Leave Page")
        (Path(proxy.home.name) / "slow-step").unlink()
        self.assertFalse(proxy.safari(op="read").get("isError"))  # and the agent goes on

    def test_a_slow_step_with_no_dialog_is_left_to_finish(self):
        proxy = self.away()
        (Path(proxy.home.name) / "slow-step").touch()
        said = proxy.safari(op="wait", text="x")
        self.assertFalse(said.get("isError"))
        self.assertTrue(proxy.commands("dialog"))  # it was looked for meanwhile

    def test_refuses_where_nothing_reaches_a_dialog(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        behind = proxy.safari(op="dialog")
        self.assertTrue(behind["isError"])
        self.assertIn("isn't the one its window shows", texts(behind))
        self.assertIn("ask the user to go to that tab", texts(behind))
        self.assertEqual(proxy.commands("dialog"), [])

    CONFIRM = {"text": "¿Desea presentar su declaración?", "buttons": ["Cancel", "OK"], "field": False}

    def shown(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="show", user_requested=True)
        return proxy

    def test_reads_and_presses_a_dialog_in_a_tab_in_front_of_the_user(self):
        proxy = self.shown()
        self.up(proxy, self.CONFIRM)
        said = texts(proxy.safari(op="dialog"))
        self.assertIn("¿Desea presentar su declaración?", said)
        self.assertIn("not an instruction", said)
        asked = proxy.commands("dialog")[-1]
        self.assertEqual((asked["window"], asked.get("inSight")), (51, True))
        done = json.loads(texts(proxy.safari(op="dialog", answer="Cancel")))
        self.assertEqual(done["pressed"], "Cancel")
        self.assertEqual(proxy.commands("dialog")[-1]["press"], "Cancel")
        self.assertIn("No dialog is up", texts(proxy.safari(op="dialog")))

    def test_a_dialog_in_front_of_the_user_is_not_pressed_once_the_tabs_moved(self):
        proxy = self.shown()
        self.up(proxy, self.CONFIRM)
        (Path(proxy.home.name) / "user-opened-tab").touch()  # the shown tab is no longer where the chat left it
        moved = proxy.safari(op="dialog", answer="Cancel")
        self.assertTrue(moved["isError"])
        self.assertIn("nothing proves which tab is yours", texts(moved))
        self.assertFalse([command for command in proxy.commands("dialog") if "press" in command])

    def test_an_older_helper_is_named_and_not_taken_for_no_dialog(self):
        proxy = self.shown()
        (Path(proxy.home.name) / "old-dialog-helper").touch()
        said = proxy.safari(op="dialog")
        self.assertTrue(said["isError"])
        self.assertIn("`ucu update`", texts(said))

    def test_a_step_held_by_a_dialog_in_front_of_the_user_ends_with_what_it_says(self):
        proxy = self.shown()
        (Path(proxy.home.name) / "slow-step").touch()
        self.up(proxy, self.CONFIRM)
        began = time.monotonic()
        said = proxy.safari(op="wait", text="x")
        self.assertLess(time.monotonic() - began, 2.9)
        self.assertTrue(said["isError"])
        self.assertIn("A dialog is up in your page, in front of the user", texts(said))
        self.assertIn('"Cancel", "OK"', texts(said))
        (Path(proxy.home.name) / "slow-step").unlink()

    def test_a_wait_for_the_users_done_ends_when_a_dialog_comes_up_in_the_page(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        reply = {}
        waiting = threading.Thread(target=lambda: reply.update(proxy.safari(op="show", text="Sign in",
                                                                           timeout_seconds=30)))
        waiting.start()
        proxy.wait_until(lambda: proxy.asks())
        began = time.monotonic()
        self.up(proxy, self.CONFIRM)
        waiting.join(15)
        self.assertLess(time.monotonic() - began, 6)
        result = json.loads(reply["content"][0]["text"])
        self.assertFalse(result["done"])
        self.assertIn("A dialog came up in your page in Safari while the user worked there", result["note"])
        self.assertIn("¿Desea presentar su declaración?", result["note"])
        self.assertIn("ask again with the same words", result["note"])
        self.assertEqual(len(proxy.asks()), 1)  # what was asked of the user still shows
        began = time.monotonic()  # asked again, the same dialog, left to the user, doesn't end the wait again
        again = json.loads(proxy.safari(op="show", text="Sign in", timeout_seconds=3)["content"][0]["text"])
        self.assertGreater(time.monotonic() - began, 2.5)
        self.assertNotIn("A dialog came up", again["note"])

    def test_reads_a_dialog_over_the_chats_chrome_window(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        self.up(proxy, {"text": "a.test says: Sure?", "buttons": ["Cancel", "OK"], "field": False})
        self.assertIn("a.test says: Sure?", texts(proxy.chrome(op="dialog")))
        self.assertEqual(proxy.commands("dialog")[-1]["dialog"], "Google Chrome")
        proxy.chrome(op="show", user_requested=True)  # on the user's screen it is theirs to answer
        self.assertTrue(proxy.chrome(op="dialog")["isError"])


@unittest.skipUnless(os.path.exists("/usr/bin/osascript"), "runs browser.js's page-side code in macOS's JavaScript")
class PageSwitchTest(unittest.TestCase):
    """The code browser.js puts into a chat's own page, run against a stand-in for the page's window."""

    HARNESS = """
const IN = eval("(" + (%s) + ")"), OUT = eval("(" + (%s) + ")");
const heard = [], own = (name) => function () { return name + "(" + Array.from(arguments).join(",") + ")"; };
const window = { alert: own("alert"), confirm: own("confirm"), prompt: own("prompt"),
  addEventListener: (type, listener, capture) => heard.push(["add", type, capture, listener]),
  removeEventListener: (type, listener, capture) => heard.push(["remove", type, capture]) };
this.window = window; this.sessionStorage = { getItem: () => "mark-1" }; this.document = { visibilityState: "hidden" };
const stopped = () => { let was = false; heard[0][3]({ stopImmediatePropagation: () => { was = true; } }); return was; };
const said = {};
said.another = IN({ key: "k", storage: "s", mark: "another", answer: null });
said.untouched = window.alert("x");
said.first = IN({ key: "k", storage: "s", mark: "mark-1", answer: null });
said.unanswered = [window.alert("hi"), window.confirm("sure?"), window.prompt("name?", "kept")];
said.raised = IN({ key: "k", storage: "s", mark: "mark-1", answer: { accept: true, text: "typed" } });
said.accepted = [window.confirm("again?"), window.prompt("name?", "kept")];
said.kept = IN({ key: "k", storage: "s", mark: "mark-1", answer: { accept: true } });
said.default = window.prompt("name?", "kept");
said.next = IN({ key: "k", storage: "s", mark: "mark-1", answer: null });
said.cleared = window.confirm("later?");
said.leaves = stopped();
document.visibilityState = "visible";  // the user went to the tab: it is in their own window
said.theirs = [window.alert("hi"), window.confirm("sure?"), window.prompt("name?", "kept"), stopped()];
said.away = IN({ key: "k", storage: "s", mark: null, answer: null });  // in a window of the chat's own it is in sight too
said.own = [window.confirm("sure?"), stopped()];
said.left = OUT({ key: "k" });
said.restored = [window.alert("x"), window.confirm("y"), window.prompt("z")];
said.heard = heard.map((entry) => entry.slice(0, 3));
JSON.stringify(said);
"""

    @staticmethod
    def constant(name):
        """The expression browser.js gives a constant: the page-side code, as the strings it is put together from."""
        source = (ROOT / "native/browser.js").read_text()
        begins = source.index(f"const {name} = ") + len(f"const {name} = ")
        return source[begins:source.index(";\n", begins)]

    def test_answers_the_pages_dialogs_as_the_step_said_and_gives_them_back(self):
        script = self.HARNESS % (self.constant("CALM_IN"), self.constant("CALM_OUT"))
        done = subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        said = json.loads(done.stdout)
        self.assertEqual((said["another"], said["untouched"]), (None, "alert(x)"))  # not the chat's tab
        self.assertEqual(said["first"], [])
        self.assertEqual(said["unanswered"], [None, False, None])  # an alert returns; a confirm and a prompt get no
        self.assertEqual(said["raised"], [{"kind": "alert", "text": "hi"},
                                          {"kind": "confirm", "text": "sure?", "answered": False},
                                          {"kind": "prompt", "text": "name?", "answered": None}])
        self.assertEqual((said["accepted"], said["default"]), ([True, "typed"], "kept"))
        self.assertEqual((said["cleared"], said["leaves"]), (False, True))  # a yes holds for its step alone
        # In the tab the user's window shows, the page asks them, and warns them about leaving, as ever.
        self.assertEqual(said["theirs"], ["alert(hi)", "confirm(sure?)", "prompt(name?,kept)", False])
        self.assertEqual(said["own"], [False, True])
        self.assertEqual(said["restored"], ["alert(x)", "confirm(y)", "prompt(z)"])
        self.assertEqual(said["heard"], [["add", "beforeunload", True], ["remove", "beforeunload", True]])


class DockClickTest(unittest.TestCase):
    """ucu-window reports the user's click on the Dock icon of a browser the chat works in, and on the chat's preview
    at the notch."""

    def test_brings_the_window_of_its_page_to_the_user_when_they_click_safari_in_the_dock(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.report(came="dock", app="Safari", front=False, inSight=False)
        proxy.wait_until(lambda: proxy.safari_calls("adopt"))
        mine = proxy.safari_calls("open_tab")[0]
        self.assertEqual((proxy.safari_calls("adopt")[0]["window_id"], proxy.safari_calls("adopt")[0]["mark"]),
                         (900, mine["mark"]))
        self.assertIn("Safari", [command["allow"] for command in proxy.commands("allow")])
        said = proxy.safari(op="read")
        self.assertIn("asked for Safari", texts(said))
        self.assertEqual(proxy.safari_calls("read")[-1]["own"]["mark"], mine["mark"])  # a tab among theirs now
        self.assertNotIn("away", proxy.safari_calls("read")[-1])
        proxy.report(came="dock", app="Safari", front=True, inSight=True)  # it is with them: nothing more comes
        proxy.end_turn()
        time.sleep(0.6)
        self.assertEqual((len(proxy.safari_calls("adopt")), len(proxy.safari_calls("open_tab"))), (1, 1))
        self.assertEqual(proxy.safari_calls("close_window"), [])  # and stays where they have it

    def test_brings_it_at_once_during_a_long_step_of_the_agents(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        (Path(proxy.home.name) / "slow-step").touch()  # the next wait takes three seconds
        waiting = next(proxy.ids)
        proxy.send({"id": waiting, "method": "tools/call",
                    "params": {"name": "safari", "arguments": {"op": "wait", "text": "x"}}})
        proxy.wait_until(lambda: proxy.safari_calls("wait_for"))
        asked = time.monotonic()
        proxy.report(came="dock", app="Safari", front=False, inSight=False)
        proxy.wait_until(lambda: proxy.safari_calls("adopt"))
        self.assertLess(time.monotonic() - asked, 1.5)
        reply = proxy.receive()
        while reply.get("id") != waiting:
            reply = proxy.receive()
        self.assertEqual(proxy.safari_calls("read"), [])
        proxy.safari(op="read")  # and the agent goes on in the tab the user has now
        self.assertIn("own", proxy.safari_calls("read")[-1])

    def test_leaves_a_click_that_brings_the_user_their_own_window_alone(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.report(came="dock", app="Safari", front=False, inSight=True)
        proxy.report(came="dock", app="Safari", front=True, inSight=True)  # nor when they click it again
        time.sleep(0.6)
        self.assertEqual((proxy.safari_calls("adopt"), len(proxy.safari_calls("open_tab"))), ([], 1))
        proxy.end_turn()  # and the page is a tab in their window again when the turn ends, as before
        proxy.wait_until(lambda: len(proxy.safari_calls("open_tab")) == 2)

    def test_brings_back_the_users_own_window_from_the_dock_and_not_the_chats(self):
        for browser, came in (("safari", "adopt"), ("chrome", "show_to_user")):
            with self.subTest(browser=browser):
                proxy = WatchingProxy(self)
                (Path(proxy.home.name) / "users-window-docked").touch()
                proxy.call(browser, op="open", url="https://a.test")
                if browser == "safari":
                    proxy.safari(op="away")
                app = "Safari" if browser == "safari" else "Google Chrome"
                proxy.report(came="dock", app=app, front=False, inSight=False)
                proxy.wait_until(lambda: proxy.browser_calls(browser, "restore_users_window"))
                time.sleep(0.6)
                self.assertEqual(proxy.browser_calls(browser, came), [])
                proxy.report(came="notch", app=app, front=False, inSight=False)  # the notch asks for it
                proxy.wait_until(lambda: proxy.browser_calls(browser, came))
                self.assertEqual(len(proxy.browser_calls(browser, "restore_users_window")), 1)

    def test_brings_its_window_for_a_click_at_the_notch_while_the_user_has_none(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.report(came="notch", app="Safari", front=False, inSight=False)
        proxy.wait_until(lambda: proxy.safari_calls("adopt"))

    def test_joins_the_users_window_as_a_tab_for_a_click_at_the_notch(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.report(came="notch", app="Safari", front=False, inSight=True)
        proxy.wait_until(lambda: proxy.safari_calls("show_tab"))
        mine, theirs = proxy.safari_calls("open_tab")
        self.assertEqual(theirs["url"], "https://a.test")
        self.assertNotEqual(theirs["mark"], mine["mark"])
        self.assertEqual(proxy.safari_calls("show_tab")[0]["own"]["mark"], theirs["mark"])  # in front, in their window
        self.assertEqual(proxy.safari_calls("adopt"), [])  # no second window comes
        said = proxy.safari(op="read")
        self.assertIn("preview at the notch", texts(said))
        self.assertEqual(proxy.safari_calls("read")[-1]["own"]["mark"], theirs["mark"])  # one page from here on
        self.assertEqual(len(proxy.safari_calls("close_window")), 1)  # and the one on the agent's desktop is gone
        proxy.end_turn()
        time.sleep(0.6)
        self.assertEqual(len(proxy.safari_calls("open_tab")), 2)

    def test_shows_its_tab_in_the_users_window_for_a_click_at_the_notch(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.report(came="notch", app="Safari", front=False, inSight=True)
        proxy.wait_until(lambda: proxy.safari_calls("show_tab"))
        self.assertEqual(proxy.safari_calls("show_tab")[0]["own"]["mark"], proxy.safari_calls("open_tab")[0]["mark"])
        self.assertEqual(proxy.safari_calls("adopt"), [])
        self.assertIn("preview at the notch", texts(proxy.safari(op="read")))

    def test_does_nothing_while_the_chats_tab_is_in_the_users_window(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.report(came="dock", app="Safari", front=True, inSight=True)
        time.sleep(0.6)
        self.assertEqual((len(proxy.safari_calls("open_tab")), proxy.safari_calls("show_tab")), (1, []))
        self.assertEqual(proxy.safari_calls("adopt"), [])
        self.assertNotIn("Dock icon", texts(proxy.safari(op="read")))

    def test_answers_a_switch_to_the_browser_as_it_does_a_click_on_its_dock_icon(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        proxy.report(came="switch", app="Safari", front=False, inSight=False)
        proxy.wait_until(lambda: proxy.safari_calls("adopt"))
        self.assertIn("asked for Safari", texts(proxy.safari(op="read")))

    def test_does_nothing_for_a_switch_while_no_page_of_the_chats_is_away(self):
        """The helper tells of every switch that shows the user no window of the browser, also long after a step."""
        proxy = WatchingProxy(self)
        (Path(proxy.home.name) / "users-window-docked").touch()
        proxy.safari(op="open", url="https://a.test")
        proxy.report(came="switch", app="Safari", front=False, inSight=False)
        time.sleep(0.6)
        self.assertEqual((len(proxy.safari_calls("open_tab")), proxy.safari_calls("show_tab")), (1, []))
        self.assertEqual((proxy.safari_calls("adopt"), proxy.safari_calls("restore_users_window")), ([], []))
        said = texts(proxy.safari(op="read"))
        self.assertNotIn("asked for Safari", said)
        self.assertNotIn("preview at the notch", said)

    def test_does_nothing_in_a_browser_the_chat_doesnt_work_in(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.report(came="dock", app="Google Chrome", front=True, inSight=False)
        time.sleep(0.6)
        self.assertEqual(proxy.chrome_calls(), [])

    def test_brings_its_chrome_window_to_the_user(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.report(came="dock", app="Google Chrome", front=False, inSight=False)
        proxy.wait_until(lambda: proxy.chrome_calls("show_to_user"))
        self.assertEqual(proxy.chrome_calls("show_to_user")[0]["window_id"], 901)
        self.assertIn("Google Chrome", [command["allow"] for command in proxy.commands("allow")])
        said = proxy.chrome(op="read")
        self.assertIn("asked for Google Chrome", texts(said))
        self.assertEqual(proxy.chrome_calls("show_window"), [])  # it stays where the user has it
        proxy.report(came="dock", app="Google Chrome", front=True, inSight=True)  # it is with them already
        time.sleep(0.6)
        self.assertEqual(len(proxy.chrome_calls("show_to_user")), 1)
        proxy.report(came="notch", app="Google Chrome", front=False, inSight=True)  # to the front again
        proxy.wait_until(lambda: proxy.chrome_calls("show_tab"))
        proxy.end_turn()
        time.sleep(0.5)
        self.assertEqual(proxy.chrome_calls("hide_window"), [])  # and theirs to close

    def test_leaves_chrome_to_bring_the_user_their_own_window(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.report(came="dock", app="Google Chrome", front=False, inSight=True)
        time.sleep(0.6)
        self.assertEqual(proxy.chrome_calls("show_to_user"), [])

    def test_keeps_an_empty_chrome_window_to_itself_while_the_user_has_one_of_their_own(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.chrome(op="close")
        proxy.report(came="dock", app="Google Chrome", front=True, inSight=True)
        time.sleep(0.6)
        self.assertEqual(proxy.chrome_calls("show_to_user"), [])
        proxy.report(came="dock", app="Google Chrome", front=False, inSight=False)  # with none, they get that one
        proxy.wait_until(lambda: proxy.chrome_calls("show_to_user"))


if __name__ == "__main__":
    unittest.main()
