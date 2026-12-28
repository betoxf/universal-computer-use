#!/usr/bin/env python3
"""Stand-in for agent-desktop in tests: logs its arguments and answers like the real one, without touching any app.

The window has a display and two buttons. Each step changes the display, so a look after it finds a change, except
`focus`, which changes nothing. Pressing cmd+k fails as in a hidden app, which has no focused field. No element expands,
and none takes a double click except where it is on screen. An app called "Slow" takes a while, "Many" has two windows,
"Twins" two buttons called Add, "Long" 400 more buttons, "Processes" a list with one of its 900 rows, and "Broken"
answers with a snapshot ucu can't read. "Rebuilt" has a button called Fresh that is a new element at every read, and
the one from the first read is gone. "Stale" has a button called Old at its first read only. "Ghost" has an image
called Shown that is in every read and that the engine never finds. "Closing" loses its second window at the first
step. After two clicks every
window has a button called Later. Google Chrome has two windows with the same title: the user's, and one where ucu puts
the agent's on the fake desktop. For an app whose name starts with "Dated" it is an engine from before a click
could name its window, and "Dated Twin" has two windows at one place. While $HOME/list-gone exists, a click in a
browser's list of saved accounts (a window from w-950 on) finds the list gone, once.
"""
import json
import os
import sys
import time
from pathlib import Path

LOG = Path(os.environ["FAKE_ENGINE_LOG"])
COUNT = LOG.with_name("clicks")
NOT_SENT = {"delivery": "not_delivered", "retry": "safe"}


def log(entry):
    with LOG.open("a") as handle:
        handle.write(json.dumps({"at": time.time(), **entry}) + "\n")


def reply(data=None, error=None):
    print(json.dumps({"ok": error is None, "data": data, "error": error, "version": "2.5"}))


def clicks():
    return int(COUNT.read_text()) if COUNT.exists() else 0


def snapshot(app):
    box = {"x": 100.0, "y": 200.0, "width": 40.0, "height": 20.0}
    extra = []
    if app == "Twins":
        extra = [{"role": "button", "name": "Add", "ref_id": "@s1:e3", "available_actions": ["Click"]}]
    if app == "Long":
        extra = [{"role": "button", "name": f"Item {at}", "ref_id": f"@s1:e{at}"} for at in range(10, 410)]
    if app == "Processes":
        extra = [{"role": "outline", "ref_id": "@s1:e50", "children_count": 900, "children": [
            {"role": "treeitem", "name": "launchd", "ref_id": "@s1:e51"}]}]
    if app == "Rebuilt":  # its window is new at every read, and what the first read saw is gone
        reads = LOG.with_name("rebuilt")
        reads.write_text(str(int(reads.read_text()) + 1 if reads.exists() else 1))
        extra = [{"role": "button", "name": "Fresh", "ref_id": f"@s1:e{70 + int(reads.read_text())}"}]
    if app == "Stale":
        reads = LOG.with_name("stale")
        extra = [] if reads.exists() else [{"role": "button", "name": "Old", "ref_id": "@s1:e99"}]
        reads.touch()
    if app == "Ghost":  # a list that makes its items anew whenever it is asked: the engine never finds the one read
        extra = [{"role": "image", "name": "Shown", "ref_id": "@s1:e88", "bounds": {**box, "y": 300.0}}]
    if app == "SecretApp":
        extra = [
            {"role": "textfield", "name": "API Token", "value": "tok-native-99887766", "ref_id": "@s1:e30"},
            {"role": "textfield", "name": "Password", "value": "", "ref_id": "@s1:e31"},
        ]
    if clicks() >= 2:  # something that only shows after two clicks
        extra.append({"role": "button", "name": "Later", "ref_id": "@s1:e5", "available_actions": ["Click"]})
    return {"app": app, "window": {"title": app, "id": "w-1"}, "tree": {
        "role": "window", "name": app, "bounds": {"x": 100.0, "y": 200.0, "width": 300.0, "height": 400.0}, "children": [
            {"role": "group", "children": [
                {"role": "statictext", "name": str(clicks()), "description": "Display"},
                {"role": "button", "name": "Add", "ref_id": "@s1:e1", "bounds": box, "available_actions": ["Click"]},
                {"role": "textfield", "name": "Note", "value": "hi", "ref_id": "@s1:e2",
                 "available_actions": ["SetValue", "SetFocus"], "states": ["focused"]}, *extra]}]}}


def full_left(app):
    """Whether ucu-window took the app's window out of full screen on another Space, which AX lists only then."""
    return (Path(os.environ["HOME"]) / f"full-left-{app}").exists()


