from __future__ import annotations

import os
import signal
from pathlib import Path

from oracle import atspi_raw, clipboard as oracle_clipboard, wlroots
from runner.helper import changed, command, managed, one, ref, remove, require, root
from runner.legs import implementation
from runner.report import LegSkipped
from runner.verdict import LegContext

EXTRA_ORIGIN = (-1920, 0)
EXTRA_SCALE = 1.5


def listed(reply) -> list[dict]:
    data = reply.data
    return data.get("displays", []) if isinstance(data, dict) else list(data or [])


@implementation("wayland_wlr.list_displays_match_outputs")
def list_displays_match_outputs(ctx: LegContext) -> None:
    before = wlroots.outputs(ctx.tier)
    ctx.before("wlroots.outputs", before)
    created = None
    try:
        wlroots.command(ctx.tier, "create_output")
        known = {row["name"] for row in before}
        added = [row["name"] for row in wlroots.outputs(ctx.tier) if row["name"] not in known]
        require(len(added) == 1, f"create_output added {added}")
        created = added[0]
        wlroots.command(ctx.tier, f"output {created} pos {EXTRA_ORIGIN[0]} {EXTRA_ORIGIN[1]} scale {EXTRA_SCALE}")
        expected = wlroots.outputs(ctx.tier)
        ctx.after("wlroots.outputs", expected)
        reply = ctx.product(["list-displays"], headed=False)
        require(reply.ok, f"list-displays: {reply.raw}")
        reported = {item["id"]: item for item in listed(reply)}
        require(set(reported) == {row["name"] for row in expected},
                f"list-displays names {sorted(reported)}; the compositor has {[r['name'] for r in expected]}")
        for row in expected:
            item = reported[row["name"]]
            bounds = item["bounds"]
            got = (bounds["x"], bounds["y"], bounds["width"], bounds["height"], item["scale"])
            want = (row["x"], row["y"], row["width"], row["height"], row["scale"])
            require(all(abs(a - b) < 1e-6 for a, b in zip(got, want)),
                    f"{row['name']}: list-displays {got}; the compositor {want}")
        require(sum(1 for item in reported.values() if item["is_primary"]) == 1, "exactly one primary display")
    finally:
        if created is not None:
            wlroots.command(ctx.tier, f"output {created} unplug")
    ctx.restored("wlroots.outputs", wlroots.outputs(ctx.tier))


OWNER_NAME = "agent-desktop-linux-clipboard-owner"
DATA_CONTROL = "ext_data_control_manager_v1"
TEXT = "text/plain;charset=utf-8"


def owner_pids(ctx: LegContext) -> list[int]:
    socket = ctx.tier.wayland_display or ""
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            exe = (entry / "cmdline").read_bytes().split(b"\0")[0].decode(errors="replace")
            env = (entry / "environ").read_bytes().split(b"\0")
        except OSError:
            continue
        if exe.endswith(OWNER_NAME) and any(
            item.startswith(b"WAYLAND_DISPLAY=") and item.split(b"=", 1)[1].decode().endswith(socket)
            for item in env
        ):
            found.append(int(entry.name))
    return found


@implementation("wayland_wlr.clipboard_owner_lifetime")
def clipboard_owner_lifetime(ctx: LegContext) -> None:
    if not wlroots.advertises(ctx.tier, DATA_CONTROL):
        raise LegSkipped(
            f"the compositor advertises no {DATA_CONTROL}, so the clipboard goes through wl-copy "
            "and there is no detached owner to kill"
        )
    read = lambda: oracle_clipboard.foreign_get(ctx.tier, TEXT)
    ctx.before("clipboard.selection", read())
    try:
        reply = ctx.product(["clipboard-set", "outlives the setter"])
        require(reply.ok, f"clipboard-set: {reply.raw}")
        got = changed(read, b"outlives the setter")
        require(got == b"outlives the setter")
        owners = owner_pids(ctx)
        require(len(owners) == 1, f"expected one detached owner, found {owners}")
        os.kill(owners[0], signal.SIGKILL)
        gone = changed(read, None)
        reply = ctx.product(["clipboard-get"])
        require(reply.ok, f"clipboard-get: {reply.raw}")
        require(reply.data.get("found") is False, f"a crashed owner left content: {reply.data}")
        ctx.after("clipboard.selection", gone)
    finally:
        ctx.product(["clipboard-clear"])
    ctx.restored("clipboard.selection", changed(read, None))


def entry_text(ctx, app) -> str:
    return one(root(ctx, app), name="zoo-entry").text() or ""


def refused(envelope, code: str) -> dict:
    require(not envelope.ok, f"{envelope.argv} unexpectedly succeeded: {envelope.raw}")
    error = envelope.error or {}
    require(error.get("code") == code, f"{envelope.argv} answered {error.get('code')!r}: {envelope.raw}")
    require((error.get("disposition") or {}).get("delivery") == "not_delivered",
            f"{envelope.argv} did not report not_delivered: {envelope.raw}")
    return error


def read_log(ctx) -> str:
    log = ctx.tier.runtime_dir / "zoo-gtk3.log"
    return log.read_text() if log.exists() else ""


def activations(ctx) -> int:
    return read_log(ctx).count('"activate"')


