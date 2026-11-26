#!/usr/bin/env python3
"""A stand-in for /usr/bin/security -i, which ucu-island runs to read and write its vault key in the Keychain.

FAKE_KEYCHAIN names a folder: `key` in it is the stored key, `mode` can hold "read-fails" to make every read fail the
way a keychain that can't be opened does, and each command is appended to `log` without its values. The exit codes are
the real tool's.
"""
import os
import sys
from pathlib import Path

NOT_FOUND, DUPLICATE, AUTH_FAILED = 44, 45, 51


def main():
    home = Path(os.environ["FAKE_KEYCHAIN"])
    words = sys.stdin.readline().split()
    with (home / "log").open("a") as log:
        log.write(" ".join(words[:1] + [word for word in words[1:] if word.startswith("-")]) + "\n")
    key = home / "key"
    read_fails = (home / "mode").exists() and (home / "mode").read_text().strip() == "read-fails"
    if not words:
        return 1
    if words[0] == "find-generic-password":
        if read_fails:
            return AUTH_FAILED
        if not key.exists():
            return NOT_FOUND
        print(key.read_text())
        return 0
    if words[0] == "add-generic-password":
        if key.exists() and "-U" not in words:
            return DUPLICATE
        key.write_text(words[words.index("-w") + 1])
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(main())
