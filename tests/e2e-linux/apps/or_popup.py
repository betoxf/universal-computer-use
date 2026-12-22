from __future__ import annotations

import sys


def main(argv: list[str]) -> int:
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk
    if len(argv) != 5:
        raise ValueError("expected title, x, y, width, height")
    title = argv[0]
    x, y, width, height = (int(value) for value in argv[1:])
    window = Gtk.Window(type=Gtk.WindowType.POPUP)
    window.set_title(title)
    window.set_default_size(width, height)
    window.move(x, y)
    window.set_keep_above(True)
    window.add(Gtk.Label(label=title))
    window.show_all()
    Gtk.main()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
