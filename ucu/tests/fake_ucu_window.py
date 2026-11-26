#!/usr/bin/env python3
"""Stand-in for `ucu-window watch` in tests: logs what it gets and answers like the real one.

Every command and its exit are appended as JSON to $FAKE_WINDOW_LOG, with the time. An app counts as closed if its name
starts with "Closed", as windowless if it starts with "Empty", and as denied if it is in the request's `deny`. "Safari"
and "Google Chrome" are active, as if the user were in them. On `rest` it exits, unless it opened an app. An app with
"Stuck" in its name can't move to the agent's desktop. An app comes to the front for an agent's steps unless its name
starts with "Busy" (the user is working), "Front" (it is in front already) or "Left" (the user leaves it meanwhile).
In an app whose name starts with "Typing" the user is typing whenever it is asked, and one whose name starts with
"Covered" has another window over every place in its own. "Interrupted" means the user moved the pointer.
Asked whether a click at a place reaches the window a step is for, it says yes unless another window is over it. Over
every place in an app whose name starts with "Dialog" is a window of another app, above the usual level. For an app
with "Silent" in its name it is a helper from before it could say: it names the window on top at the usual level.
An app whose name starts with "Under" has a sheet over its window, which can't be the app's main window. One whose
name starts with "Elsewhere" comes to the front with the user in another of its windows.
In an app whose name starts with "Keys" the user presses a key once its first step is made. While $HOME/user-typing
exists, the user is typing and doesn't pause.
A passkey sheet on a window out of sight goes as $HOME/touch says: "busy" (the user never pauses), "old" (a helper
from before it could hold one, which says nothing), "left" (an earlier call's sheet is still open), "none" (the press
opens nothing), "interrupted" (the user got in before the first press, and the second opens it), "typing" (the sheet
opens while the user types, and the finger is read once they pause), "waiting" (the user types on for a while before
the press can be made), "timeout" (nobody touches) or "refused" (the sheet
closes without taking a touch). Otherwise the sheet opens, the finger is read, and it closes.
A browser's list of saved accounts is what $HOME/saved-accounts says: {"accounts": [[name, site], ...], "suggested":
how many of them show under an empty field (all, when left out), "rest": "stuck" when the row that shows the rest
opens nothing, "words": "unknown" when the helper can't tell where the row under the accounts leads}. Its rows are in
Spanish, as a list is in the user's language. With a name in the login field, which
the stand-in for browser.js keeps in $HOME/login-name, it holds the accounts whose names begin with it. Without the
file the browser lists nothing. Once the server says which row it presses, the sheet names that account, and when it
closes the account is filled, which $HOME/login-filled says. $HOME/touch changes that too: "list-interrupted" (the
user gets in while the first list is up), "wrong" or "password" (the first sheet is another account's, or asks for
the Mac's password, and is cancelled), "misfilled" (another account is filled), "untouched" (it is filled with no
touch asked for), "refused" and "timeout" as above, "left" (an earlier call's sheet is cancelled first), "stray" (the
sheet is cancelled and a key of the user's is in the password field) and "slow" (the browser is still typing the
password for a moment after the sheet has closed).
Each line added to $FAKE_WINDOW_REPORTS goes out as a report. Run without `watch`, it logs its arguments like the
other commands.
"""
import json
import os
import sys
import threading
import time

LOG = os.environ["FAKE_WINDOW_LOG"]
REPORTS = os.environ["FAKE_WINDOW_REPORTS"]
OPEN_DELAY = 0.2  # opening an app takes a while, and the engine must not get the call before it is done
parked = set()
lent = []  # the app that is in front for an agent's steps
fronts = []  # each time the server asked who is in front since an app was lent
opened = set()  # apps it opened, which keep it running after `rest`
watched = []  # each time the server waited at a passkey sheet
begun = []  # each time the server asked for the front to press in a window out of sight
picked = []  # the account whose row the server said it presses
listed = []  # each time the server read the rows of a list of saved accounts
asked_fields = []  # each time the server asked for the fields of a page
ALL_PASSWORDS, REST_OF_SITE = "Otras contraseñas…", "Otras contraseñas de este sitio web…"
writing = threading.Lock()


def send(message):
    with writing:
        sys.stdout.write(json.dumps(message) + "\n")
        sys.stdout.flush()


