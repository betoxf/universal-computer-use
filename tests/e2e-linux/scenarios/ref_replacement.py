"""A ref whose element was destroyed and made again re-identifies by its capture proof."""

import json

from runner import apps
from runner.helper import changed, command, managed, nodes, require, root
from runner.legs import implementation
from runner.verdict import LegContext

APP = "Replace GTK4"
PUSH_BUTTON = 43
HOLD_S = 0.3
REPLACED_DELIVERY = "delivered_unverified"


def clicks(path):
    if not path.exists():
        return []
    return [json.loads(line)["widget"] for line in path.read_text().splitlines() if line.strip()]


def buttons(tree):
    return sorted(node.name for node in tree.walk() if node.role == PUSH_BUTTON)


def send(ctx, name):
    path = ctx.tier.runtime_dir / "replace-gtk4.cmd"
    path.write_text(name + "\n")
    require(apps.raw.poll(lambda: not path.exists(), 3), f"the app never read {name}")


def refs_named(ctx, app, name):
    data = command(ctx, ["find", "--exact", "--limit", "0", "--role", "button", "--name", name], app).data
    return sorted({item["ref_id"] for item in nodes(data) if isinstance(item.get("ref_id"), str)})


def resolution(data):
    for item in nodes(data):
        if "ref_resolution" in item:
            return item["ref_resolution"]
    return None


@implementation("ref_replacement.gtk4_recreated_button_and_twin")
def recreated_button_and_twin(ctx: LegContext) -> None:
    log = ctx.tier.runtime_dir / "replace-gtk4.log"
    cmd = ctx.tier.runtime_dir / "replace-gtk4.cmd"
    cmd.unlink(missing_ok=True)
    with managed(ctx, APP, (str(log), str(cmd))) as app:
        tree = root(ctx, app)
        expected = ["Gamma", "Twin", "Twin"]
        ctx.before("atspi.buttons", buttons(tree))
        ctx.before("applog.clicks", clicks(log))
        require(buttons(tree) == expected, f"unexpected buttons {buttons(tree)}")
        unique = refs_named(ctx, app, "Gamma")
        twins = refs_named(ctx, app, "Twin")
        require(len(unique) == 1 and len(twins) == 2, f"refs {unique} {twins}")
        try:
            send(ctx, "destroy_unique")
            changed(lambda: buttons(tree), ["Twin", "Twin"])
            gone = command(ctx, ["click", unique[0]], app, code="STALE_REF")
            require(gone.error["disposition"]["delivery"] == "not_delivered", gone.raw)
            require(not apps.raw.poll(lambda: clicks(log), HOLD_S), f"a destroyed button was clicked: {clicks(log)}")
            send(ctx, "make_unique")
            changed(lambda: buttons(tree), expected)
            response = command(ctx, ["click", unique[0]], app)
            landing = resolution(response.data)
            require(landing and landing.get("landed_on") == "replacement", f"no replacement report: {response.raw}")
            require(response.data["disposition"]["delivery"] == REPLACED_DELIVERY, response.raw)
            changed(lambda: clicks(log), ["Gamma#4"])
            send(ctx, "delete_twin")
            changed(lambda: buttons(tree), ["Gamma", "Twin"])
            answers = [ctx.product(["click", twin]) for twin in twins]
            landed = [answer for answer in answers if answer.ok]
            refused = [answer for answer in answers if not answer.ok]
            require(len(landed) == 1 and len(refused) == 1, f"twin answers {[a.raw for a in answers]}")
            code = (refused[0].error or {}).get("code")
            require(code in ("STALE_REF", "AMBIGUOUS_TARGET"), f"twin ref refused as {code}")
            require(refused[0].error["disposition"]["delivery"] == "not_delivered", refused[0].raw)
            require(clicks(log) == ["Gamma#4", "Twin#3"], f"twin clicks {clicks(log)}")
        finally:
            ctx.after("atspi.buttons", buttons(tree))
            ctx.after("applog.clicks", clicks(log))
            send(ctx, "make_unique")
            send(ctx, "make_twin")
            changed(lambda: buttons(tree), expected)
            log.unlink(missing_ok=True)
            ctx.restored("atspi.buttons", buttons(tree))
            ctx.restored("applog.clicks", clicks(log))
