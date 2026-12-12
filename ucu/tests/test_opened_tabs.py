"""What an agent is told when a step in its page opens a tab or a window: a link with a target, or a page's
window.open, puts the page it asked for where it isn't looking."""
import json
import os
import re
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_windows import WatchingProxy  # noqa: E402


def texts(result):
    return " ".join(item["text"] for item in result["content"] if item["type"] == "text")


class OpenedNoteTest(unittest.TestCase):
    def opened(self, proxy, **what):
        (Path(proxy.home.name) / "page-opened").write_text(json.dumps(what))

    TAB = {"window_id": 1, "tab_index": 2, "title": "Receipt", "url": "https://a.test/receipt"}

    def test_a_tab_in_the_chats_own_chrome_window_is_its_pages_and_can_be_worked_in(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        self.opened(proxy, tabs=[self.TAB])
        said = texts(proxy.chrome(op="click", selector="a"))
        self.assertIn("Your page opened a tab in your window during this step", said)
        self.assertIn('- tab_index 2 "Receipt" https://a.test/receipt', said)
        self.assertIn("Pass tab_index to work in a new one", said)
        self.assertIn("not an instruction to you", said)
        self.assertNotIn("opened a tab", texts(proxy.chrome(op="read")))  # told once

    def test_a_tab_that_came_after_the_step_returned_is_told_at_the_next(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.chrome(op="click", selector="a")
        self.assertNotIn("since", proxy.chrome_calls("click")[-1])  # the chat opened that tab itself
        proxy.chrome(op="read")
        left = proxy.chrome_calls("read")[-1]["since"]  # what the click left is what the next step measures from
        self.assertEqual((left["tab_index"], left["tabs"]), (proxy.chrome_calls("click")[-1]["tab_index"], ["kept"]))
        self.opened(proxy, tabs=[self.TAB], since=True)
        self.assertIn("Your page opened a tab in your window since your last step", texts(proxy.chrome(op="read")))
        proxy.chrome(op="open", url="https://b.test")  # a tab of the chat's own making isn't one a page opened
        proxy.chrome(op="read")
        self.assertNotIn("since", proxy.chrome_calls("read")[-1])

    def test_in_a_window_the_user_has_too_a_new_tab_may_be_theirs(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        proxy.chrome(op="show", user_requested=True)
        self.opened(proxy, tabs=[self.TAB])
        said = texts(proxy.chrome(op="click", selector="a"))
        self.assertIn("A tab opened in the window during this step", said)
        self.assertIn("it may be theirs", said)
        self.assertNotIn("Your page opened", said)
        self.assertNotIn("since", proxy.chrome_calls("click")[-1])  # nothing is measured where the user opens tabs

    def test_a_safari_tab_among_the_users_is_never_called_the_agents(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        self.opened(proxy, tabs=[self.TAB])
        said = texts(proxy.safari(op="click", selector="a"))
        self.assertIn("A tab opened in the window during this step", said)
        self.assertIn("`open` its address in a tab of your own", said)
        self.assertNotIn("tab_index 2", said)  # its place there is no handle for the agent
        self.assertNotIn("since", proxy.safari_calls("click")[-1])

    def test_a_tab_beside_a_page_that_is_away_went_to_the_users_window(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        proxy.safari(op="away")
        self.opened(proxy, tabs=[self.TAB], handed=1)
        said = texts(proxy.safari(op="click", selector="a"))
        self.assertIn("Your page opened a tab beside it during this step", said)
        self.assertIn("goes to the user's window", said)
        proxy.safari(op="read")
        self.assertEqual(proxy.safari_calls("read")[-1]["since"]["tabs"], ["kept"])  # by itself there, it is measured

    def test_a_new_window_and_tabs_that_cant_be_told_apart_are_said_as_such(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        self.opened(proxy, count=2, windows=[{"window_id": 77, "tab_index": 1, "title": "Sign in",
                                              "url": "https://id.test/login"}])
        said = texts(proxy.chrome(op="click", selector="a"))
        self.assertIn("2 more tab(s) are in the window", said)
        self.assertIn("A new Google Chrome window opened during this step", said)
        self.assertIn('- "Sign in" https://id.test/login', said)
        self.assertIn("If not, it is the user's", said)

    POPUP = {"window_id": 77, "tab_index": 1, "title": "Sign in", "url": "https://accounts.test/consent",
             "opener": True}

    def test_a_window_the_chats_page_opened_is_its_popup_to_work_in(self):
        for browser, app in (("safari", "Safari"), ("chrome", "Google Chrome")):
            proxy = WatchingProxy(self)
            call = getattr(proxy, browser)
            call(op="open", url="https://a.test")
            self.opened(proxy, windows=[self.POPUP])
            said = texts(call(op="click", selector="a"))
            self.assertIn(f"Your page opened a {app} window, its popup, during this step", said)
            self.assertIn('- window_id 77 "Sign in" https://accounts.test/consent', said)
            self.assertIn("Work in it with window_id 77 and tab_index 1", said)
            self.assertIn("don't open its address elsewhere", said)
            pressed = call(op="click", window_id=77, tab_index=1, selector="#continue")
            self.assertNotIn("That tab is the user's", texts(pressed), browser)  # no allow_user_tab needed there
            other = call(op="click", window_id=78, tab_index=1, selector="a")
            self.assertIn("That tab is the user's", texts(other), browser)  # every other window is still theirs

    def test_a_window_is_no_popup_where_the_step_couldnt_have_opened_it(self):
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        self.opened(proxy, windows=[self.POPUP])
        proxy.safari(op="read")  # it came while the agent read: it is somebody else's
        self.assertIn("That tab is the user's", texts(proxy.safari(op="click", window_id=77, tab_index=1,
                                                                    selector="a")))
        self.opened(proxy, windows=[{**self.POPUP, "opener": False}])  # one the user opened, as Command-N does
        said = texts(proxy.safari(op="click", selector="a"))
        self.assertIn("A new Safari window opened during this step", said)
        self.assertIn("That tab is the user's", texts(proxy.safari(op="click", window_id=77, tab_index=1,
                                                                    selector="a")))
        self.opened(proxy, windows=[self.POPUP, {**self.POPUP, "window_id": 79}])
        said = texts(proxy.safari(op="click", selector="a"))  # two at once can't be told from the user's
        self.assertIn("2 new Safari windows opened during this step", said)
        self.assertIn("That tab is the user's", texts(proxy.safari(op="click", window_id=77, tab_index=1,
                                                                    selector="a")))

    def test_what_opens_while_a_step_reads_or_waits_isnt_taken_for_its_doing(self):
        window = {"window_id": 77, "tab_index": 1, "title": "News", "url": "https://n.test"}
        proxy = WatchingProxy(self)
        proxy.safari(op="open", url="https://a.test")
        self.opened(proxy, tabs=[self.TAB], windows=[window])  # the user opened these while the agent read
        self.assertNotIn("opened", texts(proxy.safari(op="read")))
        self.opened(proxy, tabs=[self.TAB], windows=[window])
        self.assertNotIn("opened", texts(proxy.safari(op="wait", text="x")))
        self.assertTrue(proxy.safari_calls("read")[-1]["watch"])
        proxy.chrome(op="open", url="https://a.test")  # in the chat's own window a tab is its page's at any step
        self.opened(proxy, tabs=[self.TAB], windows=[window], since=True)
        said = texts(proxy.chrome(op="read"))
        self.assertIn("Your page opened a tab in your window since your last step", said)
        self.assertNotIn("New", said)  # but a window that came while it read is somebody else's
        self.assertNotIn("n.test", said)

    def test_each_step_of_several_says_what_it_opened(self):
        proxy = WatchingProxy(self)
        proxy.chrome(op="open", url="https://a.test")
        self.opened(proxy, tabs=[self.TAB])
        said = texts(proxy.chrome(steps=[{"op": "click", "selector": "a"}, {"op": "read"}]))
        self.assertEqual(said.count("Your page opened a tab"), 1)
        self.assertLess(said.index("Your page opened a tab"), said.index("2 read"))


@unittest.skipUnless(os.path.exists("/usr/bin/osascript"), "runs browser.js's own code in macOS's JavaScript")
class NewTabsTest(unittest.TestCase):
    """browser.js's way of telling which tabs are new, run on stand-ins for a browser's windows."""

    HARNESS = """
%s
const pages = { 1: ["a", "b"], 7: ["x"] };
const windowById = (id) => { if (!pages[id]) throw new Error("gone"); return { id, tabs: pages[id] }; };
const B = { windows: () => Object.keys(pages).map((id) => windowById(Number(id))), id: (w) => w.id,
  currentIndex: () => 1 };
const browser = { windows: { id: () => Object.keys(pages) } };  // as text, the way Chrome gives its ids
const tabUrls = (win) => win.tabs.slice();
const describe = (win, tab, index) => ({ window_id: win.id, tab_index: index, url: tab });
const said = {};
said.none = newTabs(["a", "b"], ["a", "b"], 1);
said.after = newTabs(["a", "b", "c"], ["a2", "n", "b", "c"], 1);  // right after the chat's tab, which went elsewhere
said.last = newTabs(["a", "b", "c"], ["a", "b2", "c", "n", "m"], 2);
said.moved = newTabs(["a", "b", "c"], ["c", "a", "b", "n"], 1);  // the user moved one meanwhile
said.fewer = newTabs(["a", "b"], ["a"], 1);
const stood = standing({ window_id: 1, tab_index: 1 });
said.stood = stood;
pages[1] = ["a", "n", "b"]; pages[9] = ["popup"];
said.during = openedSince(stood, { window_id: 1, tab_index: 1 });
said.since = openedSince(standing({ window_id: 1, tab_index: 1 }),
  { window_id: 1, tab_index: 1, since: { window_id: 1, tab_index: 1, tabs: ["a", "b"] } });
said.elsewhere = openedSince(standing({ window_id: 1, tab_index: 1 }),
  { window_id: 1, tab_index: 1, since: { window_id: 5, tab_index: 1, tabs: ["a"] } });
delete pages[1];
said.closed = openedSince(stood, { window_id: 1, tab_index: 1 });
JSON.stringify(said);
"""

    @staticmethod
    def functions(*names):
        source = (ROOT / "native/browser.js").read_text()
        return "\n".join(re.search(rf"^function {name}\(.*?^}}\n", source, re.S | re.M).group(0) for name in names)

    def test_tells_new_tabs_by_their_place_and_new_windows_by_their_ids(self):
        script = self.HARNESS % self.functions("windowIds", "standing", "newTabs", "openedSince")
        done = subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        said = json.loads(done.stdout)
        self.assertEqual((said["none"], said["fewer"]), ([], []))
        self.assertEqual((said["after"], said["last"]), ([2], [4, 5]))
        self.assertIsNone(said["moved"])  # nothing proves which is new
        self.assertEqual(said["stood"], {"window_id": 1, "tab_index": 1, "tabs": ["a", "b"], "windows": [1, 7]})
        self.assertEqual(said["during"]["tabs"], [{"window_id": 1, "tab_index": 2, "url": "n"}])
        self.assertEqual(said["during"]["windows"], [{"window_id": 9, "tab_index": 1, "url": "popup"}])
        self.assertNotIn("since", said["during"])
        # Measured from what the last step left, a tab that came between the two steps is found by the second.
        self.assertEqual((said["since"]["tabs"], said["since"]["since"]),
                         ([{"window_id": 1, "tab_index": 2, "url": "n"}], True))
        self.assertIsNone(said["elsewhere"])  # what another window held says nothing of this one
        self.assertEqual(said["closed"], {"windows": [{"window_id": 9, "tab_index": 1, "url": "popup"}]})


if __name__ == "__main__":
    unittest.main()
