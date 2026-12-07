"""Tests for signing in with an account the browser has saved itself: its list is read out of the user's sight, the
row of the account that is meant is pressed, and the browser fills it at the user's touch."""
import json
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_island_vault import FakeIslandProxy  # noqa: E402

FIELD, FIRST_ROW = "640,300", "700,340"  # where the stand-ins have the login field, and a list's first row
ANA, BOB, CAM = ["ana@a.test", "a.test"], ["bob@a.test", "a.test"], ["cam@a.test", "a.test"]


class SavedAccountTest(unittest.TestCase):
    def at_login(self, accounts=None, plan="", url="https://a.test/login", **saved):
        proxy = FakeIslandProxy(self)
        home = Path(proxy.home.name)
        (home / "page-in-sight").touch()
        if accounts is not None:
            (home / "saved-accounts").write_text(json.dumps({"accounts": accounts, **saved}))
        if plan:
            (home / "touch").write_text(plan)
        proxy.safari(op="open", url=url)
        return proxy

    @staticmethod
    def fill(proxy, **arguments):
        reply = proxy.vault(op="fill", browser="safari", **arguments)
        return json.loads(proxy.text(reply)), reply

    @staticmethod
    def presses(proxy):
        return [(entry["args"]["xy"], entry["args"].get("window_id")) for entry in proxy.batched()
                if entry["command"] == "mouse-click"]

    @staticmethod
    def lit(proxy):
        return [event.get("prompt") for event in proxy.passkey_events if event.get("active")]

    @staticmethod
    def asked_for_a_password(proxy):
        return [request for request in proxy.island_requests if request["op"] in ("vault_request", "vault_store")]

    def cleared(self, proxy):
        """Whatever happened, the helper is told it is over, which gives the front back, and the notch is clear."""
        self.assertTrue(proxy.commands("touchEnd"))
        proxy.wait_until(lambda: proxy.passkey_events and proxy.passkey_events[-1].get("active") is False)

    def test_fills_the_one_account_saved_for_the_site_at_the_users_touch(self):
        proxy = self.at_login([ANA])
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["filled"], said["submitted"]), ("ana@a.test", ["username", "password"], True))
        self.assertIs(said["touched"], True)
        self.assertEqual(proxy.safari_calls("show_tab"), [])  # nothing came to the user
        field = proxy.safari_calls("login_field")[0]
        self.assertIs(field["away"], True)  # the page is in the chat's own window, out of sight
        window = f"w-{field['window_id']}"
        # The field is pressed in the chat's window, then the account's row in the list's own window: nothing else.
        presses = self.presses(proxy)
        self.assertEqual(presses[0], (FIELD, window))
        self.assertEqual(presses[1][0], FIRST_ROW)
        self.assertNotEqual(presses[1][1], window)
        self.assertEqual(len(presses), 2)
        self.assertEqual(proxy.commands("touchPick")[-1]["touchPick"], "ana@a.test")
        self.assertEqual(proxy.commands("touchWatch")[-1]["says"], "ana@a.test")
        state = proxy.safari_calls("login_state")[-1]
        self.assertEqual((state["expect"], state["clear"], state["submit"]), ("ana@a.test", True, True))
        self.cleared(proxy)
        self.assertEqual(self.lit(proxy), ["Sign in to a.test"])  # the notch asks for the touch once the sheet is there

    def test_the_password_never_reaches_the_server_or_the_vault(self):
        proxy = self.at_login([ANA])
        said, reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertEqual(self.asked_for_a_password(proxy), [])  # nothing was typed at the notch, and nothing stored
        self.assertEqual(proxy.safari_calls("fill_login"), [])  # ucu filled nothing itself
        self.assertEqual(proxy.safari_calls("watch_login_autofill"), [])  # and read nothing of what the browser filled
        self.assertNotIn("password\":", json.dumps(proxy.safari_calls("login_state")))
        self.assertNotIn("secret", proxy.text(reply))

    def test_the_agent_hears_the_names_of_several_and_nothing_is_pressed(self):
        proxy = self.at_login([ANA, BOB])
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["accounts"], [{"user": "ana@a.test", "site": "a.test"}, {"user": "bob@a.test", "site": "a.test"}])
        self.assertEqual(said["filled"], [])
        self.assertNotIn("more", said)
        self.assertIn("`account`", said["note"])
        self.assertEqual([xy for xy, _window in self.presses(proxy)], [FIELD])  # no row was pressed
        self.assertEqual(proxy.commands("touchWatch"), [])
        self.assertFalse(any("username" in call for call in proxy.safari_calls("login_field")))  # nothing was typed
        self.assertEqual(self.asked_for_a_password(proxy), [])
        self.assertTrue(proxy.commands("touchEnd"))
        self.assertEqual(self.lit(proxy), [])  # the user was asked for nothing

    def test_reads_the_rest_of_a_sites_accounts_from_the_row_that_shows_them(self):
        proxy = self.at_login([ANA, BOB, CAM], suggested=1)
        said, _reply = self.fill(proxy)
        self.assertEqual([found["user"] for found in said["accounts"]], ["ana@a.test", "bob@a.test", "cam@a.test"])
        self.assertNotIn("more", said)
        rows = [xy for xy, _window in self.presses(proxy) if xy != FIELD]
        self.assertEqual(rows, ["700,402"])  # only the row under the one account and its line: the rest of the site's
        self.assertEqual(proxy.commands("touchWatch"), [])

    def test_a_row_that_shows_nothing_more_is_left_at_that(self):
        proxy = self.at_login([ANA, BOB, CAM], suggested=1, rest="stuck")
        said, _reply = self.fill(proxy)
        self.assertEqual([found["user"] for found in said["accounts"]], ["ana@a.test"])
        self.assertIs(said["more"], True)
        self.assertIn("may have more", said["note"])

    def test_fills_nothing_unasked_where_the_rows_words_arent_known(self):
        proxy = self.at_login([ANA], words="unknown")  # nothing tells whether the site has more accounts than this
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], [found["user"] for found in said["accounts"]]), ([], ["ana@a.test"]))
        self.assertIs(said["more"], True)
        self.assertEqual([xy for xy, _window in self.presses(proxy)], [FIELD])  # and the row under it isn't pressed
        named, _reply = self.fill(proxy, account="ana@a.test")
        self.assertEqual(named["filled"], ["username", "password"])

    def test_never_presses_the_row_that_leads_to_every_password(self):
        for accounts in ([ANA], [ANA, BOB], [["me@x.test", "b.test:8080"]]):
            with self.subTest(accounts=len(accounts)):
                proxy = self.at_login(accounts)
                self.fill(proxy)
                bottom = 340 + 42 * len(accounts) + 20  # where the stand-in's list has that row
                self.assertNotIn(f"700,{bottom}", [xy for xy, _window in self.presses(proxy)])

    def test_fills_the_account_the_agent_names(self):
        proxy = self.at_login([ANA, BOB])
        said, reply = self.fill(proxy, account="bob@a.test")
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["filled"]), ("bob@a.test", ["username", "password"]))
        self.assertEqual(proxy.safari_calls("login_field")[0]["username"], "bob@a.test")  # typed before the press
        self.assertEqual(self.presses(proxy)[-1][0], FIRST_ROW)  # of the list of that name, its own row
        self.assertEqual(len(self.presses(proxy)), 2)
        self.assertEqual(proxy.commands("touchPick")[-1]["touchPick"], "bob@a.test")

    def test_a_name_the_browser_doesnt_have_fills_nothing(self):
        proxy = self.at_login([ANA, BOB])
        said, reply = self.fill(proxy, account="zed@a.test")
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["filled"], said["accounts"], said["found"]), ([], [], False))
        self.assertIn("no account named \"zed@a.test\"", said["note"])
        self.assertEqual(proxy.commands("touchWatch"), [])
        self.assertEqual(proxy.safari_calls("login_field")[-1]["username"], "")  # the name is out of the field again
        self.assertEqual(self.asked_for_a_password(proxy), [])  # and no password is asked for under that name

    def test_an_account_saved_for_another_address_is_not_filled_unasked(self):
        proxy = self.at_login([["me@x.test", "b.test:8080"]])
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], said["accounts"]), ([], [{"user": "me@x.test", "site": "b.test:8080"}]))
        self.assertIn("saved for b.test:8080", said["note"])
        self.assertEqual(proxy.commands("touchWatch"), [])
        named, _reply = self.fill(proxy, account="me@x.test")  # the agent says it is the one
        self.assertEqual((named["account"], named["filled"]), ("me@x.test", ["username", "password"]))

    def test_chooses_again_when_the_sheet_is_another_accounts(self):
        for plan in ("wrong", "password"):  # a key of the user's chose another row, or turned the sheet around
            with self.subTest(plan=plan):
                proxy = self.at_login([ANA], plan)
                said, reply = self.fill(proxy)
                self.assertFalse(reply["result"]["isError"], said)
                self.assertEqual((said["account"], said["filled"]), ("ana@a.test", ["username", "password"]))
                self.assertEqual(len(proxy.commands("touchWatch")), 2)
                self.assertEqual(proxy.safari_calls("login_field")[-1]["username"], "ana@a.test")  # by its name now
                self.cleared(proxy)

    def test_takes_out_what_was_filled_for_another_account(self):
        proxy = self.at_login([ANA], "misfilled")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], [])
        self.assertNotIn("submitted", said)
        self.assertIn("another account", said["note"])
        self.assertFalse((Path(proxy.home.name) / "login-filled").exists())  # the page holds nothing of it any more

    def test_sends_nothing_a_key_of_the_users_left_in_the_password_field(self):
        proxy = self.at_login([ANA], "stray")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], [])
        self.assertNotIn("submitted", said)
        self.assertIn("filled nothing", said["note"])
        self.assertFalse((Path(proxy.home.name) / "login-filled").exists())  # and it is out of the field again

    def test_waits_for_the_browser_to_finish_typing_before_the_form_is_sent(self):
        proxy = self.at_login([ANA], "slow")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["filled"], said["submitted"]), (["username", "password"], True))
        states = proxy.safari_calls("login_state")
        self.assertGreater(len(states), 2)  # asked again until the password was the browser's
        self.assertTrue(all("submit" not in call for call in states[:-1]))  # and sent only then
        self.assertTrue((Path(proxy.home.name) / "login-filled").exists())  # nothing was emptied meanwhile

    def test_empties_a_password_that_was_there_before_the_browser_was_asked(self):
        proxy = self.at_login([ANA])
        (Path(proxy.home.name) / "login-filled").write_text(json.dumps({"username": "", "password": "k"}))
        said, _reply = self.fill(proxy)
        self.assertIs(proxy.safari_calls("login_field")[0]["reset"], True)
        self.assertEqual((said["account"], said["filled"]), ("ana@a.test", ["username", "password"]))

    def test_a_name_the_page_holds_doesnt_reach_an_account_saved_for_another_address(self):
        proxy = self.at_login([["me@x.test", "b.test:8080"]])
        (Path(proxy.home.name) / "login-name").write_text("me@x.test")  # the page has that name in its field
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], [])
        self.assertEqual(proxy.commands("touchWatch"), [])
        named, _reply = self.fill(proxy, account="me@x.test")  # the agent names it, and it is filled
        self.assertEqual(named["filled"], ["username", "password"])

    def test_holds_return_in_the_page_while_the_list_is_up_and_lets_it_go_after(self):
        proxy = self.at_login([ANA], "timeout")
        said, _reply = self.fill(proxy, timeout_seconds=10)
        self.assertEqual(said["sheet"], "timed out")
        self.assertGreaterEqual(proxy.safari_calls("login_field")[0]["hold"], 10)  # seconds: as long as it may take
        self.assertIs(proxy.safari_calls("login_state")[-1]["release"], True)  # nothing was sent, and Return is free

    def test_the_call_that_sends_the_form_is_the_last_the_page_gets(self):
        proxy = self.at_login([ANA])
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertIs(proxy.safari_calls("login_state")[-1]["submit"], True)  # it lets Return go in the page itself

    def test_lets_return_go_when_it_only_lists_the_accounts(self):
        proxy = self.at_login([ANA, BOB])
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], [])
        self.assertIs(proxy.safari_calls("login_state")[-1]["release"], True)

    def test_says_so_when_the_page_went_on_while_the_list_was_up(self):
        proxy = self.at_login([ANA], "list-interrupted")
        (Path(proxy.home.name) / "form-sent").touch()  # Return of the user's sent the form, with no password
        reply = proxy.vault(op="fill", browser="safari")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("no longer shows a login field", proxy.text(reply))
        self.assertEqual(self.asked_for_a_password(proxy), [])  # no password is asked for on whatever page that is

    def test_says_so_when_nothing_is_filled_after_the_sheet(self):
        proxy = self.at_login([ANA], "refused")
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], [])
        self.assertIn("filled nothing", said["note"])
        self.cleared(proxy)

    def test_gives_up_when_nobody_touches(self):
        proxy = self.at_login([ANA], "timeout")
        said, _reply = self.fill(proxy, timeout_seconds=10)
        self.assertEqual((said["filled"], said["sheet"]), ([], "timed out"))
        self.assertIn("It was cancelled.", said["note"])
        self.cleared(proxy)

    def test_opens_the_list_again_when_the_user_got_in(self):
        proxy = self.at_login([ANA], "list-interrupted")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertEqual(len(proxy.commands("choices")), 3)  # asked whether it can, then two lists: one was lost

    def test_opens_the_list_again_when_it_is_gone_before_the_row_is_pressed(self):
        proxy = self.at_login([ANA])
        (Path(proxy.home.name) / "list-gone").touch()  # the user did something just as the row was to be pressed
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertEqual([xy for xy, _window in self.presses(proxy)], [FIELD, FIRST_ROW, FIELD, FIRST_ROW])
        self.assertEqual(len(proxy.commands("touchWatch")), 1)  # nobody was asked to touch for the press that missed

    def test_presses_the_password_field_where_the_name_field_brings_no_list(self):
        proxy = self.at_login([ANA])
        (Path(proxy.home.name) / "name-field-lists-nothing").touch()
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], ["username", "password"])
        fields = proxy.safari_calls("login_field")
        self.assertEqual([call.get("prefer") for call in fields], [None, "password"])

    def test_fills_without_a_touch_where_the_browser_asks_for_none(self):
        proxy = self.at_login([ANA], "untouched")
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], said["touched"]), (["username", "password"], False))
        self.assertEqual(self.lit(proxy), [])

    def test_fills_the_name_on_a_page_that_asks_for_the_password_later(self):
        proxy = self.at_login([ANA], url="https://a.test/login?step=user")
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], said["submitted"], said["needs_next_step"]), (["username"], True, True))

    def test_fills_the_account_named_on_a_page_that_has_only_the_password_field(self):
        proxy = self.at_login([ANA, BOB], url="https://a.test/login?step=password")
        listed, _reply = self.fill(proxy)  # nothing tells which of them the page is for
        self.assertEqual([found["user"] for found in listed["accounts"]], ["ana@a.test", "bob@a.test"])
        self.assertEqual(proxy.commands("touchWatch"), [])
        said, _reply = self.fill(proxy, account="bob@a.test")
        self.assertEqual((said["account"], said["filled"]), ("bob@a.test", ["password"]))
        self.assertEqual(self.presses(proxy)[-1][0], "700,382")  # its row in the list, which no name could shorten

    def test_fills_the_account_whose_name_the_page_kept_from_the_page_before(self):
        proxy = self.at_login([ANA, BOB], url="https://a.test/login?step=password&kept=bob@a.test")
        said, reply = self.fill(proxy)  # the page says who it is for
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["filled"]), ("bob@a.test", ["password"]))
        self.assertEqual(proxy.safari_calls("login_state")[-1]["expect"], "bob@a.test")

    def test_gives_the_front_back_once_the_page_has_a_password_and_no_sheet_came(self):
        proxy = self.at_login([ANA], "untouched")
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], said["touched"]), (["username", "password"], False))
        self.assertTrue(proxy.commands("touchEnd"))

    def test_asks_the_user_to_pause_for_the_list_and_for_the_touch_only_at_the_sheet(self):
        proxy = self.at_login([ANA], "waiting")
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.cleared(proxy)
        self.assertEqual(self.lit(proxy), ["Pause to sign in", "Sign in to a.test"])
        # One banner that changes what it says: it isn't taken down between the pause and the touch.
        shown = [event.get("prompt") if event.get("active") else None for event in proxy.passkey_events]
        self.assertNotIn(None, shown[:shown.index("Sign in to a.test")])

    def test_takes_the_pause_banner_down_where_no_touch_follows_it(self):
        proxy = self.at_login([ANA, BOB], "waiting")
        said, _reply = self.fill(proxy)  # two accounts, and the agent named none: it hears their names
        self.assertEqual((said["filled"], len(said["accounts"])), ([], 2))
        self.assertEqual(self.lit(proxy), ["Pause to sign in"])
        self.cleared(proxy)

    def test_presses_nothing_while_the_user_is_busy(self):
        proxy = self.at_login([ANA], "busy")
        reply = proxy.vault(op="fill", browser="safari")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("lists its saved accounts only in a pause", proxy.text(reply))
        self.assertEqual(self.presses(proxy), [])
        self.assertEqual(self.asked_for_a_password(proxy), [])

    def test_cancels_a_sheet_an_earlier_call_left(self):
        proxy = self.at_login([ANA], "left")
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertEqual(len([command for command in proxy.commands("touch") if command.get("list")]), 2)

    def test_asks_at_the_notch_when_the_browser_has_nothing_saved(self):
        proxy = self.at_login()
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertTrue(said["remembered"])
        self.assertEqual(len([r for r in proxy.island_requests if r["op"] == "vault_request"]), 1)
        self.assertTrue(proxy.commands("touchEnd"))  # the front the list was looked for with is given back

    def test_a_login_in_ucus_own_vault_comes_first(self):
        proxy = self.at_login([ANA])
        proxy.seed_vault("a-login", domains=["a.test"], username="vault@a.test", secret="in-the-vault-pass-1")
        said, _reply = self.fill(proxy)
        self.assertEqual(said["id"], "a-login")
        self.assertEqual(proxy.commands("choices"), [])

    def test_a_forced_prompt_skips_the_browsers_accounts(self):
        proxy = self.at_login([ANA])
        said, _reply = self.fill(proxy, force_prompt=True)
        self.assertTrue(said["remembered"])
        self.assertEqual(proxy.commands("choices"), [])

    def test_an_older_helper_is_asked_for_no_list(self):
        proxy = self.at_login([ANA], "old")
        said, _reply = self.fill(proxy)
        self.assertTrue(said["remembered"])  # the password was asked for at the notch, as before
        self.assertEqual(proxy.commands("touch"), [])  # and nothing took the front

    def test_chrome_asks_as_before(self):
        proxy = FakeIslandProxy(self)
        (Path(proxy.home.name) / "saved-accounts").write_text(json.dumps({"accounts": [ANA]}))
        proxy.chrome(op="open", url="https://a.test/login")
        said = json.loads(proxy.text(proxy.call("vault", op="fill", browser="chrome")))
        self.assertTrue(said["remembered"])
        self.assertEqual(proxy.commands("choices"), [])

    def test_tells_agents_how_to_choose_an_account(self):
        proxy = FakeIslandProxy(self)
        tools = {tool["name"]: tool for tool in proxy.request("tools/list")["result"]["tools"]}
        self.assertIn("`accounts`", tools["vault"]["description"])
        self.assertIn("`account`", tools["vault"]["description"])


if __name__ == "__main__":
    unittest.main()
