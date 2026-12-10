#!/usr/bin/env python3
"""Stand-in for `osascript` running native/browser.js: logs each request to $FAKE_WINDOW_LOG and answers like Safari or
Chrome, whichever the request names.

In Safari the user has window 51 with two tabs, and is viewing the second; in Chrome, window 61 with one tab. A window
ucu makes is 900 in Safari and 901 in Chrome. State between runs is kept in $FAKE_SAFARI_STATE. A URL containing
"no-javascript" fails like the browser with JavaScript from Apple Events turned off, one containing "no-script" is
a page Chrome can only reach by having its tab's address set, by ucu (`typed`) or by its extension (`sent`), and while
$HOME/window-moved exists, ucu's window has left the agent's desktop. $HOME/user-opened-tab makes the user open a tab
in ucu's window, in front of its others, and go to it, and $HOME/user-closed-window makes them close that window, each
once.

In Safari a chat's tabs are in the user's window 51, each with the mark its request gave it, and a request with `own`
finds its tab by that mark, as browser.js does. $HOME/user-opened-tab there puts a tab of the user's in front of
them all, $HOME/user-closed-tab closes the chat's last one, and $HOME/page-left-site takes its mark, as a page does
that goes to another site: with "referrer" in the file it came from the chat's page, which proves the tab, and
otherwise only the agent's word does. With $HOME/no-user-window the user has no Safari window, and with
$HOME/tab-in-front the chat's tab is the one its window shows.

A login page has a user-name field and a password field, unless its address has "step=password" (the name was asked
a page earlier) or "step=user" (the password is asked a page later). The name typed into it is kept in
$HOME/login-name, and what the browser filled is read from $HOME/login-filled, which the stand-in for ucu-window writes:
{"username", "password": true} is a fill the browser made, with "after" one it is still typing until that time, and a
"password" that isn't true is something a key of the user's left in the field, which carries no mark of the browser's.
With $HOME/form-sent the page has gone on by the time its login field is looked for a second time.

$HOME/page-shows holds what a page has become, as JSON with url, title, text and parts: every `read` gives that.
$HOME/page-dialogs holds what a chat's own page raised and answered by itself, as a JSON list. The next step in such
a page (one whose request has `calm`) reports it in its reply, once, as browser.js does.

A step in a page, in a chat's own page or one it shares with the user, says in its reply's `open` what its window
holds after it. $HOME/page-opened holds what opened meanwhile, as browser.js gives it in `opened`: the next such step
reports it, once.
"""
import json
import os
import sys
import time

LOG = os.environ["FAKE_WINDOW_LOG"]
IN_PAGE = ("navigate", "eval", "read", "click", "type", "upload", "wait_for", "fill_login", "type_secret",
           "click_auth_option")
STATE = os.environ["FAKE_SAFARI_STATE"]
USER_WINDOWS = {
    "safari": {"window_id": 51, "visible": True, "current_tab_index": 2, "tabs": [
        {"window_id": 51, "tab_index": 1, "url": "https://example.com/a", "title": "A"},
        {"window_id": 51, "tab_index": 2, "url": "https://example.com/b", "title": "B"}]},
    "chrome": {"window_id": 61, "visible": True, "current_tab_index": 1, "tabs": [
        {"window_id": 61, "tab_index": 1, "url": "https://mail.test", "title": "Mail"}]}}
NEW_WINDOW = {"safari": 900, "chrome": 901}
NO_JAVASCRIPT = {"safari": "You must enable 'Allow JavaScript from Apple Events' in the Develop menu",
                 "chrome": "Executing JavaScript through AppleScript is turned off. To turn it on, from the menu bar, "
                           "go to View > Developer > Allow JavaScript from Apple Events."}


def load():
    return json.load(open(STATE)) if os.path.exists(STATE) else {name: {"windows": [window]}
                                                                  for name, window in USER_WINDOWS.items()}


def happened(event):
    """Whether the test asked for something the user does, which they then do once."""
    flag = os.path.join(os.environ["HOME"], event)
    if not os.path.exists(flag):
        return False
    os.remove(flag)
    return True


def safari_tabs(state):
    return [(window, tab) for window in state["windows"] for tab in window["tabs"]]