def main():
    arguments = sys.argv[1:]
    stdin_text = sys.stdin.read() if "--stdin" in arguments or arguments[:2] == ["batch", "-"] else None
    entry = {"args": arguments, "session": os.environ.get("AGENT_DESKTOP_SESSION")}
    if stdin_text is not None:
        entry["stdin"] = stdin_text
    log(entry)
    command = arguments[0]
    response = LOG.with_name("next-batch")
    if command == "batch" and response.exists():
        reply(json.loads(response.read_text()))
        response.unlink()
        return
    if command == "batch":
        entries = json.loads(stdin_text)  # fail the test if a batch went through argv
    if command == "session":
        reply({"activation": {"environment": "AGENT_DESKTOP_SESSION", "value": "run-1"}})
    elif command in ("set-value", "type") and "--stdin" in arguments:
        reply({"delivered": True})
    elif command == "snapshot":
        app = arguments[arguments.index("--app") + 1]
        if "--window-id" not in arguments and app == "Many":
            reply(error={"code": "AMBIGUOUS_TARGET", "message": "Several windows match"})
        elif app == "Broken":
            reply("not a snapshot")
        elif app == "Nowhere":
            reply(error={"code": "APP_NOT_FOUND", "message": "No running application matches 'Nowhere'",
                         "suggestion": "Run 'list-apps' to see running applications, or launch the app first."})
        elif app.startswith("Full") and not full_left(app) and "--window-id" not in arguments:
            reply(error={"code": "WINDOW_NOT_FOUND",
                         "message": f"Application '{app}' is running but has no matching window",
                         "suggestion": "Wait for the app to present a window, or run 'list-windows --app'."})
        elif app == "Closing" and clicks():
            reply(error={"code": "WINDOW_NOT_FOUND", "message": "No window with id w-2",
                         "suggestion": "Run 'list-windows' to see available window IDs."})
        else:
            reply(snapshot(app))
    elif command == "list-windows" and arguments[arguments.index("--app") + 1] == "Google Chrome":
        reply([{"id": "w-5", "title": "Mail - Google Chrome",
                "bounds": {"x": 0, "y": 33, "width": 1512, "height": 859}},
               {"id": "w-6", "title": "Mail - Google Chrome",
                "bounds": {"x": -1900, "y": -1160, "width": 1280, "height": 900}}])
    elif command == "list-windows" and arguments[arguments.index("--app") + 1] == "Moved":
        # read at 100,200, and the user has moved it since
        reply([{"id": "w-1", "title": "Moved", "bounds": {"x": 500.0, "y": 600.0, "width": 300.0, "height": 400.0}}])
    elif command == "list-windows" and arguments[arguments.index("--app") + 1] == "Dated Twin":
        place = {"x": 100.0, "y": 200.0, "width": 300.0, "height": 400.0}
        reply([{"id": "w-1", "title": "One", "bounds": place}, {"id": "w-2", "title": "Two", "bounds": place}])
    elif command == "list-windows" and arguments[arguments.index("--app") + 1].startswith("Full"):
        app = arguments[arguments.index("--app") + 1]  # in full screen on another Space until ucu-window moved it
        reply([{"id": "w-7", "title": app}] if full_left(app) else [])
    elif command == "list-windows":  # the real engine's data is the list itself
        reply([{"id": "w-1", "title": "One"}, {"id": "w-2", "title": "Two"}])
    elif command == "wait":
        kind = arguments[arguments.index("--surface") + 1]
        if kind in ("popover", "alert"):
            reply(error={"code": "TIMEOUT", "disposition": NOT_SENT,
                         "details": {"predicate": "surface", "surface": kind,
                                     "last_observed": [], "unread": kind == "alert"}})
        else:
            reply({"found": True, "surface": {"type": "sheet" if kind == "any" or "Other surface" in arguments else kind}})
    elif command == "batch" and any(str(entry["args"].get("app", "")).startswith("Dated")
                                    and "window_id" in entry["args"] for entry in entries):
        reply(error={"code": "INVALID_ARGS", "disposition": NOT_SENT,
                     "suggestion": "Use the same argument names as the matching CLI command",
                     "message": "Batch entry 0 ('mouse-click') failed validation: Invalid batch args for "
                                "'mouse-click': unknown field `window_id`, expected one of `xy`, `button`, `count`, "
                                "`modifiers`, `app`"})
    elif command == "batch":
        results = []
        gone = Path(os.environ["HOME"]) / "list-gone"  # a list of saved accounts the browser took down just now
        for entry in entries:
            if gone.exists() and str(entry["args"].get("window_id", "")).startswith("w-95"):
                gone.unlink()
                results.append({"ok": False, "command": entry["command"],
                                "error": {"code": "ELEMENT_NOT_FOUND", "message": "No window with that id",
                                          "disposition": NOT_SENT}})
                break
            if str(entry["args"].get("ref_id", "")).endswith(("e99", "e88")):
                results.append({"ok": False, "command": entry["command"],
                                "error": {"code": "STALE_REF", "message": "That ref is stale", "disposition": NOT_SENT}})
                break
            if entry["args"].get("ref_id") == "@s1:e71":  # as the real engine says it of an element that is gone
                results.append({"ok": False, "command": entry["command"], "error": {
                    "code": "APP_UNRESPONSIVE", "message": "Accessibility surface read failed for AXRole",
                    "suggestion": "Retry after the application finishes updating its accessibility surfaces",
                    "details": {"ax_error": -25202}, "disposition": NOT_SENT}})
                break
            if entry["command"] in ("expand", "double-click"):
                reason = {"expand": "Expand is not available",
                          "double-click": "semantic gesture is unavailable and physical fallback is denied"}
                results.append({"ok": False, "command": entry["command"], "error": {
                    "code": "ACTION_NOT_SUPPORTED", "message": "Target is not actionable: supported_action",
                    "disposition": NOT_SENT,
                    "suggestion": "Target an element that advertises the action (check available_actions in a "
                                  "fresh snapshot).",
                    "details": {"checks": [{"check": "enabled", "status": "pass"}, {
                        "check": "supported_action", "status": "fail", "reason": reason[entry["command"]]}]}}})
                break
            if entry["command"] == "focus":
                results.append({"ok": True, "command": "focus", "data": {}})
                continue
            if entry["command"] == "press" and entry["args"].get("combo") == "cmd+k":  # like a hidden app
                results.append({"ok": False, "command": "press", "error": {
                    "code": "ACTION_FAILED", "message": "Application has no verified focused element"}})
                break
            COUNT.write_text(str(clicks() + 1))
            results.append({"ok": True, "command": entry["command"], "data": {}})
        reply({"results": results})
    else:
        reply(error={"code": "INVALID_ARGS", "message": f"unknown {command}"})


if __name__ == "__main__":
    main()
