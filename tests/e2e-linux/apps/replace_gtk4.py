"""GTK4 window whose unique button and twin buttons are destroyed and made again on command."""

import json
import os
import sys
import time
from pathlib import Path

os.environ["GTK_USE_PORTAL"] = "0"
import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk


def main(argv):
    if len(argv) != 2:
        raise ValueError("expected the JSON-lines log path and the command file path")
    log, commands = Path(argv[0]), Path(argv[1])
    GLib.set_prgname("replace_gtk4.py")
    GLib.set_application_name("Replace GTK4")
    Gtk.init()
    loop = GLib.MainLoop()
    window = Gtk.Window(title="Replace GTK4")
    window.set_default_size(400, 300)
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3)
    window.set_child(box)
    generation = {"count": 0}
    held = {"unique": None, "twins": []}

    def record(name):
        with log.open("a") as stream:
            stream.write(json.dumps(dict(widget=name, event="click", at=time.monotonic())) + "\n")

    def make(label):
        generation["count"] += 1
        name = f"{label}#{generation['count']}"
        button = Gtk.Button(label=label)
        button.connect("clicked", lambda *_: record(name))
        return button

    def put_unique():
        held["unique"] = make("Gamma")
        box.append(held["unique"])

    def put_twin():
        twin = make("Twin")
        held["twins"].append(twin)
        box.append(twin)

    put_unique()
    put_twin()
    put_twin()

    def run(command):
        if command == "destroy_unique" and held["unique"] is not None:
            box.remove(held["unique"])
            held["unique"] = None
        elif command == "make_unique" and held["unique"] is None:
            put_unique()
        elif command == "delete_twin" and held["twins"]:
            box.remove(held["twins"].pop(0))
        elif command == "make_twin" and len(held["twins"]) < 2:
            put_twin()

    def poll():
        if commands.exists():
            text = commands.read_text()
            commands.unlink()
            for line in text.split():
                run(line)
        return True

    GLib.timeout_add(30, poll)
    window.connect("close-request", lambda *_: loop.quit() or False)
    window.present()
    loop.run()


if __name__ == "__main__":
    main(sys.argv[1:])