def user_acts_in_safari(state):
    """What the user does around a chat's tabs in their own window."""
    if os.path.exists(os.path.join(os.environ["HOME"], "no-user-window")):
        state["windows"] = [window for window in state["windows"] if window["window_id"] != 51]
    marked = [(window, tab) for window, tab in safari_tabs(state) if tab.get("mark")]
    if marked and happened("user-opened-tab"):
        marked[0][0]["tabs"].insert(0, {"url": "https://user.test", "title": "U"})
    if marked and happened("user-closed-tab"):
        marked[-1][0]["tabs"].remove(marked[-1][1])
    flag = os.path.join(os.environ["HOME"], "page-left-site")
    if marked and os.path.exists(flag):
        tab = marked[-1][1]
        tab.update(url="https://other.test/", left=open(flag).read().strip() or "silent")
        del tab["mark"]
        os.remove(flag)


def own_tab(state, own):
    """Find a chat's tab as browser.js does: by its mark, or in its old place once its page left the site."""
    for window, tab in safari_tabs(state):
        if tab.get("mark") == own["mark"]:
            return window, tab
    home = next((window for window in state["windows"] if window["window_id"] == own["window_id"]), None)
    tab = home["tabs"][own["tab_index"] - 1] if home and own["tab_index"] <= len(home["tabs"]) else None
    if not tab or "left" not in tab or len(home["tabs"]) != len(own["known"]):
        raise LostTab("Your tab can't be found: the user may have closed it. `open` the page again.", None)
    if tab["left"] != "referrer" and own.get("claim") != own["tab_index"]:
        raise LostTab(f"Your tab's page went to another site, and nothing proves which tab it is now. Tab "
                      f"{own['tab_index']} is where yours was: if it is your page, pass tab_index {own['tab_index']}.",
                      own["tab_index"])
    tab["mark"] = own["mark"]
    return home, tab


class LostTab(RuntimeError):
    def __init__(self, message, candidate):
        super().__init__(message)
        self.candidate = candidate


def where(window, tab, own):
    return {"mark": tab["mark"], "window_id": window["window_id"], "tab_index": window["tabs"].index(tab) + 1,
            "known": [other["url"] for other in window["tabs"]], "origin": "https://a.test"}


def answer_safari(request, state, reply):
    """Safari's part: a chat's tabs among the user's. Returns None for what the rest answers."""
    op = request["op"]
    user_acts_in_safari(state)
    if op == "list" and "window_id" not in request:
        return [{"window_id": window["window_id"], "visible": window.get("visible", True),
                 "current_tab_index": window["current_tab_index"],
                 "tabs": [{"window_id": window["window_id"], "tab_index": index, "url": tab["url"],
                           "title": tab.get("title", "T"),
                           **({"yours": True, "mark": tab["mark"]} if tab.get("mark") in request.get("marks", []) else {})}
                          for index, tab in enumerate(window["tabs"], 1)]} for window in state["windows"]]
    if op == "open_tab" and "window_id" not in request:
        window = next((window for window in state["windows"] if window["window_id"] == request.get("near")), None) \
            or next((window for window in state["windows"] if window.get("visible", True)), None)
        if window is None:
            window = {"window_id": NEW_WINDOW["safari"], "visible": True, "current_tab_index": 1, "tabs": []}
            state["windows"].append(window)
        tab = {"url": request["url"], "mark": request["mark"]}
        window["tabs"].append(tab)
        reply["own"] = where(window, tab, None)
        hints = {}
        if "sign-in" in request["url"]:
            hints["password"] = True
        if "oauth" in request["url"]:
            hints["oauth"] = ["Google"]
        if "passkey" in request["url"]:
            hints["passkey"] = True
        if "quick-login" in request["url"]:
            hints["quick_login"] = ["Continue as Fernanda"]
        return {"window_id": window["window_id"], "tab_index": len(window["tabs"]), "url": request["url"],
                "title": "T", "loaded": True, **hints}
    if "own" not in request:  # a window of the chat's own, on the agent's desktop: a copy of a page, or one away
        window = next((window for window in state["windows"] if window["window_id"] == request.get("window_id")), None)
        if window and op == "adopt":  # it comes to the user's screen, and its tab carries the chat's mark
            window["visible"] = True
            window["tabs"][0]["mark"] = request["mark"]
            return where(window, window["tabs"][0], None)
        if window and op == "navigate":
            window["tabs"] = [{"url": request["url"]}]
            return {"window_id": window["window_id"], "tab_index": 1, "url": request["url"], "title": "T",
                    "loaded": True}
        if window and op == "locate":
            return {"window_id": window["window_id"], "tab_index": 1, "url": window["tabs"][0]["url"], "title": "T"}
        return None
    window, tab = own_tab(state, request["own"])
    index = window["tabs"].index(tab) + 1
    request.update(window_id=window["window_id"], tab_index=index)
    if op == "close_tab":
        window["tabs"].remove(tab)
        if not window["tabs"]:
            state["windows"].remove(window)
        return {"closed": True}
    if op == "show_tab":  # the window shows the chat's tab from now on
        window["current_tab_index"] = index
    reply["own"] = where(window, tab, request["own"])
    if op == "navigate":
        tab["url"] = request["url"]
        reply["own"] = where(window, tab, request["own"])
        return {"window_id": window["window_id"], "tab_index": index, "url": request["url"], "title": "T",
                "loaded": True}
    if op == "locate":
        front = os.path.exists(os.path.join(os.environ["HOME"], "tab-in-front"))
        extra = {}
        if request.get("auth_hints"):
            if "quick-login" in tab["url"]:
                extra["quick_login"] = ["Continue as Fernanda"]
            if "oauth" in tab["url"]:
                extra["oauth"] = ["Google"]
            if "passkey" in tab["url"]:
                extra["passkey"] = True
        return {"window_id": window["window_id"], "tab_index": index, "url": tab["url"], "title": "T",
                "current": front, "visible": True, "minimized": False,
                "bounds": {"x": 40, "y": 65, "width": 1280, "height": 800}, **extra}
    return None


