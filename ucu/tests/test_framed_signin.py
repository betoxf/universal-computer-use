"""Tests for signing in where the form sits in a frame of another site: the page's script finds no field, so the field
comes from the browser's own tree, and whether the sign-in went through is read from the page having left its form.
Where a page takes a passkey too, the browser says under an account's name what kind it is, and that it is this
website's."""
import json
import os
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from test_island_vault import FakeIslandProxy  # noqa: E402

FIELD, FIRST_ROW, SECOND_ROW = "640,300", "700,340", "700,382"
KEY = ["ana@a.test", "Passkey for this website", "passkey"]
ANA = ["ana@a.test", "Password for this website", "password"]
BOB = ["bob@a.test", "Password for this website", "password"]
FRAMED = "https://a.test/framed"


class FramedSignInTest(unittest.TestCase):
    def at_login(self, accounts, outcome="left", url=FRAMED, fields=None, plan="", **saved):
        with mock.patch.dict(os.environ, {"UCU_FRAME_SETTLES": "1.5"}):  # how long a page may keep its form
            proxy = FakeIslandProxy(self)
        home = Path(proxy.home.name)
        (home / "page-in-sight").touch()
        (home / "saved-accounts").write_text(json.dumps({"accounts": accounts, **saved}))
        (home / "frame-outcome").write_text(outcome)
        if fields is not None:
            (home / "frame-fields").write_text(json.dumps(fields))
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

    def test_signs_in_with_the_passkey_the_browser_suggests_for_a_form_in_a_frame(self):
        proxy = self.at_login([KEY, ANA, BOB], suggested=1, device=True)
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["account"], said["signed_in"], said["filled"], said["touched"]),
                         ("ana@a.test", True, [], True))
        self.assertIn("passkey", said["note"])
        self.assertEqual(proxy.safari_calls("show_tab"), [])  # nothing came to the user
        asked = proxy.commands("fields")[0]
        self.assertEqual(asked["within"], [540, 250, 400, 300])  # only the fields in the frame are asked for
        window = f"w-{asked['window']}"
        # The field is pressed where the browser's own tree has it, then the passkey's row: no other row, though
        # the site has more accounts behind the row below.
        presses = self.presses(proxy)
        self.assertEqual((presses[0], presses[1][0], len(presses)), ((FIELD, window), FIRST_ROW, 2))
        self.assertFalse([command for command in proxy.commands("choices") if "unlike" in command])
        self.assertEqual(proxy.commands("touchPick")[-1]["touchPick"], "ana@a.test")
        self.assertEqual(proxy.safari_calls("login_state"), [])  # no field there is the script's to ask or to send
        self.assertEqual([request for request in proxy.island_requests if request["op"] == "vault_request"], [])
        self.assertTrue(proxy.commands("touchEnd"))
        self.assertIn("Sign in to a.test", [event.get("prompt") for event in proxy.passkey_events if event.get("active")])

    def test_types_nothing_into_a_frame_and_holds_no_key_there(self):
        proxy = self.at_login([KEY], suggested=1)
        self.fill(proxy, account="ana@a.test")
        fields = proxy.safari_calls("login_field")
        self.assertEqual(len(fields), 1)  # asked once, and it found nothing
        self.assertNotIn("type", [call["op"] for call in proxy.safari_calls()])

    def test_the_agent_hears_the_kinds_where_the_browser_suggests_several(self):
        proxy = self.at_login([KEY, ANA, BOB])
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], [])
        self.assertEqual(said["accounts"], [{"user": "ana@a.test", "site": "id.a.test", "kind": "passkey"},
                                            {"user": "ana@a.test", "site": "id.a.test", "kind": "password"},
                                            {"user": "bob@a.test", "site": "id.a.test", "kind": "password"}])
        self.assertEqual(len(self.presses(proxy)), 1)  # the field, and no row

    def test_a_name_that_is_a_passkey_and_a_password_fills_the_one_listed_first(self):
        proxy = self.at_login([ANA, KEY, BOB])
        said, _reply = self.fill(proxy, account="ana@a.test")
        self.assertIs(said["signed_in"], True)
        self.assertEqual(self.presses(proxy)[1][0], FIRST_ROW)

    def test_finds_a_named_account_behind_the_row_that_shows_the_rest(self):
        proxy = self.at_login([KEY, ANA, BOB], suggested=1)
        said, _reply = self.fill(proxy, account="bob@a.test")
        self.assertEqual((said["account"], said["signed_in"]), ("bob@a.test", True))
        self.assertEqual(len(self.presses(proxy)), 3)  # the field, the row that shows the rest, and its row

    def test_an_account_saved_for_the_site_the_frame_is_part_of_is_this_sites(self):
        proxy = self.at_login([["ana@a.test", "a.test"]], outcome="filled",
                              fields=[{"at": [640, 300], "secure": False, "holds": False},
                                      {"at": [640, 350], "secure": True, "holds": False}])
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual((said["filled"], said["submitted"]), (["username", "password"], False))
        self.assertIn("frame of id.a.test", said["note"])
        self.assertNotIn("signed_in", said)

    def test_waits_for_the_browser_to_type_the_password_after_the_name(self):
        proxy = self.at_login([["ana@a.test", "a.test"]], outcome="typing",
                              fields=[{"at": [640, 300], "secure": False, "holds": False},
                                      {"at": [640, 350], "secure": True, "holds": False}])
        said, _reply = self.fill(proxy)
        self.assertEqual(said["filled"], ["username", "password"])
        self.assertNotIn("needs_next_step", said)

    def test_says_a_name_alone_was_filled_where_no_password_follows(self):
        proxy = self.at_login([["ana@a.test", "a.test"]], outcome="filled",
                              fields=[{"at": [640, 300], "secure": False, "holds": False}])
        said, _reply = self.fill(proxy)
        self.assertEqual((said["filled"], said["needs_next_step"]), (["username"], True))

    def test_an_account_saved_for_a_site_that_only_looks_alike_is_not_filled_unasked(self):
        for site in ("nota.test", "a.test.evil.test", "test", "id.a.test:8080"):
            with self.subTest(site=site):
                proxy = self.at_login([["ana@a.test", site]])
                said, _reply = self.fill(proxy)
                self.assertEqual(said["filled"], [])
                self.assertEqual(len(self.presses(proxy)), 1)

    def test_presses_the_password_field_where_the_name_is_there_already(self):
        proxy = self.at_login([ANA], outcome="left", fields=[{"at": [640, 300], "secure": False, "holds": True},
                                                             {"at": [640, 350], "secure": True, "holds": False}])
        said, _reply = self.fill(proxy, account="ana@a.test")
        self.assertIs(said["signed_in"], True)
        self.assertEqual(self.presses(proxy)[0][0], "640,350")

    def test_says_so_and_presses_nothing_again_when_the_page_keeps_its_form(self):
        proxy = self.at_login([KEY], outcome="stays", suggested=1)
        said, reply = self.fill(proxy)
        self.assertFalse(reply["result"]["isError"], said)
        self.assertEqual(said["filled"], [])
        self.assertNotIn("signed_in", said)
        self.assertIn("still shows its sign-in form", said["note"])
        self.assertEqual(len(self.presses(proxy)), 2)  # the user is not asked for a second touch
        self.assertEqual(len(proxy.commands("touchWatch")), 1)

    def test_a_page_without_a_frame_or_a_field_is_left_to_the_notch(self):
        proxy = self.at_login([KEY], url="https://a.test/login?step=none")
        (Path(proxy.home.name) / "page-in-sight").unlink()
        said, _reply = self.fill(proxy, prompt_if_missing=False)
        self.assertEqual((said["filled"], said["found"]), ([], False))
        self.assertEqual(self.presses(proxy), [])

    def test_an_older_helper_reads_no_fields_and_nothing_is_pressed(self):
        proxy = self.at_login([KEY], plan="old")
        said, _reply = self.fill(proxy, prompt_if_missing=False)
        self.assertEqual(said["filled"], [])
        self.assertEqual(self.presses(proxy), [])


if __name__ == "__main__":
    unittest.main()
