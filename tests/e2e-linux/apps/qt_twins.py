from __future__ import annotations

import json
import sys
import time
from pathlib import Path

TITLE = "Twin window"


def main(argv: list[str]) -> int:
    from PyQt6.QtCore import QTimer
    from PyQt6.QtWidgets import QApplication, QMainWindow, QPushButton, QVBoxLayout, QWidget
    if len(argv) != 1:
        raise ValueError("expected the activation log path")
    log = Path(argv[0])
    app = QApplication([sys.argv[0]])

    def record(event):
        with log.open("a") as stream:
            stream.write(json.dumps({"event": event, "at": time.monotonic()}) + "\n")
            stream.flush()

    def twin(side, x, y):
        window = QMainWindow()
        window.setWindowTitle(TITLE)
        container = QWidget()
        layout = QVBoxLayout()
        container.setLayout(layout)
        button = QPushButton("Press me")
        button.clicked.connect(lambda: record("click-" + side))
        layout.addWidget(button)
        window.setCentralWidget(container)
        window.resize(400, 200)
        window.move(x, y)
        window.show()
        return window

    first = twin("a", 20, 20)
    second = twin("b", 460, 260)
    hide = log.with_suffix(".hide-b")
    timer = QTimer(second)

    def control():
        if hide.exists():
            hide.rename(log.with_suffix(".hide-b-consumed"))
            second.hide()
            record("hidden-b")

    timer.timeout.connect(control)
    timer.start(20)
    record("started")
    return app.exec() + (0 if first else 1)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