def user_acts(state, browser):
    own = next((window for window in state["windows"] if window["window_id"] == NEW_WINDOW[browser]), None)
    if own and happened("user-opened-tab"):
        own["tabs"].insert(0, {"url": "https://user.test", "id": 7})
        own["current_tab_index"] = 1
    if own and happened("user-closed-window"):
        state["windows"].remove(own)


def answer(request, state, reply):
    op, browser = request["op"], request["browser"]
    if str(request.get("url")).find("no-javascript") >= 0:
        raise RuntimeError(NO_JAVASCRIPT[browser])
    if browser == "safari":
        answered = answer_safari(request, state, reply)
        if answered is not None:
            return answered
    user_acts(state, browser)
    if op == "list" and "window_id" in request:  # ucu's window as the user has it: Chrome's tabs have ids
        return [{"window_id": window["window_id"], "visible": True, "current_tab_index": window["current_tab_index"],
                 "bounds": {"x": 40, "y": 65, "width": 1280, "height": 800},
                 "tabs": [{"window_id": window["window_id"], "tab_index": index, "url": tab["url"], "title": "T",
                           **({"id": tab["id"]} if browser == "chrome" else {})}
                          for index, tab in enumerate(window["tabs"], 1)]}
                for window in state["windows"] if window["window_id"] == request["window_id"]]
    if op == "list":
        return state["windows"]
    if op == "create_window":
        state["windows"].append({"window_id": NEW_WINDOW[browser], "visible": False, "current_tab_index": 1,
                                 "tabs": []})
        return {"window_id": NEW_WINDOW[browser]}
    set_already = request.get("typed") or request.get("sent")
    if op in ("open_tab", "navigate") and "no-script" in str(request.get("url")) and not set_already:
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        if op == "open_tab":
            window["tabs"].append({"url": "chrome://newtab/", "id": 100 + len(window["tabs"])})
        return {"window_id": request["window_id"], "tab_index": request.get("tab_index", len(window["tabs"])),
                "typed": True}
    if op == "navigate" and set_already:
        return {"window_id": request["window_id"], "tab_index": request["tab_index"], "url": request["url"],
                "title": "T", "loaded": True}
    if op == "open_tab":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        window["tabs"].append({"url": request["url"], "id": 100 + len(window["tabs"])})
        return {"window_id": request["window_id"], "tab_index": len(window["tabs"]), "url": request["url"],
                "title": "T", "loaded": True}
    if op == "close_window":
        state["windows"] = [window for window in state["windows"] if window["window_id"] != request["window_id"]]
    if op == "clear_window" or (op == "close_tab" and request.get("keep_window")):
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        if op == "clear_window" or len(window["tabs"]) == 1:
            window["tabs"] = []
            return {"closed": True, "blank": True}
        window["tabs"].pop(request["tab_index"] - 1)
        return {"closed": True}
    if op == "select_tab":
        return {"changed": False}
    shows = os.path.join(os.environ["HOME"], "page-shows")
    if op == "read" and os.path.exists(shows):  # what the page has become, under the user's hands for one
        page = json.load(open(shows))
        return {"url": page["url"], "title": page["title"],
                "content": page["parts"] if request.get("what") == "interactive" else page["text"]}
    if op == "read" and request.get("what") == "interactive":
        return {"url": "https://a.test/start", "content": [
            {"ref": "c1", "tag": "a", "text": "Docs", "href": "https://a.test/docs"},
            {"ref": "c2", "tag": "input", "type": "file", "text": ""},
            {"ref": "c3", "tag": "a", "text": "Elsewhere", "href": "https://b.test/x"}]}
    if op == "read":
        leak = os.path.join(os.environ["HOME"], "page-text")
        if os.path.exists(leak):
            return {"url": "https://a.test/start", "content": open(leak).read()}
        return {"op": op}
    if op == "locate":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        extra = {}
        if request.get("auth_hints"):
            if "quick-login" in tab["url"]:
                extra["quick_login"] = ["Continue as Fernanda"]
            if "oauth" in tab["url"]:
                extra["oauth"] = ["Google"]
            if "passkey" in tab["url"]:
                extra["passkey"] = True
        return {"window_id": window["window_id"], "tab_index": request["tab_index"], "url": tab["url"], "title": "T",
                "current": True, "visible": True, "minimized": False,
                "bounds": {"x": 40, "y": 65, "width": 1280, "height": 800}, **extra}
    if op == "click_auth_option":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        lbl = f"Continue with {request.get('provider')}" if request.get("method") == "oauth" else (
            "Sign in with Passkey" if request.get("method") == "passkey" else str(request.get("label") or request.get("account")))
        found = {"clicked": lbl, "method": request.get("method"), "host": host}
        if request.get("real"):  # the button is only found: where it is on screen, while the page is in sight
            in_sight = os.path.exists(os.path.join(os.environ["HOME"], "page-in-sight"))
            found["point"] = [640, 480] if in_sight else None
        return found
    if op == "fill_login":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        want = (request.get("expected_domain") or "").lower()
        if want and host != want and not host.endswith("." + want):
            raise RuntimeError(f"Domain mismatch: tab is on {host}, expected {want}")
        filled = [k for k in ("username", "password") if request.get(k)]
        return {"filled": filled, "submitted": bool(request.get("submit", True)), "host": host}
    if op == "type_secret":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        return {"typed": len(request.get("secret") or ""), "host": host}
    if op == "capture_secret":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        src = "clipboard_intercept" if (request.get("click_ref") or request.get("click_selector")) else "code"
        return {"secret": "sk-proj-supersecret987654", "host": host, "source": src}
    if op == "login_frames":  # a page at /framed has its sign-in form in a frame of another host, until it leaves it
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        home, path = os.environ["HOME"], tab["url"].split("?", 1)[0]
        left = os.path.exists(os.path.join(home, "frame-left"))
        there = "/framed" in tab["url"] and os.path.exists(os.path.join(home, "page-in-sight")) and not left
        return {"frames": [{"host": "id." + host, "box": [540, 250, 400, 300]}] if there else [], "host": host,
                "path": path.replace("/framed", "/apps") if left else path}
    if op in ("login_field", "login_state"):
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        home = os.environ["HOME"]
        if "/framed" in tab["url"]:
            raise RuntimeError(f"No visible login fields found on {host}")  # the form is in a frame of another site
        typed, done = os.path.join(home, "login-name"), os.path.join(home, "login-filled")
        has_user, has_password = "step=password" not in tab["url"], "step=user" not in tab["url"]
        filled = json.load(open(done)) if os.path.exists(done) else {}
        kept = tab["url"].split("kept=", 1)[1].split("&", 1)[0] if "kept=" in tab["url"] else ""  # from a page before
        name = filled.get("username") or (open(typed).read() if os.path.exists(typed) else "")
        marked = filled.get("password") is True and time.time() >= filled.get("after", 0)  # the browser is done typing
        if op == "login_field" and os.path.exists(os.path.join(home, "form-sent")) \
                and sum(1 for line in open(LOG) if '"op": "login_field"' in line) > 1:
            raise RuntimeError(f"No visible login fields found on {host}")  # a key of the user's sent the form
        if op == "login_field":
            before = name
            emptied = bool(request.get("reset")) and has_password and bool(filled.get("password"))
            if emptied:  # what was in the password field before the browser was asked isn't the browser's
                os.remove(done)
                filled, name = {}, open(typed).read() if os.path.exists(typed) else ""
            if has_user and isinstance(request.get("username"), str) and request["username"] != name:
                for path in (typed, done):
                    if os.path.exists(path):
                        os.remove(path)
                if request["username"]:
                    open(typed, "w").write(request["username"])
                name, filled = request["username"], {}
            in_sight = os.path.exists(os.path.join(home, "page-in-sight"))
            if os.path.exists(os.path.join(home, "name-field-lists-nothing")) and has_user and has_password:
                has_user_pressed = request.get("prefer") != "password"
            else:
                has_user_pressed = has_user
            return {"field": "username" if has_user_pressed else "password", "has_username": has_user,
                    "has_password": has_password, "username": name if has_user else kept,
                    "username_before": before if has_user else kept,
                    "username_kept": bool(kept) and not has_user,
                    "password_filled": bool(filled.get("password")) and has_password, "password_emptied": emptied,
                    "host": host, "point": [640, 300] if in_sight else None}
        out = {"host": host, "has_username": has_user, "has_password": has_password,
               "username": name if has_user else kept, "password_filled": bool(filled.get("password")) and has_password,
               "password_autofilled": marked and has_password,
               "username_autofilled": bool(filled.get("username")) and has_user and marked}
        if isinstance(request.get("expect"), str):
            shown = name if has_user else kept
            out["matches"] = shown.casefold() == request["expect"].casefold() if shown else None
            if out["matches"] is False and request.get("clear"):
                for path in (typed, done):
                    if os.path.exists(path):
                        os.remove(path)
                out["cleared"] = True
        if request.get("clear") and out["password_filled"] and not out["password_autofilled"] and not out.get("cleared"):
            os.remove(done)  # a password without the browser's mark is taken out
            out["cleared"] = "password"
        if request.get("submit") and out.get("matches") is not False and filled and not out.get("cleared") \
                and (out["password_autofilled"] or not has_password):
            out["submitted"] = True
            if not has_password:
                out["needs_next_step"] = True
        return out
    if op == "watch_login_autofill":
        window = next(window for window in state["windows"] if window["window_id"] == request["window_id"])
        tab = window["tabs"][request["tab_index"] - 1]
        host = tab["url"].split("://", 1)[-1].split("/", 1)[0].lower()
        return {"captured": True, "username": "icloud@apple.test", "password": "apple-passwords-touchid-secret", "host": host}
    if op == "upload":
        return {"uploaded": [file["name"] for file in request["files"]], "into": "input"}
    if op in ("click", "type"):  # the page says where that was on screen while it is in sight
        in_sight = os.path.exists(os.path.join(os.environ["HOME"], "page-in-sight"))
        return {"op": op, "point": [640, 480] if in_sight else None}
    if op == "eval" and request.get("script") == "return 'text'":
        return "text"
    if op == "wait_for":  # a page that isn't in sight stands still, so what it waits for never comes
        return {"found": not os.path.exists(os.path.join(os.environ["HOME"], "page-asleep"))}
    if op == "restore_users_window":  # whether the user had a window of their own in the Dock
        return {"restored": os.path.exists(os.path.join(os.environ["HOME"], "users-window-docked"))}
    if op == "hide_window" and os.path.exists(os.path.join(os.environ["HOME"], "window-moved")):
        return {"hidden": False, "moved": True}
    return {"op": op}


