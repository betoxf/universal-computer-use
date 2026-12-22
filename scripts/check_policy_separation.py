"""Policy-lane separation for macOS input synthesis.

Every production function that synthesizes CoreGraphics input must be classified
in LANES as one of:

- headed: it gates on a headed effect before it posts.
- background: it posts to one process without taking focus or moving the pointer.
- branch: it has an explicit is_headed() branch and calls the lane helpers.
- chain: it builds chain rungs; the rung labels carry the lane.
- exempt: a reviewed structural exception, with a reason.

The checker also rejects a physical ChainRung with no effect unless its label is
listed as a background rung, and rejects headed or focus-fallback policy
construction outside the policy boundary. It self-tests by planting one
violation per rule in a scratch tree, the same way check_architecture.py does.

Usage: check_policy_separation.py <repo-root> [--skip-self-test]
"""
import os
import re
import shutil
import sys
import tempfile

MACOS = "crates/macos/src"
STRICT = False
TEST_FILE = re.compile(r"(^|/)tests/|_tests\.rs$|test_support")
CFG_TEST = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*\{")

SINKS = re.compile(
    r"(?<![A-Za-z0-9_])(?:synthesize_key|synthesize_text|synthesize_mouse|"
    r"synthesize_mouse_after|synthesize_drag|synthesize_scroll_at|post_to_pid|post_unicode_chunk)"
    r"(?![A-Za-z0-9_])"
    r"|CGEvent\s*::"
    r"|\.post\s*\("
)
GLOBAL_POST = re.compile(
    r"\.post\s*\(\s*CGEventTapLocation|synthesize_mouse|synthesize_drag|"
    r"synthesize_scroll_at|synthesize_key\s*\([^;]*?\bNone\b"
)
BACKGROUND_HELPERS = re.compile(
    r"(?:background_keyboard::(?:type_text|press)\b|cell_editor::(?:write|replace)\b|"
    r"press_for_app_background\(|cell_write_rung\(|cell_editor_rung\()"
)
HEADED_GATES = (
    "is_headed()",
    "Effect::FocusSteal",
    "Effect::CursorMove",
    "ensure_headed_click_policy",
    "ensure_keyboard_policy",
    "allow_cursor_move",
    "allow_focus_steal",
)
BACKGROUND_FORBIDDEN = (
    "is_headed()",
    "Effect::FocusSteal",
    "Effect::CursorMove",
    "ensure_headed_click_policy",
    "ensure_keyboard_policy",
    "verify_app_focused",
    "focus_app(",
    "headed_focus",
)
PID_TARGET = re.compile(
    r"(?:synthesize_key\s*\([^;]*?\bSome\s*\(|"
    r"synthesize_text\s*\([^;]*?\bpid\b|post_to_pid\s*\()"
)

# (relative path, function name) -> (lane, reason)
LANES = {
    ("crates/macos/src/actions/adapter.rs", "execute_global_action"): (
        "headed",
        "a global key post takes key focus",
    ),
    ("crates/macos/src/actions/physical_click.rs", "click_via_bounds"): (
        "headed",
        "a pointer click takes focus and moves the cursor",
    ),
    ("crates/macos/src/actions/physical_keyboard.rs", "press_sequence"): (
        "headed",
        "foreground keyboard input takes focus",
    ),
    ("crates/macos/src/actions/physical_keyboard.rs", "type_text"): (
        "headed",
        "foreground keyboard input takes focus",
    ),
    ("crates/macos/src/actions/scroll.rs", "physical_wheel"): (
        "headed",
        "a physical wheel scroll moves the cursor",
    ),
    ("crates/macos/src/notifications/actions.rs", "hover_over"): (
        "headed",
        "revealing a notification control moves the cursor",
    ),
    ("crates/macos/src/actions/background_keyboard.rs", "type_text"): (
        "background",
        "PID-targeted text goes to the current focus holder",
    ),
    ("crates/macos/src/actions/background_keyboard.rs", "press"): (
        "background",
        "PID-targeted key goes to the current focus holder",
    ),
    ("crates/macos/src/actions/window_click.rs", "deliver"): (
        "background",
        "a window-stamped click goes to the window's process only; it never moves the pointer, raises the window or takes focus",
    ),
    ("crates/macos/src/actions/cell_editor.rs", "replace"): (
        "background",
        "the cell editor is the focus holder; posting does not take focus",
    ),
    ("crates/macos/src/actions/cell_editor.rs", "commit"): (
        "background",
        "the commit key goes to the focused cell editor",
    ),
    ("crates/macos/src/actions/type_text.rs", "execute_type"): (
        "branch",
        "headed typing and the focused-cell background path are separate arms",
    ),
    ("crates/macos/src/actions/echo_typing.rs", "send"): (
        "branch",
        "each chunk re-checks the headed or the focused contract before it posts",
    ),
    ("crates/macos/src/actions/type_text.rs", "send_without_echo"): (
        "branch",
        "the echo fallback picks the headed or the focused sender",
    ),
    ("crates/macos/src/system/key_dispatch.rs", "press_for_app"): (
        "dispatcher",
        "selects the focus-authorized or the background path",
    ),
    ("crates/macos/src/system/key_dispatch.rs", "press_for_app_focus"): (
        "headed",
        "a focus-authorized key post may activate the target",
    ),
    ("crates/macos/src/system/key_dispatch.rs", "press_for_app_background"): (
        "background",
        "a strict-headless key post goes to the focused element only",
    ),
    ("crates/macos/src/notifications/nc_session.rs", "close_nc"): (
        "exempt",
        "reachable only from a session NcSession::open created under the headed policy",
    ),
}
for _name in ("cell_rungs", "cell_write_rung", "cell_editor_rung"):
    LANES[("crates/macos/src/actions/chain/chain_defs.rs", _name)] = (
        "chain",
        "the rung label carries the lane",
    )

BACKGROUND_RUNG_LABELS = {"CellEditorWrite", "PIDTargetedReplaceText"}
BACKGROUND_RUNG_CALLS = {"cell_editor::REPLACE_LABEL"}
POLICY_BOUNDARY = {
    "crates/core/src/actions/interaction_policy.rs",
    "crates/core/src/actions/action_request.rs",
    "crates/core/src/context/mod.rs",
    "crates/ffi/src/actions/execute.rs",
    "crates/ffi/src/types/policy_kind.rs",
    "crates/ffi/src/windows/op.rs",
    "crates/linux/src/system/shell/open.rs",
    "src/main.rs",
    "src/dispatch/app_window.rs",
}


def mask(src):
    """Blank comments and string contents, keeping braces and newlines."""
    out = []
    i, n = 0, len(src)
    while i < n:
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            out.append("".join(ch if ch == "\n" else " " for ch in src[i:j]))
            i = j
        elif src[i] == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            out.append('"' + " " * max(0, j - i - 1) + '"')
            i = min(j + 1, n)
        else:
            out.append(src[i])
            i += 1
    return "".join(out)


def balanced(code, start):
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack = [pairs[code[start]]]
    j = start + 1
    while j < len(code) and stack:
        if code[j] in pairs:
            stack.append(pairs[code[j]])
        elif code[j] == stack[-1]:
            stack.pop()
        j += 1
    return j


def production(code):
    out, i = [], 0
    for m in CFG_TEST.finditer(code):
        if m.start() < i:
            continue
        out.append(code[i:m.start()])
        i = balanced(code, m.end() - 1)
    out.append(code[i:])
    return "".join(out)


def functions(code):
    for m in re.finditer(r"(?<![A-Za-z0-9_])fn\s+([A-Za-z_][A-Za-z0-9_]*)", code):
        j = m.end()
        while j < len(code) and code[j] not in "{;":
            j += 1
        if j >= len(code) or code[j] == ";":
            continue
        end = balanced(code, j)
        yield m.group(1), code[m.start():end]


def rust_files(root):
    for base, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in ("target", ".git", "node_modules"))
        for name in sorted(files):
            if name.endswith(".rs"):
                yield os.path.join(base, name)