def relay_reports():
    with open(REPORTS) as handle:
        while True:
            line = handle.readline()
            if line:
                if "quit" in json.loads(line):  # the helper stops, as when it crashes
                    os._exit(0)
                try:
                    send(json.loads(line))
                except OSError:  # the proxy went away
                    os._exit(0)
            else:
                time.sleep(0.02)


def touch_plan():
    said = os.path.join(os.environ["HOME"], "touch")
    return open(said).read().strip() if os.path.exists(said) else ""


def saved_accounts():
    said = os.path.join(os.environ["HOME"], "saved-accounts")
    return json.load(open(said)) if os.path.exists(said) else None


def account_rows(saved, grown):
    """The list as the browser shows it: the accounts, a line, and the row that leads on."""
    said = os.path.join(os.environ["HOME"], "login-name")
    name = open(said).read() if os.path.exists(said) else ""
    accounts = saved["accounts"]
    if grown:
        shown, leads_on = accounts, ALL_PASSWORDS
    elif name:
        shown, leads_on = [found for found in accounts if found[0].casefold().startswith(name.casefold())], ALL_PASSWORDS
    else:
        count = saved.get("suggested", len(accounts))
        shown, leads_on = accounts[:count], REST_OF_SITE if count < len(accounts) else ALL_PASSWORDS
    # An account of three parts has the browser's own words under its name, and their kind: a passkey or a
    # password "for this website", which is how a page that takes a passkey lists them.
    rows = [{"texts": list(found[:2]), "at": [700, 340 + 42 * index], "selected": index == 0,
             **({"kind": found[2], "here": True} if len(found) > 2 else {})}
            for index, found in enumerate(shown)]
    bottom = 340 + 42 * len(shown)
    leads = {} if saved.get("words") == "unknown" else {"to": "rest" if leads_on == REST_OF_SITE else "all"}
    device = [{"texts": ["Passkey from Nearby Device…"], "at": [700, bottom + 42], "selected": False, "to": "device"}] \
        if saved.get("device") else []
    return rows + [{"texts": [], "at": [700, bottom], "selected": False},
                   {"texts": [leads_on], "at": [700, bottom + 20], "selected": False, **leads}] + device


def frame_fields():
    """The fields of a form in a frame, as the browser's own tree has them: $HOME/frame-fields, or one name field."""
    home = os.environ["HOME"]
    if os.path.exists(os.path.join(home, "frame-left")):
        return []
    said = os.path.join(home, "frame-fields")
    if os.path.exists(said):
        return json.load(open(said))
    return [{"at": [640, 300], "secure": False, "holds": False, "dom": "account", "focused": False}]


def frame_ends():
    """What a sign-in in a frame comes to once its sheet took the touch, as $HOME/frame-outcome says: the page
    leaves its form, its fields are filled (at once, or the password a moment after the name), or nothing happens. None where the form is in no frame."""
    home = os.environ["HOME"]
    said = os.path.join(home, "frame-outcome")
    if not os.path.exists(said):
        return None
    outcome = open(said).read().strip()
    if outcome == "left":
        open(os.path.join(home, "frame-left"), "w").close()
    elif outcome in ("filled", "typing"):
        def write(done):
            fields = [{**found, "holds": found.get("holds") or done or not found.get("secure")} for found in frame_fields()]
            with open(os.path.join(home, "frame-fields"), "w") as handle:
                json.dump(fields, handle)
        write(outcome == "filled")  # "typing": the name is there at once, the password a moment later
        if outcome == "typing":
            threading.Timer(0.8, write, [True]).start()
    return outcome


def fill_login(name, **how):
    with open(os.path.join(os.environ["HOME"], "login-filled"), "w") as handle:
        json.dump({"username": name, "password": True, **how}, handle)


