from __future__ import annotations

import json
import subprocess
from pathlib import Path

from oracle.gsettings import tool
from runner.session import Tier


def _control(tier: Tier) -> str:
    found = sorted(tier.runtime_dir.glob("sway-ipc.*"))
    if len(found) != 1:
        raise RuntimeError(f"expected one compositor control socket in {tier.runtime_dir}: {found}")
    return str(found[0])


def command(tier: Tier, text: str) -> None:
    tool(tier, ["swaymsg", "-s", _control(tier), "--", *text.split()])


def outputs(tier: Tier) -> list[dict]:
    raw = tool(tier, ["swaymsg", "-s", _control(tier), "-t", "get_outputs", "-r"])
    rows = []
    for item in json.loads(raw):
        rect = item["rect"]
        rows.append({
            "name": item["name"],
            "x": rect["x"],
            "y": rect["y"],
            "width": rect["width"],
            "height": rect["height"],
            "scale": item["scale"],
            "transform": item["transform"],
        })
    return sorted(rows, key=lambda row: row["name"])


def advertises(tier: Tier, interface: str) -> bool:
    """Whether the compositor's registry lists the global."""
    return f"interface: '{interface}'" in tool(tier, ["wayland-info"])


def focused_window(tier: Tier) -> dict:
    """The focused toplevel's content origin on the layout and its app id."""
    raw = tool(tier, ["swaymsg", "-s", _control(tier), "-t", "get_tree", "-r"])
    found: list[dict] = []

    def walk(node: dict) -> None:
        if node.get("focused") and node.get("pid"):
            found.append(node)
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            walk(child)

    walk(json.loads(raw))
    if len(found) != 1:
        raise RuntimeError(f"expected one focused toplevel, found {len(found)}")
    node = found[0]
    inner = node["window_rect"]
    return {
        "x": node["rect"]["x"] + inner["x"],
        "y": node["rect"]["y"] + inner["y"],
        "pid": node["pid"],
    }


def focus(tier: Tier) -> dict:
    tree = json.loads(tool(tier, ["swaymsg", "-s", _control(tier), "-t", "get_tree", "-r"]))
    workspaces = json.loads(tool(tier, ["swaymsg", "-s", _control(tier), "-t", "get_workspaces", "-r"]))
    nodes = [tree]
    focused = None
    while nodes:
        node = nodes.pop()
        if node.get("focused") and node.get("type") == "con":
            focused = node.get("id")
        nodes.extend(node.get("nodes", []) + node.get("floating_nodes", []))
    return {"window": focused, "workspace": next((item["name"] for item in workspaces if item["focused"]), None)}


def watch(tier: Tier, path: Path) -> subprocess.Popen:
    """Logs every window, workspace, input, binding and tick event the host compositor emits."""
    stream = path.open("wb")
    child = subprocess.Popen(
        ["swaymsg", "-s", _control(tier), "-t", "subscribe", "-m", '["window","workspace","input","binding","tick"]'],
        env=dict(tier.env), stdout=stream, stderr=subprocess.STDOUT, start_new_session=True,
    )
    stream.close()
    return child


def events(path: Path) -> int:
    return sum(1 for line in path.read_text(errors="replace").splitlines() if line.strip()) if path.exists() else 0


def windows(tier: Tier) -> int:
    tree = json.loads(tool(tier, ["swaymsg", "-s", _control(tier), "-t", "get_tree", "-r"]))
    nodes, count = [tree], 0
    while nodes:
        node = nodes.pop()
        count += node.get("type") == "con"
        nodes.extend(node.get("nodes", []) + node.get("floating_nodes", []))
    return count
