"""Tests for which account is signed in with where the browser has several saved for a site: the notch asks the user,
the site keeps the account that signed in, and the next sign-in there takes it without asking."""
import json
import os
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_island_vault import FakeIslandProxy  # noqa: E402

FIELD, FIRST_ROW, SECOND_ROW, THIRD_ROW = "640,300", "700,340", "700,382", "700,424"
ANA, BOB = ["ana@a.test", "a.test"], ["bob@a.test", "a.test"]
KEY = ["ana@a.test", "Passkey for this website", "passkey"]
ANA_HERE = ["ana@a.test", "Password for this website", "password"]
BOB_HERE = ["bob@a.test", "Password for this website", "password"]
FRAMED = "https://a.test/framed"


class AccountChoiceTest(unittest.TestCase):
    def at_login(self, accounts, url="https://a.test/login", choice=None, usual=None, browser="safari", plan="",
                 **saved):
        with mock.patch.dict(os.environ, {"UCU_FRAME_SETTLES": "1.5"}):
            proxy = FakeIslandProxy(self)
        home = Path(proxy.home.name)
        if plan:
            (home / "touch").write_text(plan)
        (home / "page-in-sight").touch()
        (home / "saved-accounts").write_text(json.dumps({"accounts": accounts, **saved}))
        if url == FRAMED:
            (home / "frame-outcome").write_text("left")
        if choice is not None:
            proxy.next_choice = {"decision": "chosen", "index": choice} if isinstance(choice, int) else {"decision": choice}
        if usual:
            proxy.auth_prefs["a.test"] = {"method": "saved_account", "provider": None, **usual}
        getattr(proxy, browser)(op="open", url=url)
        return proxy

    @staticmethod
    def fill(proxy, browser="safari", **arguments):
        reply = proxy.vault(op="fill", browser=browser, **arguments)
        return json.loads(proxy.text(reply)), reply

    @staticmethod
    def presses(proxy):
        return [entry["args"]["xy"] for entry in proxy.batched() if entry["command"] == "mouse-click"]

    @staticmethod
    def asked(proxy):
        return [request for request in proxy.island_requests if request["op"] == "choose"]

    @staticmethod
    def kept(proxy):
        pref = proxy.auth_prefs.get("a.test") or {}
        return pref.get("method"), pref.get("account"), pref.get("kind")

    def test_the_notch_asks_which_of_several_and_the_one_chosen_is_filled(self):
        proxy = self.at_login([ANA, BOB], choice=1)
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["filled"]), ("bob@a.test", ["username", "password"]))
        self.assertNotIn("accounts", said)  # the agent hears the one that signed in, not what else is saved
        question = self.asked(proxy)
        self.assertEqual(len(question), 1)
        self.assertEqual([(option["label"], option["detail"]) for option in question[0]["options"]],
                         [("ana@a.test", "Password"), ("bob@a.test", "Password")])
        self.assertEqual((question[0]["title"], question[0]["badge"]), ("Which account?", "a.test"))
        # The list is taken down for the question, and opened again for the account that was chosen.
        self.assertGreaterEqual(len(proxy.commands("touchEnd")), 2)
        self.assertEqual(len([command for command in proxy.commands("touch") if command.get("list")]), 2)
        self.assertEqual(proxy.commands("touchPick")[-1]["touchPick"], "bob@a.test")

    def test_the_site_keeps_the_account_that_signed_in(self):
        proxy = self.at_login([ANA, BOB], choice=1)
        self.fill(proxy)
        self.assertEqual(self.kept(proxy), ("saved_account", "bob@a.test", None))

    def test_the_next_sign_in_takes_the_sites_account_without_asking(self):
        proxy = self.at_login([ANA, BOB], choice=0, usual={"account": "bob@a.test"})
        said, _reply = self.fill(proxy)
        self.assertEqual((said["account"], said["filled"]), ("bob@a.test", ["username", "password"]))
        self.assertEqual(self.asked(proxy), [])
        self.assertEqual(self.presses(proxy), [FIELD, SECOND_ROW])  # nothing is typed to find it

    def test_an_account_the_browser_no_longer_has_is_asked_about_again(self):
        proxy = self.at_login([ANA, BOB], choice=0, usual={"account": "cam@a.test"})
        said, _reply = self.fill(proxy)
        self.assertEqual(said["account"], "ana@a.test")
        self.assertEqual(len(self.asked(proxy)), 1)
        self.assertEqual(self.kept(proxy), ("saved_account", "ana@a.test", None))

    def test_the_sites_account_comes_before_a_login_in_ucus_own_vault(self):
        proxy = self.at_login([ANA, BOB], usual={"account": "bob@a.test"})
        proxy.seed_vault("a-login", domains=["a.test"], username="vault@a.test")
        said, _reply = self.fill(proxy)
        self.assertEqual((said["method"], said["account"]), ("saved_account", "bob@a.test"))
        self.assertEqual([request for request in proxy.island_requests if request["op"] == "vault_resolve"], [])

    def test_fills_nothing_when_the_user_chooses_none(self):
        proxy = self.at_login([ANA, BOB], choice="denied")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["filled"], said["declined"]), ([], True))
        self.assertNotIn("accounts", said)
        self.assertEqual(self.presses(proxy), [FIELD])
        self.assertEqual(self.kept(proxy), (None, None, None))
        self.assertEqual([request for request in proxy.island_requests if request["op"] == "vault_request"], [])

    def test_the_agent_hears_the_names_when_nobody_answers(self):
        proxy = self.at_login([ANA, BOB], choice="timeout")
        said, _reply = self.fill(proxy)
        self.assertEqual([found["user"] for found in said["accounts"]], ["ana@a.test", "bob@a.test"])
        self.assertEqual(self.presses(proxy), [FIELD])

    def test_the_agent_hears_the_names_from_a_notch_app_that_cant_ask(self):
        proxy = self.at_login([ANA, BOB])
        said, _reply = self.fill(proxy)
        self.assertEqual(len(self.asked(proxy)), 1)  # asked, and it didn't know the question
        self.assertEqual([found["user"] for found in said["accounts"]], ["ana@a.test", "bob@a.test"])

    def test_more_accounts_than_the_notch_shows_go_to_the_agent(self):
        many = [[f"user{number}@a.test", "a.test"] for number in range(7)]
        proxy = self.at_login(many, choice=0)
        said, _reply = self.fill(proxy)
        self.assertEqual(self.asked(proxy), [])
        self.assertEqual(len(said["accounts"]), 7)

    def test_a_name_the_agent_gives_is_not_asked_about(self):
        proxy = self.at_login([ANA, BOB], choice=1)
        said, _reply = self.fill(proxy, account="ana@a.test")
        self.assertEqual(said["account"], "ana@a.test")
        self.assertEqual(self.asked(proxy), [])
        self.assertEqual(self.kept(proxy), ("saved_account", "ana@a.test", None))  # the first to sign in here

    def test_a_name_the_agent_gives_doesnt_replace_the_sites_own(self):
        proxy = self.at_login([ANA, BOB], usual={"account": "bob@a.test"})
        said, _reply = self.fill(proxy, account="ana@a.test")
        self.assertEqual(said["account"], "ana@a.test")
        self.assertEqual(self.kept(proxy)[1], "bob@a.test")

    def test_says_where_an_account_is_saved_when_it_isnt_this_site(self):
        proxy = self.at_login([ANA, ["bob@a.test", "b.test"]], choice=1)
        said, _reply = self.fill(proxy)
        self.assertEqual(self.asked(proxy)[0]["options"][1]["detail"], "Password, saved for b.test")
        self.assertEqual(said["account"], "bob@a.test")  # the user chose it, knowing where it is from
        self.assertEqual(self.kept(proxy), (None, None, None))  # and is asked again: it is never taken unasked

    def test_another_browser_signs_in_as_it_did_before_the_site_had_an_account(self):
        proxy = self.at_login([ANA, BOB], url="https://a.test/login?oauth", browser="chrome",
                              usual={"account": "bob@a.test"})
        proxy.remembered_keys.add("oauth:google")
        said, reply = self.fill(proxy, browser="chrome")
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["method"], said["provider"]), ("oauth", "Google"))

    def test_signs_in_as_before_where_the_browsers_list_cant_be_read(self):
        proxy = self.at_login([ANA, BOB], url="https://a.test/login?oauth", plan="old",
                              usual={"account": "bob@a.test"})
        proxy.remembered_keys.add("oauth:google")
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["method"], said["provider"]), ("oauth", "Google"))
        self.assertEqual(self.presses(proxy), [])

    def test_the_sites_account_comes_before_a_provider_allowed_everywhere(self):
        proxy = self.at_login([ANA, BOB], url="https://a.test/login?oauth", usual={"account": "bob@a.test"})
        proxy.remembered_keys.add("oauth:google")
        said, _reply = self.fill(proxy)
        self.assertEqual((said["method"], said["account"]), ("saved_account", "bob@a.test"))

    def test_an_account_filled_unasked_doesnt_replace_another_way_the_site_signs_in(self):
        proxy = self.at_login([ANA])
        proxy.auth_prefs["a.test"] = {"method": "oauth", "provider": "google", "account": None}
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertEqual(self.kept(proxy)[0], "oauth")

    def test_the_users_own_choice_replaces_another_way_the_site_signs_in(self):
        proxy = self.at_login([ANA, BOB], choice=1)
        proxy.auth_prefs["a.test"] = {"method": "oauth", "provider": "google", "account": None}
        self.fill(proxy)
        self.assertEqual(self.kept(proxy), ("saved_account", "bob@a.test", None))

    def test_a_notch_app_from_before_is_asked_for_no_login_and_told_to_keep_nothing(self):
        proxy = self.at_login([ANA])
        proxy.island_version = "fake-island 3"
        reply = proxy.vault(op="fill", browser="safari")
        self.assertTrue(reply["result"]["isError"])
        self.assertIn("from before it asked about every new place", proxy.text(reply))
        asked = {request["op"] for request in proxy.island_requests}
        self.assertEqual(asked & {"vault_resolve", "vault_request", "vault_store", "set_auth_pref"}, set())

    def test_in_a_frame_the_kind_chosen_is_the_row_pressed_and_kept(self):
        proxy = self.at_login([KEY, ANA_HERE, BOB_HERE], url=FRAMED, choice=1)
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["signed_in"]), ("ana@a.test", True))
        self.assertEqual([option["detail"] for option in self.asked(proxy)[0]["options"]],
                         ["Passkey", "Password", "Password"])
        self.assertEqual(self.presses(proxy), [FIELD, FIELD, SECOND_ROW])
        self.assertEqual(self.kept(proxy), ("saved_account", "ana@a.test", "password"))

    def test_in_a_frame_the_sites_passkey_is_pressed_though_a_password_of_that_name_is_listed_first(self):
        proxy = self.at_login([ANA_HERE, KEY, BOB_HERE], url=FRAMED, usual={"account": "ana@a.test", "kind": "passkey"})
        said, _reply = self.fill(proxy)
        self.assertIs(said["signed_in"], True)
        self.assertEqual(self.asked(proxy), [])
        self.assertEqual(self.presses(proxy), [FIELD, SECOND_ROW])

    def test_the_sites_account_comes_before_the_one_the_browser_suggests(self):
        proxy = self.at_login([KEY, ANA_HERE, BOB_HERE], url=FRAMED, suggested=1, usual={"account": "bob@a.test"})
        said, _reply = self.fill(proxy)
        self.assertEqual((said["account"], said["signed_in"]), ("bob@a.test", True))
        self.assertEqual(self.presses(proxy)[-1], THIRD_ROW)  # behind the row that shows the rest
        self.assertEqual(self.asked(proxy), [])

    def test_the_one_the_browser_suggests_is_taken_when_the_sites_account_is_gone(self):
        proxy = self.at_login([KEY, ANA_HERE, BOB_HERE], url=FRAMED, suggested=1, usual={"account": "cam@a.test"})
        said, _reply = self.fill(proxy)
        self.assertEqual((said["account"], said["signed_in"]), ("ana@a.test", True))
        self.assertEqual(self.asked(proxy), [])
        self.assertEqual(self.presses(proxy)[-1], FIRST_ROW)
        self.assertEqual(self.kept(proxy), ("saved_account", "ana@a.test", "passkey"))

    def test_keeps_nothing_of_a_sign_in_that_filled_nothing(self):
        proxy = self.at_login([KEY], url=FRAMED, suggested=1)
        (Path(proxy.home.name) / "frame-outcome").write_text("stays")
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], [])
        self.assertEqual(self.kept(proxy), (None, None, None))


if __name__ == "__main__":
    unittest.main()