def watch_account_sheet(command):
    """The sheet a browser asks for the touch in before it fills the account whose row was pressed."""
    plan, name = touch_plan(), picked[-1]
    watched.append(command)
    answer = {"id": command["id"], "sheet": True, "cancelled": False, "escaped": False, "done": False, "interrupted": 0}
    if plan in ("wrong", "password") and len(watched) == 1:
        send({"event": "touch", "sheet": True, "armed": True, "text": "AutoFill for “someone else”"})
        send({"event": "touch", "sheet": False, "state": plan})
        return send({**answer, "state": plan, "escaped": True})
    if plan == "untouched":
        fill_login(name)
        return send({**answer, "state": "none", "sheet": False})
    send({"event": "touch", "sheet": True, "armed": True, "text": f"AutoFill for “{name}” Touch ID to AutoFill."})
    time.sleep(0.2)
    state = "timeout" if plan == "timeout" else "closed"
    if plan == "stray":  # the sheet is cancelled, and a key of the user's is in the password field
        fill_login("", password="k")
    elif plan == "slow":  # the browser is still typing the password when the sheet has closed
        fill_login(name, after=time.time() + 0.7)
    elif state == "closed" and plan != "refused" and frame_ends() is None:
        fill_login("someone@else.test" if plan == "misfilled" else name)
    send({**answer, "state": state, "escaped": state == "timeout"})
    send({"event": "touch", "sheet": False, "state": state})


