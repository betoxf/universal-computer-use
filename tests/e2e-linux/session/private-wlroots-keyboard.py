#!/usr/bin/env python3
"""Holds one virtual keyboard on the wlroots compositor named by WAYLAND_DISPLAY.

A session with no input device gives no window keyboard focus, so no frame is ever active. The
private wlroots shell starts this script to stand in for the keyboard a real desktop always has.
It speaks the Wayland wire format directly, binds wl_seat and zwp_virtual_keyboard_manager_v1,
uploads a keymap, prints "ready" and then holds the device until it is killed.
"""
import array
import os
import socket
import struct
import sys
import time

KEYMAP = b'xkb_keymap {\n xkb_keycodes { include "evdev+aliases(qwerty)" };\n xkb_types { include "complete" };\n xkb_compat { include "complete" };\n xkb_symbols { include "pc+us" };\n};\n\0'
DISPLAY, REGISTRY, CALLBACK, SEAT, MANAGER, KEYBOARD = 1, 2, 3, 4, 5, 6


def pad(data: bytes) -> bytes:
    return data + b"\0" * (-len(data) % 4)


def string(text: str) -> bytes:
    raw = text.encode() + b"\0"
    return struct.pack("<I", len(raw)) + pad(raw)


def message(obj: int, opcode: int, body: bytes = b"") -> bytes:
    return struct.pack("<II", obj, ((8 + len(body)) << 16) | opcode) + body


def read_exact(sock: socket.socket, size: int) -> bytes:
    data = b""
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise SystemExit("the compositor closed the connection")
        data += chunk
    return data


def events(sock: socket.socket, until_callback: int):
    globals_ = {}
    while True:
        obj, word = struct.unpack("<II", read_exact(sock, 8))
        size, opcode = word >> 16, word & 0xFFFF
        body = read_exact(sock, size - 8)
        if obj == REGISTRY and opcode == 0:
            name, length = struct.unpack_from("<II", body)
            interface = body[8 : 8 + length - 1].decode()
            version = struct.unpack_from("<I", body, 8 + (length + 3) // 4 * 4)[0]
            globals_[interface] = (name, version)
        elif obj == until_callback and opcode == 0:
            return globals_


def main() -> None:
    path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"])
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(path)
    sock.sendall(message(DISPLAY, 1, struct.pack("<I", REGISTRY)))
    sock.sendall(message(DISPLAY, 0, struct.pack("<I", CALLBACK)))
    advertised = events(sock, CALLBACK)
    for needed in ("wl_seat", "zwp_virtual_keyboard_manager_v1"):
        if needed not in advertised:
            raise SystemExit(f"the compositor does not advertise {needed}")

    def bind(interface: str, new_id: int) -> bytes:
        name, version = advertised[interface]
        return message(REGISTRY, 0, struct.pack("<I", name) + string(interface) + struct.pack("<II", min(version, 1), new_id))

    sock.sendall(bind("wl_seat", SEAT) + bind("zwp_virtual_keyboard_manager_v1", MANAGER))
    sock.sendall(message(MANAGER, 0, struct.pack("<II", SEAT, KEYBOARD)))
    fd = os.memfd_create("keymap")
    os.write(fd, KEYMAP)
    keymap = message(KEYBOARD, 0, struct.pack("<II", 1, len(KEYMAP)))
    sock.sendmsg([keymap], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))])
    sock.sendall(message(DISPLAY, 0, struct.pack("<I", 7)))
    print("ready", flush=True)
    while True:
        time.sleep(3600)


if __name__ == "__main__":
    sys.exit(main())
