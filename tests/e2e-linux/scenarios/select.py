from oracle import atspi_raw, gsettings
from runner.helper import changed, command, managed, one, ref, require, root
from runner.legs import implementation
from runner.verdict import LegContext

HOLD_S = 0.3


def held(read, initial):
    moved = atspi_raw.poll(lambda: read() != initial, HOLD_S)
    require(not moved, f"the refused select changed the setting to {read()!r}")


def select_contract(ctx, *, absent=False):
    schema, key = "org.gnome.desktop.session", "idle-delay"
    initial = gsettings.get(ctx.tier, schema, key)
    with managed(ctx, "Settings", ("power",)) as app:
        tree = root(ctx, app)
        combos = tree.find(role=11)
        candidates = [node for node in combos if "Screen Blank" in node.name]
        require(len(candidates) == 1, "Screen Blank combo missing or ambiguous")
        combo = candidates[0]
        target = ref(ctx, app, role="combobox", name=combo.name)
        ctx.before("gsettings", initial)
        try:
            wanted = "absent-option" if absent else "Never"
            if ctx.mode == "headless":
                response = command(ctx, ["select", target, wanted], app, code="POLICY_DENIED")
                require(response.error["details"]["kind"] == "pointer_required", response.raw)
                require(response.error["disposition"]["delivery"] == "not_delivered", response.raw)
                held(lambda: gsettings.get(ctx.tier, schema, key), initial)
                ctx.after("gsettings", gsettings.get(ctx.tier, schema, key))
            elif absent:
                response = command(ctx, ["select", target, wanted], app, code="ELEMENT_NOT_FOUND")
                require(response.error["disposition"]["delivery"] == "not_delivered", response.raw)
                held(lambda: gsettings.get(ctx.tier, schema, key), initial)
                ctx.after("gsettings", gsettings.get(ctx.tier, schema, key))
            else:
                response = command(ctx, ["select", target, wanted], app)
                require(response.data["disposition"]["delivery"] == "delivered_verified", response.raw)
                changed(lambda: gsettings.get(ctx.tier, schema, key), "uint32 0", floor=0.3)
                ctx.after("gsettings", gsettings.get(ctx.tier, schema, key))
        finally:
            if gsettings.get(ctx.tier, schema, key) != initial:
                gsettings.set(ctx.tier, schema, key, initial)
            require(gsettings.get(ctx.tier, schema, key) == initial)
            ctx.restored("gsettings", gsettings.get(ctx.tier, schema, key))


@implementation("select.screen_blank_value")
def screen_blank_value(ctx: LegContext) -> None:
    select_contract(ctx)


@implementation("select.refusal_without_semantic_route")
def refusal_without_semantic_route(ctx: LegContext) -> None:
    select_contract(ctx, absent=True)