def answer(command):
    if "open" in command or "openFile" in command:
        name = command.get("open") or command["openFile"]
        if name in command["deny"]:
            state = "denied"
        elif name in ("File Browser", "com.example.file-browser"):
            state = "viewer"
        elif "openFile" in command:
            if name.startswith("Rejected"):
                state = "unsupported"
            elif name.startswith("Denied Alias"):
                state = "denied"
            elif name.startswith("Unavailable"):
                state = "no desktop"
            elif name.startswith("Taken"):
                state = "shared"
            elif name.startswith("Unconfirmed"):
                state = "unconfirmed"
            elif name in parked and name in opened:
                state = "sent"
            elif name.startswith("Closed") and name not in opened:
                opened.add(name)
                parked.add(name)
                state = "openedFile"
            else:
                state = "shared"
        elif command.get("existingOnly"):
            state = "unknown" if name.startswith("Closed") and name not in opened else "running"
        elif (command.get("desktopFirst") and name.startswith(("Closed", "Empty")) and name not in opened
              and os.path.exists(os.path.join(os.environ["HOME"], "no-desktop"))):
            state = "no desktop"
        elif name.startswith("Closed") and name not in opened:  # once open, it is running
            time.sleep(OPEN_DELAY)
            opened.add(name)
            state = "opened"
        elif name.startswith("Empty"):
            state = "reopened"
        else:
            state = "running"
        send({"id": command["id"], "state": state, "active": name in ("Safari", "Google Chrome"),
              "otherFullScreen": name == "Listed Remote" and name not in parked})
    elif os.path.exists(os.path.join(os.environ["HOME"], "no-input-state")) and ("quiet" in command or "atWork" in command):
        send({"id": command["id"]})
    elif "show" in command and "id" in command:
        send({"id": command["id"]})
    elif "park" in command and "id" in command and command.get("onlyFullScreen"):
        full = [name for name in command["park"] if name.startswith("Full") or name == "Listed Remote" and name not in parked]
        if not full:
            send({"id": command["id"], "state": "none"})
        elif any("Stuck" in name for name in full):
            send({"id": command["id"], "state": "no desktop"})
        elif "Listed Remote" in full and command.get("target") != "One":
            send({"id": command["id"], "state": "ambiguous"})
        elif "Full Changing" in full:
            send({"id": command["id"], "state": "unconfirmed"})
        else:
            for name in full:
                open(os.path.join(os.environ["HOME"], f"full-left-{name}"), "w").close()
            parked.update(full)
            send({"id": command["id"], "state": "parked", "moved": True})
    elif "park" in command and "id" in command:
        if "Active App" in command["park"]:
            return send({"id": command["id"], "state": "active"})
        if "Foreign Window" in command["park"]:
            return send({"id": command["id"], "state": "shared"})
        stuck = any("Stuck" in name for name in command["park"])
        fresh = not set(command["park"]) <= parked
        parked.update(command["park"])
        send({"id": command["id"], "state": "no desktop" if stuck else "parked", "moved": fresh})
    elif "situation" in command:  # where the user is: what a test wrote in ~/user.json, or nothing known
        if os.path.exists(os.path.join(os.environ["HOME"], "old-helper")):
            return  # one built before this question existed says nothing
        said = os.path.join(os.environ["HOME"], "user.json")
        known = json.load(open(said)) if os.path.exists(said) else {}
        if "detail" not in command:  # the line and the windows elsewhere go with a list only
            known = {key: value for key, value in known.items() if key not in ("line", "elsewhere")}
        send({"id": command["id"], "fileRouting": not os.path.exists(os.path.join(os.environ["HOME"], "old-files")),
              "isolation": not os.path.exists(os.path.join(os.environ["HOME"], "old-windows")),
              **known})
    elif "gesture" in command:
        send({"id": command["id"], "sent": command["window"] == 1 and command["gesture"] != "Lost Window"})
    elif "borrow" in command:
        name = command["borrow"]
        state = "busy" if name.startswith("Busy") else "front" if name.startswith("Front") else "borrowed"
        if name.startswith("Own"):  # a browser with the user's windows and the chat's own
            state = "own"
        if state not in ("busy", "own"):
            lent.append(name)
            fronts.clear()
        send({"id": command["id"], "state": state, "front": "Mail"})
    elif "giveBack" in command and "id" in command:
        took = bool(lent) and lent[-1].startswith("Took")  # the user clicked a window of it during the steps
        send({"id": command["id"], "state": "returned" if lent else "none", "taken": took})
        lent.clear()
    elif "front" in command:  # an app called "Left…" is one the user leaves while the agent works in it
        name = lent[-1] if lent else ""
        reaches = {}
        if "at" in command and "for" in command:  # the place, and the window the step is for
            reaches = {"reaches": not name.startswith(("Covered", "Dialog"))}  # unless another window is there
            if "Silent" in name:
                reaches = {"top": command["for"]}
        fronts.append(command)  # a click at a place asks twice: for the step, then for the place
        send({"id": command["id"], "front": "Mail" if name.startswith("Left") else name,
              "typed": name.startswith("Keys") and len(fronts) > 2, "held": name != "No Loan",
              "interrupted": name.startswith("Interrupted") and len(fronts) > 1, **reaches})
    elif "fields" in command:
        if touch_plan() == "old":  # a helper from before it could read a page's fields says nothing
            return
        asked_fields.append(command)
        send({"id": command["id"], "fields": frame_fields(), "page": True})
    elif "choices" in command:
        if touch_plan() == "old":  # a helper from before it could read such a list says nothing
            return
        saved = saved_accounts()
        if not begun or saved is None:  # nothing is asked of a window yet, or the browser lists nothing
            return send({"id": command["id"], "state": "none"})
        nothing = os.path.join(os.environ["HOME"], "name-field-lists-nothing")
        if os.path.exists(nothing) and len(begun) == 1:  # no list under the name field: the next press is elsewhere
            return send({"id": command["id"], "state": "none"})
        listed.append(command)
        if touch_plan() == "list-interrupted" and len(listed) == 1:
            return send({"id": command["id"], "state": "interrupted"})
        grown = "unlike" in command
        rows = account_rows(saved, grown and saved.get("rest") != "stuck")
        reads = str(len(rows))
        send({"id": command["id"], "state": "list", "window": 950 + len(begun), "rows": rows, "reads": reads,
              **({"same": True} if grown and saved.get("rest") == "stuck" else {})})
    elif "touchPick" in command:
        picked.append(command["touchPick"])
    elif "touch" in command:
        plan = touch_plan()
        begun.append(command)
        if plan == "old":
            return
        if plan == "busy":
            return send({"id": command["id"], "state": "busy", "front": "Mail"})
        if plan == "left" and command.get("list"):  # an earlier call's sheet: cancelled, and the next try is free
            os.remove(os.path.join(os.environ["HOME"], "touch"))
            return send({"id": command["id"], "state": "left", "cancelled": True})
        if plan == "left":
            return send({"id": command["id"], "state": "sheet"})
        if plan == "waiting" and len(begun) == 1:  # they were typing: the notch asks them to pause, and then they do
            send({"event": "touch", "waiting": True})
            time.sleep(0.3)
        send({"id": command["id"], "state": "armed"})
        send({"event": "touch", "armed": True})
    elif "dialog" in command:  # $HOME/dialog-up holds what a dialog over the chat's window says, until it is pressed
        old = os.path.exists(os.path.join(os.environ["HOME"], "old-dialog-helper"))  # one that never answers there
        if command.get("window") == 51 and (old or not command.get("inSight")):  # the user's Safari window
            return send({"id": command["id"], "dialog": None, "state": "inSight"})
        said = os.path.join(os.environ["HOME"], "dialog-up")
        found = json.load(open(said)) if os.path.exists(said) else None
        reply = {"id": command["id"], "dialog": found, "inSight": command.get("window") == 51}
        if found and "press" in command:
            reply["pressed"] = command["press"] in found["buttons"]
            if reply["pressed"]:
                os.remove(said)
        send(reply)
    elif "touchWatch" in command and picked:
        watch_account_sheet(command)
    elif "touchWatch" in command:
        plan = touch_plan()
        watched.append(command)
        if plan == "none" or (plan == "interrupted" and len(watched) == 1):
            send({"event": "touch", "armed": False})
            return send({"id": command["id"], "state": "none", "sheet": False, "interrupted": int(plan != "none")})
        send({"event": "touch", "sheet": True, "armed": plan != "typing", "text": "Sign in with your passkey?"})
        if plan == "typing":
            time.sleep(0.3)
            send({"event": "touch", "armed": True})
        time.sleep(0.3)
        state = "timeout" if plan == "timeout" else "closed"
        if state == "closed" and plan != "refused":
            send({"event": "touch", "done": True})  # the sheet has the touch, and stays a moment more
            time.sleep(0.1)
        send({"id": command["id"], "state": state, "done": state == "closed" and plan != "refused", "sheet": True, "cancelled": plan == "timeout", "interrupted": 0})
        send({"event": "touch", "sheet": False, "state": state})
    elif "quiet" in command:
        send({"id": command["id"], "quiet": not os.path.exists(os.path.join(os.environ["HOME"], "user-typing"))})
    elif "atWork" in command:
        if "backgroundWindow" in command and (command["atWork"] == "Foreign Window"
                or command["atWork"] == "Shared App" and command.get("appWide")):
            return send({"id": command["id"], "wrongWindow": True})
        send({"id": command["id"], "atWork": command["atWork"].startswith("Typing"),
              "interrupted": command["atWork"] == "Distracting App"})
    elif "desktop" in command:
        if os.path.exists(os.path.join(os.environ["HOME"], "no-desktop")):
            return send({"id": command["id"], "bounds": None})
        moved = os.path.exists(os.path.join(os.environ["HOME"], "desktop-moved"))  # another chat's desktop left
        send({"id": command["id"], "bounds": [-3840 if moved else -1920, -2400 if moved else -1200, 1920, 1200]})