def main():
    via_stdin = sys.argv[-1] == "stdin"
    request = json.loads(sys.stdin.read() if via_stdin else sys.argv[-1])
    with open(LOG, "a") as handle:
        handle.write(json.dumps({"at": time.time(), "osascript": request, "via_stdin": via_stdin}) + "\n")
    if request.get("op") == "wait_for" and os.path.exists(os.path.join(os.environ["HOME"], "slow-step")):
        time.sleep(3)  # a long step of the agent's, during which the user may ask for what it has out of sight
    state = load()
    reply = {"ok": True}
    if request.get("vigil") and os.path.exists(os.path.join(os.environ["HOME"], "page-asleep")):
        reply["asleep"] = True
    try:
        reply["result"] = answer(request, state[request["browser"]], reply)
    except LostTab as error:
        reply = {"ok": False, "error": str(error), "lost": {"candidate": error.candidate}}
    except RuntimeError as error:
        reply = {"ok": False, "error": str(error)}
    json.dump(state, open(STATE, "w"))
    opened = os.path.join(os.environ["HOME"], "page-opened")
    if reply.get("ok") and request.get("op") in IN_PAGE and (request.get("calm") or request.get("plain")):
        reply["open"] = {"window_id": request.get("window_id"), "tab_index": request.get("tab_index"), "tabs": ["kept"]}
        if os.path.exists(opened):
            reply["opened"] = json.load(open(opened))
            os.remove(opened)
    raised = os.path.join(os.environ["HOME"], "page-dialogs")
    if reply.get("ok") and request.get("calm") and request.get("op") != "close_tab" and os.path.exists(raised):
        reply["dialogs"] = json.load(open(raised))
        os.remove(raised)
    print(json.dumps(reply))


if __name__ == "__main__":
    main()