@implementation("wayland_wlr.press_reaches_the_focused_window")
def press_reaches_the_focused_window(ctx: LegContext) -> None:
    with managed(ctx, "Zoo GTK3") as app:
        ctx.before("atspi.entry", entry_text(ctx, app))
        target = ref(ctx, app, name="zoo-entry")
        command(ctx, ["focus", target], app, headed=True)
        command(ctx, ["press", "x"], app, headed=True)
        require(atspi_raw.poll(lambda: entry_text(ctx, app) == "x", 3, floor_s=0.3),
                f"the key never reached the focused entry: {entry_text(ctx, app)!r}")
        ctx.after("atspi.entry", entry_text(ctx, app))
        command(ctx, ["press", "ctrl+a"], app, headed=True)
        command(ctx, ["press", "backspace"], app, headed=True)
        require(atspi_raw.poll(lambda: entry_text(ctx, app) == "", 3, floor_s=0.3),
                "ctrl+a then backspace did not clear the entry, so the modifier did not arrive")
        ctx.restored("atspi.entry", entry_text(ctx, app))


@implementation("wayland_wlr.press_into_an_unfocused_window_is_refused")
def press_into_an_unfocused_window_is_refused(ctx: LegContext) -> None:
    with managed(ctx, "Zoo GTK3") as first, managed(ctx, "Zoo GTK4"):
        ctx.before("atspi.entry", entry_text(ctx, first))
        envelope = command(ctx, ["press", "x"], first, headed=True,
                           code=("ACTION_NOT_SUPPORTED", "ACTION_FAILED"))
        error = refused(envelope, (envelope.error or {}).get("code"))
        require((error.get("details") or {}).get("cause") == "wayland_session",
                f"the refusal does not name the Wayland session: {envelope.raw}")
        ctx.after("atspi.entry", entry_text(ctx, first))
        require(entry_text(ctx, first) == "", "a refused press still typed")
        ctx.restored("atspi.entry", entry_text(ctx, first))


@implementation("wayland_wlr.mouse_click_xy_lands_once")
def mouse_click_xy_lands_once(ctx: LegContext) -> None:
    log = ctx.tier.runtime_dir / "zoo-gtk3.log"
    remove(log)
    try:
        with managed(ctx, "Zoo GTK3") as app:
            ctx.before("applog", activations(ctx))
            button = one(root(ctx, app), name="zoo-button")
            x, y, width, height = button.extents(window_coords=True)
            origin = wlroots.focused_window(ctx.tier)
            point = f"{origin['x'] + x + width // 2},{origin['y'] + y + height // 2}"
            command(ctx, ["mouse-click", f"--xy={point}"], headed=True)
            require(atspi_raw.poll(lambda: activations(ctx) == 1, 3, floor_s=0.3),
                    f"the click at {point} did not land exactly once: {activations(ctx)}")
            ctx.after("applog", activations(ctx))
    finally:
        ctx.restored("applog", 0)
        remove(log)


@implementation("wayland_wlr.ref_click_is_refused_for_a_native_surface")
def ref_click_is_refused_for_a_native_surface(ctx: LegContext) -> None:
    log = ctx.tier.runtime_dir / "zoo-gtk3.log"
    remove(log)
    try:
        with managed(ctx, "Zoo GTK3") as app:
            ctx.before("applog", activations(ctx))
            target = ref(ctx, app, role="button", name="zoo-button")
            envelope = command(ctx, ["click", target], app, headed=True, code="ACTION_NOT_SUPPORTED")
            error = refused(envelope, "ACTION_NOT_SUPPORTED")
            require((error.get("details") or {}).get("reason") == "display_mapping",
                    f"the refusal is not the display mapping: {envelope.raw}")
            require("private session" in (error.get("suggestion") or ""),
                    f"the suggestion does not name a private session: {envelope.raw}")
            ctx.after("applog", activations(ctx))
            require(activations(ctx) == 0, "a refused ref click still reached the application")
    finally:
        ctx.restored("applog", 0)
        remove(log)


@implementation("wayland_wlr.ref_drag_is_refused_for_a_native_surface")
def ref_drag_is_refused_for_a_native_surface(ctx: LegContext) -> None:
    log = ctx.tier.runtime_dir / "zoo-gtk3.log"
    remove(log)
    try:
        with managed(ctx, "Zoo GTK3") as app:
            ctx.before("applog", activations(ctx))
            first = ref(ctx, app, role="button", name="zoo-button")
            second = ref(ctx, app, name="zoo-entry")
            envelope = command(ctx, ["drag", "--from", first, "--to", second], app, headed=True,
                               code=("ACTION_NOT_SUPPORTED", "ACTION_FAILED"))
            error = refused(envelope, (envelope.error or {}).get("code"))
            require((error.get("details") or {}).get("reason") == "display_mapping",
                    f"the drag refusal is not the display mapping: {envelope.raw}")
            ctx.after("applog", activations(ctx))
            require(activations(ctx) == 0, "a refused ref drag still reached the application")
            origin = wlroots.focused_window(ctx.tier)
            point = lambda dx: f"{origin['x'] + dx},{origin['y'] + 40}"
            moved = command(ctx, ["drag", f"--from-xy={point(20)}", f"--to-xy={point(120)}"], headed=True)
            require(moved.ok, f"a drag between screen points is refused: {moved.raw}")
    finally:
        ctx.restored("applog", 0)
        remove(log)