def log(entry):
    with open(LOG, "a") as handle:
        handle.write(json.dumps({"at": time.time(), **entry}) + "\n")


def main():
    if sys.argv[1:] == ["permissions"]:  # every server reads them once as it starts: this one can't say, as an older
        sys.exit(0)                      # helper can't, and the read is kept out of what the tests count
    if sys.argv[1:] != ["watch"]:
        log({"args": sys.argv[1:]})
        if sys.argv[1:] == ["list", "Listed"]:  # as the real one lists an app's windows
            print('Listed (com.example.listed, pid 1)\n[0] "One \\"quoted\\" 1,2 3x4" main 10,40 300x200\n'
                  '[1] "Two" minimized 20,50 300x200\n[2] "Three" dialog fullscreen -1900,-1100 400x300\n'
                  '[3] "Four" 9000,9000 200x100')
            sys.exit(0)
        if sys.argv[1] == "focus" and sys.argv[2].startswith(("Under", "Elsewhere")):
            token = "under=sheet" if sys.argv[2].startswith("Under") else "user=elsewhere"
            print(f'"{sys.argv[3]}" main=false fullscreen=false frame=10,20 300x200 {token}')
            sys.exit(0 if "--activate" in sys.argv else 4)  # brought to the user, it is in front of them all the same
        print(f"args: {' '.join(sys.argv[1:])}")
        sys.exit(2 if "Missing" in sys.argv else 0)
    threading.Thread(target=relay_reports, daemon=True).start()
    for line in sys.stdin:
        command = json.loads(line)
        log(command)
        answer(command)
        if "rest" in command and not opened:
            break
    log({"exited": True})


if __name__ == "__main__":
    # However it ends, even with the proxy gone and stdout broken, it skips Python's shutdown: that flushes stdout
    # while the report thread may be writing, and aborts, which macOS reports as a Python crash.
    code = 0
    try:
        main()
    except SystemExit as error:
        code = error.code if isinstance(error.code, int) else 0
    except BaseException:
        code = 1
    finally:
        try:
            with writing:
                sys.stdout.flush()
        except BaseException:
            pass
        os._exit(code)