def read_masked(path):
    with open(path, encoding="utf-8") as fh:
        return production(mask(fh.read()))


def lane_of(rel, name):
    return LANES.get((rel, name))


def check(repo):
    errors = []
    seen = set()
    root = os.path.join(repo, MACOS)
    for path in rust_files(root):
        rel = os.path.relpath(path, repo).replace(os.sep, "/")
        if TEST_FILE.search(rel):
            continue
        code = read_masked(path)
        primitive = "/input/" in rel
        for name, body in functions(code):
            has_sink = bool(SINKS.search(body))
            has_background = bool(BACKGROUND_HELPERS.search(body))
            if not (has_sink or has_background):
                continue
            key = (rel, name)
            seen.add(key)
            lane = lane_of(rel, name)
            if primitive and has_sink:
                continue
            if lane is None:
                errors.append(
                    f"P1: {rel}::{name} synthesizes input or calls a background helper "
                    "without a policy lane; add it to LANES with headed, background, branch, chain or exempt"
                )
                continue
            kind, reason = lane
            if kind == "headed":
                if not any(token in body for token in HEADED_GATES):
                    errors.append(f"P2: {rel}::{name} is headed but carries no headed gate")
                if has_background:
                    errors.append(f"P2: {rel}::{name} is headed but calls a background helper")
            elif kind == "background":
                if STRICT:
                    errors.append(
                        f"P9: {rel}::{name} is a background synthesis lane; strict headless forbids CG input"
                    )
                if has_sink and not PID_TARGET.search(body):
                    errors.append(f"P3: {rel}::{name} is background but has no PID-targeted post")
                if GLOBAL_POST.search(body):
                    errors.append(
                        f"P3: {rel}::{name} is background but contains a global input post"
                    )
                for token in BACKGROUND_FORBIDDEN:
                    if token in body:
                        errors.append(
                            f"P3: {rel}::{name} is background but carries headed token {token!r}"
                        )
                        break
            elif kind == "branch":
                if "is_headed()" not in body:
                    errors.append(f"P4: {rel}::{name} is a branch lane without is_headed()")
            elif kind == "chain":
                if not rel.endswith("chain/chain_defs.rs"):
                    errors.append(f"P4: {rel}::{name} is a chain lane outside chain_defs.rs")
            elif kind == "dispatcher":
                if not reason:
                    errors.append(f"P4: {rel}::{name} is a dispatcher without a reason")
                if not ("is_headed()" in body or "allow_focus_steal" in body):
                    errors.append(f"P4: {rel}::{name} is a dispatcher without a policy branch")
            elif kind == "exempt":
                if not reason:
                    errors.append(f"P4: {rel}::{name} is exempt without a reason")
            else:
                errors.append(f"P4: {rel}::{name} names unknown lane {kind!r}")

    for key in sorted(set(LANES) - seen):
        rel, name = key
        errors.append(f"P5: LANES lists {rel}::{name}, which no longer synthesizes input")

    chain_file = os.path.join(repo, MACOS, "actions/chain/chain_defs.rs")
    if os.path.exists(chain_file):
        code = read_masked(chain_file)
        for m in re.finditer(r"physical\(\s*([^,]+?)\s*,\s*&\[\]", code):
            label = m.group(1).strip()
            if label not in BACKGROUND_RUNG_CALLS:
                errors.append(
                    f"P6: chain_defs.rs builds a physical rung with no effect ({label}); "
                    "declare an effect or list the label as a background rung"
                )
        for m in re.finditer(r"ChainRung\s*\{", code):
            end = balanced(code, m.end() - 1)
            body = code[m.end():end - 1]
            if "StepMechanism::PhysicalSynthetic" not in body or "effects: &[]" not in body:
                continue
            label = re.search(r"label:\s*([^,]+)", body)
            label = label.group(1).strip() if label else "?"
            if label not in BACKGROUND_RUNG_LABELS:
                errors.append(
                    f"P6: chain_defs.rs makes {label} a physical rung with no effect"
                )
        all_raw = "".join(
            open(path, encoding="utf-8").read() for path in rust_files(root) if not TEST_FILE.search(path)
        )
        for label in sorted(BACKGROUND_RUNG_LABELS):
            if label not in all_raw:
                errors.append(f"P7: BACKGROUND_RUNG_LABELS lists {label}, which is gone")

    for path in list(rust_files(os.path.join(repo, "crates"))) + list(
        rust_files(os.path.join(repo, "src"))
    ):
        rel = os.path.relpath(path, repo).replace(os.sep, "/")
        if TEST_FILE.search(rel):
            continue
        code = read_masked(path)
        for m in re.finditer(r"InteractionPolicy::(headed|focus_fallback)\s*\(", code):
            if rel not in POLICY_BOUNDARY:
                errors.append(
                    f"P8: {rel} constructs InteractionPolicy::{m.group(1)} outside the policy boundary"
                )
    return errors


CLEAN = {
    "crates/macos/src/actions/clean.rs": "fn semantic() {}\n",
    "crates/macos/src/actions/chain/chain_defs.rs": (
        "const POINTER_EFFECTS: &[Effect] = &[Effect::FocusSteal, Effect::CursorMove];\n"
        "fn click_rungs() { physical(\"CGClick\", POINTER_EFFECTS, || {}); }\n"
    ),
    "crates/macos/src/input/keyboard/mod.rs": (
        "fn synthesize_key() { CGEvent::new_keyboard_event(); }\n"
    ),
    "crates/core/src/actions/interaction_policy.rs": (
        "fn headed() -> Self { Self { allow_focus_steal: true, allow_cursor_move: true } }\n"
    ),
}

PLANTS = {
    "P1": ("crates/macos/src/actions/rogue.rs", "fn rogue() { synthesize_key(); }\n", None),
    "P2": (
        "crates/macos/src/actions/rogue.rs",
        "fn rogue() { synthesize_key(); }\n",
        ("headed", ""),
    ),
    "P3": (
        "crates/macos/src/actions/rogue.rs",
        "fn rogue() { synthesize_key(); verify_app_focused(); }\n",
        ("background", ""),
    ),
    "P4": (
        "crates/macos/src/actions/rogue.rs",
        "fn rogue() { synthesize_key(); }\n",
        ("branch", ""),
    ),
    "P6": (
        "crates/macos/src/actions/chain/chain_defs.rs",
        "fn click_rungs() { physical(\"CGClick\", &[], || {}); }\n",
        None,
    ),
    "P8": (
        "crates/core/src/commands/rogue.rs",
        "fn rogue() { InteractionPolicy::headed(); }\n",
        None,
    ),
}


def self_test():
    global LANES, BACKGROUND_RUNG_LABELS, BACKGROUND_RUNG_CALLS, STRICT
    saved = dict(LANES)
    saved_labels = set(BACKGROUND_RUNG_LABELS)
    saved_calls = set(BACKGROUND_RUNG_CALLS)
    saved_strict = STRICT
    STRICT = False
    LANES = {}
    BACKGROUND_RUNG_LABELS = set()
    BACKGROUND_RUNG_CALLS = set()
    tmp = tempfile.mkdtemp(prefix="policy-lanes-")
    try:
        def build(overrides):
            for entry in os.listdir(tmp):
                full = os.path.join(tmp, entry)
                shutil.rmtree(full) if os.path.isdir(full) else os.remove(full)
            files = dict(CLEAN)
            files.update(overrides)
            for rel, text in files.items():
                full = os.path.join(tmp, rel)
                os.makedirs(os.path.dirname(full), exist_ok=True)
                with open(full, "w", encoding="utf-8") as fh:
                    fh.write(text)

        build({})
        clean = check(tmp)
        if clean:
            raise SystemExit("self-test: clean fixture reports:\n  " + "\n  ".join(clean))
        for rule, (rel, text, lane) in PLANTS.items():
            if lane is not None:
                LANES[(rel, "rogue")] = lane
            build({rel: text})
            if not [e for e in check(tmp) if e.startswith(rule + ":")]:
                raise SystemExit(f"self-test: {rule} did not fire for {rel}")
            LANES = {}
        for text in (
            "fn rogue() { CGEvent::new_keyboard_event(); }\n",
            "fn rogue() { event.post(CGEventTapLocation::HID); }\n",
        ):
            LANES = {}
            build({"crates/macos/src/actions/rogue.rs": text})
            if not [e for e in check(tmp) if e.startswith("P1:")]:
                raise SystemExit(f"self-test: P1 missed a raw CG sink: {text.strip()}")
        LANES = {("crates/macos/src/actions/rogue.rs", "rogue"): ("background", "")}
        build(
            {
                "crates/macos/src/actions/rogue.rs": (
                    "fn rogue() { let pid = 1; event.post(CGEventTapLocation::HID); }\n"
                )
            }
        )
        if not [e for e in check(tmp) if e.startswith("P3:")]:
            raise SystemExit("self-test: P3 accepted a global post because a pid was present")
        for text in (
            "fn rogue() { synthesize_key(combo, Some(pid), deadline); }\n",
            "fn rogue() { synthesize_text(text, identity.pid(), deadline, verify); }\n",
        ):
            build({"crates/macos/src/actions/rogue.rs": text})
            if [e for e in check(tmp) if e.startswith("P3:")]:
                raise SystemExit(f"self-test: P3 rejected a PID-targeted post: {text.strip()}")
        LANES[("crates/macos/src/actions/clean.rs", "gone")] = ("headed", "")
        build({})
        if not [e for e in check(tmp) if e.startswith("P5:")]:
            raise SystemExit("self-test: a stale LANES entry was not reported")
        LANES = {("crates/macos/src/actions/rogue.rs", "rogue"): ("background", "")}
        STRICT = True
        build({"crates/macos/src/actions/rogue.rs": "fn rogue() { synthesize_key(Some(pid)); }\n"})
        if not [e for e in check(tmp) if e.startswith("P9:")]:
            raise SystemExit("self-test: strict mode did not reject a background lane")
    finally:
        LANES = saved
        BACKGROUND_RUNG_LABELS = saved_labels
        BACKGROUND_RUNG_CALLS = saved_calls
        STRICT = saved_strict
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    global STRICT
    repo = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("--") else ".")
    STRICT = "--strict-headless" in sys.argv or os.environ.get("AGENT_DESKTOP_STRICT_HEADLESS") == "1"
    if "--skip-self-test" not in sys.argv:
        self_test()
    errors = check(repo)
    for error in errors:
        print(error)
    if errors:
        print(f"policy separation check failed: {len(errors)} violation(s)", file=sys.stderr)
        sys.exit(1)
    print("policy separation check passed")


if __name__ == "__main__":
    main()
