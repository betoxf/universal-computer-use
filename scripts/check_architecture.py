"""Architecture boundaries for the agent-desktop workspace.

Fails when platform code leaks into core, when one platform crate reaches
another, when a crate's top-level layout drifts, or when a file sits in the
wrong layer. Manifests are read through `cargo metadata --no-deps --offline`,
so renames, quoted keys, inherited workspace dependencies and build scripts
are seen exactly as Cargo sees them. Sources are read through a small lexer
that turns comments into whitespace and every string literal into a
placeholder carrying its decoded value, so a path written inside a string is
never mistaken for code and an escape sequence cannot hide a path.

Usage: check_architecture.py <repo-root> [--skip-self-test]
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import types

PLATFORMS = ("macos", "windows", "linux")
PLATFORM_PACKAGES = {f"agent-desktop-{p}" for p in PLATFORMS}
WIRING_PACKAGES = {"agent-desktop", "agent-desktop-ffi"}
TOP_PACKAGES = {"agent-desktop", "agent-desktop-ffi"}
CORE_PACKAGE = "agent-desktop-core"
CORE_DEPENDENCIES = {"serde", "serde_json", "thiserror", "tracing", "rustc-hash", "base64", "libc", "smallvec"}
PLATFORM_LAYERS = {"tree", "actions", "input", "system", "notifications"}
PLATFORM_FILES = {"lib.rs", "adapter.rs"}
PLATFORM_OPTIONAL = {"adapter_tests.rs", "adapter_contract_tests.rs", "bin"}
CORE_TOP_FILES = {"lib.rs"}
CORE_DOMAINS = {"actionability", "actions", "adapter", "commands", "context", "cursor_overlay", "input",
                "locator", "notifications", "ref_action", "refs", "response", "sandbox", "session",
                "snapshot", "storage", "system", "trace", "tree", "typing", "wait"}
BINARY_TOP_FILES = {"main.rs", "Cargo.toml"}
BINARY_DIRS = {"batch", "cli", "cli_args", "command_policy", "diagnostic", "dispatch", "mcp",
               "tests", "visual_debug"}
CAPABILITY_HOMES = {
    "PlatformAdapter": ("adapter.rs",),
    "ObservationOps": ("adapter.rs", "tree/adapter.rs"),
    "ActionOps": ("adapter.rs", "actions/adapter.rs"),
    "InputOps": ("adapter.rs", "input/adapter.rs"),
    "SystemOps": ("adapter.rs", "system/adapter.rs"),
}
# Core files allowed to carry OS-conditional code. Every entry must still match,
# so the list only shrinks on purpose. Paths are relative to crates/core/src.
CORE_OS_ALLOWLIST = {
    "commands/clipboard_get_tests.rs",
    "commands/clipboard_set_tests.rs",
    "commands/screenshot_tests.rs",
    "commands/session.rs",
    "commands/skills_tests.rs",
    "commands/skills.rs",
    "context/context_tests.rs",
    "cursor_overlay/image_tests.rs",
    "cursor_overlay/image.rs",
    "lib.rs",
    "refs/mod.rs",
    "refs/refs_store_tests.rs",
    "refs/refs_tests.rs",
    "session/interaction_lease_tests.rs",
    "session/interaction_lease.rs",
    "session/scoped_lease_tests.rs",
    "session/session_gc_tests.rs",
    "session/session_tests.rs",
    "session/tree_tests.rs",
    "session/tree.rs",
    "storage/file_lock.rs",
    "storage/private_file_parent.rs",
    "storage/private_file_tests.rs",
    "storage/private_file.rs",
    "storage/state_root.rs",
    "trace/trace_artifact_budget_tests.rs",
    "trace/trace_artifacts_more_tests.rs",
    "trace/trace_artifacts_tests.rs",
    "trace/trace_artifacts_toctou_tests.rs",
    "trace/trace_file.rs",
    "trace/trace_read/html_screenshot_tests.rs",
    "trace/trace_read/html_tests.rs",
    "trace/trace_read/html_write_tests.rs",
    "trace/trace_read/input_tests.rs",
    "trace/trace_read/mod_tests.rs",
    "trace/trace_read/segment_tests.rs",
    "trace/trace_tests.rs",
}

# Every CLI call is its own process that serves nothing. Only these files may
# open a listener or server, and only for the reason beside them; a new entry
# is a review decision. Test files and inline test modules are not scanned.
LISTENER_ALLOWLIST = {
    "crates/core/src/system/cdp_endpoint.rs",
    "crates/linux/src/system/overlay/renderer/process.rs",
    "crates/macos/src/system/cursor_overlay/child.rs",
    "crates/windows/src/system/cursor_overlay/server.rs",
}
LISTENER = re.compile(r"(?<![A-Za-z0-9_])(?:(?:UnixListener|TcpListener|UdpSocket|UnixDatagram)\s*::\s*bind\w*"
                      r"|CreateNamedPipe[AW]?|NamedPipeServer|ServerOptions|libc\s*::\s*listen)(?![A-Za-z0-9_])")
# The display session is read in few places, and a compositor or desktop is never named. G13a names are banned in
# every runtime file. G13b names are read only in the listed files; the list only shrinks, and every entry must still
# match. Paths are relative to the repo root.
COMPOSITOR_LITERALS = ("HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET", "I3SOCK", "KDE_FULL_SESSION",
                       "GNOME_SHELL_SESSION_MODE")
SESSION_ENV_LITERALS = ("WAYLAND_DISPLAY", "DISPLAY", "XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP",
                        "DESKTOP_SESSION")
SESSION_ENV_ALLOWLIST = {
    "crates/linux/src/system/app/app_alias.rs",
    "crates/linux/src/system/display/session_capabilities.rs",
}
# G14: a type or function that branches on the session kind. The list only shrinks and every entry must still match.
SESSION_BRANCH_ALLOWLIST = {
    "crates/linux/src/system/display/session_capabilities.rs",
    "crates/linux/src/system/display/session_route.rs",
    "crates/linux/src/system/x11/reader.rs",
    # KTD6: SurfaceState carries the transport of a surface, X11 native or Wayland
    "crates/linux/src/system/window/surface_state.rs",
}
SESSION_BRANCH_FNS = ("is_wayland", "on_wayland", "is_x11", "on_x11")
X11_VARIANT = re.compile(r"X11(?:Native)?")
WAYLAND_VARIANT = re.compile(r"Wayland(?:Native)?")
# G15a: only these files open a display connection, for the reason beside them. A new entry is a review decision.
CONNECT_HOMES = {
    "crates/linux/src/system/x11/bounded.rs": "the bounded X11 connect every X11 read goes through",
    "crates/linux/src/input/clipboard/owner/owner_wire.rs": "the clipboard owner process's own X11 connection",
    "crates/linux/src/system/display/wayland_registry.rs": "the one bounded Wayland connect every Wayland read goes through",
    "crates/linux/src/input/wayland/virtual_seat.rs": "the virtual keyboard and pointer connection of the WaylandSink, until it reuses the registry connect",
}
CONNECT_CALL = re.compile(
    r"(?<![A-Za-z0-9_])(?:(?:RustConnection|XCBConnection)\s*::\s*connect\w*|x11rb\s*::\s*connect(?![A-Za-z0-9_])"
    r"|connect_to_stream\w*|Connection\s*::\s*(?:connect_to_env|from_socket)(?![A-Za-z0-9_])"
    r"|connect_to_env(?![A-Za-z0-9_])|wayland_client\s*::\s*Connection\s*::)")
# G15b: the resolve tree reads no display, window or placement module.
G15_RESOLVE_IMPORT_BAN = True
RESOLVE_DIR = "crates/linux/src/tree/resolve/"
RESOLVE_IMPORT = re.compile(
    r"(?<![A-Za-z0-9_])(?:system\s*::\s*(?:display|x11|window)(?![A-Za-z0-9_])"
    r"|system\s*::\s*\{[^}]*?(?<![A-Za-z0-9_])(?:display|x11|window)(?![A-Za-z0-9_])"
    r"|tree\s*::\s*placement(?![A-Za-z0-9_])|tree\s*::\s*\{[^}]*?(?<![A-Za-z0-9_])placement(?![A-Za-z0-9_]))")
# G16: a trait the linux crate defines needs two production impls. Impls in test files, inline test modules and
# #[cfg(test)] items do not count. Keys are `<file>::<Trait>`. The list only shrinks and every entry must still match.
SINGLE_IMPL_TRAIT_ALLOWLIST = {
    "crates/linux/src/actions/select/select_route.rs::Pointer",
    "crates/linux/src/actions/select/select_pointer_combo.rs::Choices",
    "crates/linux/src/actions/select/select_popup.rs::ItemReader",
    "crates/linux/src/input/clipboard/owner/owner_serve.rs::Wire",
    "crates/linux/src/input/clipboard/owner/owner_spawn.rs::HandshakeProbe",
    "crates/linux/src/input/wayland/eis_session.rs::EisConnection",  # one production impl (EisWire); the scripted peer of the EisSink tests is the second
    "crates/linux/src/system/menu/menu_surface.rs::PopupReader",
    "crates/linux/src/system/menu/menu_wait.rs::MenuWorld",
    "crates/linux/src/system/process/process_state.rs::Observer",
    "crates/linux/src/system/shell/light.rs::Nodes",
    "crates/linux/src/system/shell/open.rs::Surface",
    "crates/linux/src/system/signal/mod.rs::Kernel",
    "crates/linux/src/system/tray/execute.rs::ItemWire",
    "crates/linux/src/system/x11/stacking/types.rs::StackingSource",
    "crates/linux/src/tree/capabilities/text_selection.rs::TextSource",
    "crates/linux/src/tree/hit_test/hit_descent.rs::NodeSource",
    "crates/linux/src/tree/hit_test/mod.rs::HitWorld",
}
# G17: a fn outside the capability homes whose whole body is one call that passes its own parameters unchanged and in
# order. Narrow shape: `call(a, b)`, optionally ending in `?`, `.await` or `.into()` and wrapped in `Ok(..)`; at least one
# parameter; trait impl methods and tuple-struct or enum-variant constructors are exempt. Keys are `<file>::<fn>`.
# The list only shrinks and every entry must still match.
PASSTHROUGH_ALLOWLIST = {
    "crates/linux/src/actions/call.rs::stale",
    "crates/linux/src/notifications/mod.rs::check_support",
    "crates/linux/src/system/process/process_facts.rs::lookup",
    "crates/linux/src/system/shell/mod.rs::is_shell_process",
    "crates/linux/src/system/tray/call.rs::session",
    "crates/linux/src/system/x11/bounded.rs::start",
}
PASSTHROUGH_HOME = re.compile(r"crates/linux/src/(?:[^/]+/)?adapter\.rs")
TRAIT_DEF = re.compile(r"(?<![A-Za-z0-9_])trait\s+([A-Za-z_]\w*)")
TRAIT_IMPL_HEAD = re.compile(
    r"(?<![A-Za-z0-9_])impl\s*(?:<[^{};]*?>)?\s*(?:::)?(?P<prefix>(?:[A-Za-z_]\w*\s*::\s*)*)(?P<trait>[A-Za-z_]\w*)\s*(?:<[^{};]*?>)?\s+for\s[^{};]*\{")
FN_HEAD = re.compile(r"(?<![A-Za-z0-9_])fn\s+([A-Za-z_]\w*)\s*([<(])")
PASSTHROUGH_CALL = re.compile(
    r"(?P<callee>[A-Za-z_][\w:.<>]*)\((?P<args>[A-Za-z_]\w*(?:,[A-Za-z_]\w*)*)\)(?:\?|\.await|\.into\(\))*")
PASSTHROUGH_NOT_CALLEE = re.compile(r"[A-Z]\w*|Self|Box::new|Arc::new|Rc::new|Some|Err")
HOST_MARKER = "AGENT_DESKTOP_INTERNAL_COMMAND_HOST"
HOST_MARKER_ALLOWLIST = set()
LINUX_RUNTIME_FILE_BUDGET = 442
LINUX_RUNTIME_LINE_BUDGET = 75560

KILL_ALLOWED = {
    "crates/linux/src/system/process/signal.rs",
    "crates/linux/src/system/process/bounded_command.rs",
    "crates/linux/src/system/process/interrupt_forwarding.rs",
}
KILL_CALL = re.compile(r"(?<![A-Za-z0-9_])libc\s*::\s*kill\s*\(|rustix\s*::\s*process\s*::\s*kill_process[A-Za-z_]*\s*\(")
CONTROL_HOME = "crates/linux/src/system/x11/control/control_send.rs"
CONTROL_CALLERS = ("crates/linux/src/system/window/window_op", "crates/linux/src/system/focus/")
CONTROL_CALL = re.compile(r"(?<![A-Za-z0-9_])(?:write_window|activate_window)\s*\(")
DELIVER_PLAN = "crates/linux/src/input/deliver.rs"
DISPATCH_PLAN = "crates/linux/src/actions/dispatch.rs"
CONSENT_ENTRY_POINTS = (
    (DELIVER_PLAN, ("mouse_event", "drag")),
    (DISPATCH_PLAN, ()),
    ("crates/linux/src/actions/window_click.rs", ()),
    ("crates/linux/src/system/focus/key_dispatch.rs", ()),
    ("crates/linux/src/system/focus/escape_popup.rs", ()),
    ("crates/linux/src/system/shell/open.rs", ()),
)
PHYSICAL_GATE_CALLS = ("send_plans", "send_keysyms", "send_combo", "send_pointer", "send_chunks",
                       "send_chunks_via", "open_keysym_stream")
NO_OP_GATE_ARGUMENT = re.compile(
    r"^\s*(?:&\s*mut\s*)?\|[^|]*\|\s*\{?\s*Ok\s*\(\s*\(\s*\)\s*\)\s*\}?\s*$")
OWNER_DATA_CONTROL = "crates/linux/src/input/clipboard/owner/owner_data_control.rs"
OWNER_SPAWN = re.compile(r"(?:std\s*::\s*)?thread\s*::\s*spawn\s*\(")
PREDICTABLE_TEMP = re.compile(r"std::env\s*::\s*temp_dir\s*\(\s*\)[\s\S]{0,200}?std::process\s*::\s*id\s*\(\s*\)")
ATOMIC_PRIVATE_DIR = re.compile(r"DirBuilder[\s\S]{0,80}mode\s*\(\s*0o700\s*\)[\s\S]{0,40}create\s*\(")
RESOLVE_SAVED_REF = "crates/core/src/refs/resolve_saved_ref.rs"
TEST_FILE = re.compile(r"(^|/)tests/|_tests\.rs$|test_support")
TEST_MODULE = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+\w+\s*\{")


STR = re.compile(r"__S(\d+)__")

PROVIDERS_DIR = "providers"
PROVIDERS_SUFFIXES = {".sh", ".swift"}
PROVIDERS_NETWORK = re.compile(
    r"(?<![A-Za-z0-9_])(?:nc\s|socat|NWListener|NWConnection|AF_INET6?|PF_INET6?|sockaddr_in6?)(?![A-Za-z0-9_])")
PROVIDERS_SOCKET = re.compile(r"(?<![A-Za-z0-9_])(?:socket\s*\(|listen\s*\(|bind\s*\(|VZVirtioSocket)")
# A provider drives a desktop and serves nothing on a network. Only these files may hold a socket, and only the
# local kind named beside them; a new entry is a review decision.
PROVIDERS_SOCKET_ALLOWLIST = {
    "providers/macos/vmhost.swift": "the machine's socket device, and a socket file in the sandbox for its owner",
    "providers/macos/guestagent.swift": "the machine's socket device inside the guest, for the host alone",
    "providers/macos/test-guest-channel.sh": "a socket file standing in for the machine's socket device in tests",
}


class Source:
    """A Rust file as code (comments blanked, literals as __S<n>__) plus decoded literals."""

    def __init__(self, path):
        self.path = path
        with open(path, encoding="utf-8") as fh:
            self.code, self.lits = lex(fh.read())

    def lit(self, token):
        m = STR.fullmatch(token.strip())
        return self.lits[int(m.group(1))] if m else None


def decode(body):
    out, i = [], 0
    simple = {"n": "\n", "r": "\r", "t": "\t", "\\": "\\", "0": "\0", "'": "'", '"': '"'}
    while i < len(body):
        c = body[i]
        if c != "\\":
            out.append(c)
            i += 1
            continue
        nxt = body[i + 1] if i + 1 < len(body) else ""
        if nxt in simple:
            out.append(simple[nxt])
            i += 2
        elif nxt == "x":
            out.append(chr(int(body[i + 2:i + 4], 16)))
            i += 4
        elif nxt == "u":
            end = body.index("}", i)
            out.append(chr(int(body[i + 3:end].replace("_", ""), 16)))
            i = end + 1
        elif nxt == "\n":
            i += 2
            while i < len(body) and body[i] in " \t\r\n":
                i += 1
        else:
            out.append(nxt)
            i += 2
    return "".join(out)


SPECIAL = re.compile(r"//|/\*|\"|'")


def lex(src):
    """Return (code, literals): comments become spaces (newlines kept), strings become __S<n>__."""
    out, lits, i, n = [], [], 0, len(src)
    while i < n:
        m = SPECIAL.search(src, i)
        if m is None:
            out.append(src[i:])
            break
        s = m.start()
        prefix = re.search(r"(?<![A-Za-z0-9_])(?:[bc]?r#*|[bc])$", src[max(i, s - 70):s]) if src[s] in "\"'" else None
        if prefix and src[s] == "'" and prefix.group(0) != "b":
            prefix = None
        start_tok = s - len(prefix.group(0)) if prefix else s
        out.append(src[i:start_tok])
        tok = src[start_tok:s + 1]
        if tok == "/" and src.startswith("//", s):
            j = src.find("\n", s)
            j = n if j < 0 else j
            out.append(" " * (j - s))
            i = j
            continue
        if src.startswith("/*", s):
            depth, j = 1, s + 2
            while j < n and depth:
                nxt = src.find("/*", j)
                cls = src.find("*/", j)
                if cls < 0:
                    j = n
                    break
                if 0 <= nxt < cls:
                    depth, j = depth + 1, nxt + 2
                else:
                    depth, j = depth - 1, cls + 2
            out.append("".join(ch if ch == "\n" else " " for ch in src[s:j]))
            i = j
            continue
        if src[s] == '"':
            raw = re.fullmatch(r"[bc]?r(#*)", prefix.group(0)) if prefix else None
            if raw:
                close = '"' + raw.group(1)
                j = src.find(close, s + 1)
                j = n if j < 0 else j
                lits.append(src[s + 1:j])
                i = j + len(close)
            else:
                j = s + 1
                while j < n and src[j] != '"':
                    j += 2 if src[j] == "\\" else 1
                lits.append(decode(src[s + 1:j]))
                i = j + 1
            out.append(f"__S{len(lits) - 1}__")
            continue
        if src[s] == "'":
            ch = re.match(r"(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^\\'\n])'", src[s + 1:s + 17])
            if ch:
                out.append("' '")
                i = s + 1 + ch.end()
                continue
            out.append("'")
            i = s + 1
            continue
        out.append(src[s])
        i = s + 1
    return "".join(out), lits


def rs_files(root):
    for base, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in ("target", ".git", "node_modules"))
        for f in sorted(files):
            if f.endswith(".rs"):
                yield os.path.join(base, f)


def provider_files(root):
    """Provider scripts under the top-level providers/ folder; none when it is absent."""
    top = os.path.join(root, PROVIDERS_DIR)
    if not os.path.isdir(top):
        return []
    found = []
    for base, dirs, files in os.walk(top):
        dirs[:] = sorted(d for d in dirs if d not in ("target", ".git", "node_modules"))
        for f in sorted(files):
            if os.path.splitext(f)[1] in PROVIDERS_SUFFIXES:
                found.append(os.path.join(base, f))
    return found


def has_files(path):
    """Directories that hold no file are leftovers git does not track."""
    return any(files for _, _, files in os.walk(path))


def balanced(code, i):
    """Index after the bracket group opening at code[i]."""
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack = [pairs[code[i]]]
    j = i + 1
    while j < len(code) and stack:
        ch = code[j]
        if ch in pairs:
            stack.append(pairs[ch])
        elif ch == stack[-1]:
            stack.pop()
        j += 1
    return j


def call_arguments(code, i):
    """The top-level arguments of the call whose parentheses open at code[i]."""
    body = code[i + 1:balanced(code, i) - 1]
    args, depth, start = [], 0, 0
    for j, ch in enumerate(body):
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == "," and depth == 0:
            args.append(body[start:j])
            start = j + 1
    args.append(body[start:])
    return args


INCLUDE_RE = re.compile(r"\b(include(?:_str|_bytes)?)\s*!\s*([\(\[\{])")
ATTR_OPEN_RE = re.compile(r"#\s*\[")
PATH_ATTR_RE = re.compile(r"(?<![A-Za-z0-9_])path\s*=\s*([^,\)\]]+)")
MOD_DECL_RE = re.compile(r"(?<![A-Za-z0-9_])mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
PATH_MOD_RE = re.compile(r"(?<![A-Za-z0-9_])path\s*=\s*(__S\d+__)")
BANNED_CRATE_RE = {p: re.compile(rf"(?<![A-Za-z0-9_])agent_desktop_{p}(?![A-Za-z0-9_])") for p in PLATFORMS}


def includes(src):
    """Yield (macro, literal-or-None, offset) for include!/include_str!/include_bytes! in any delimiter."""
    if "include" not in src.code:
        return
    for m in INCLUDE_RE.finditer(src.code):
        end = balanced(src.code, m.end(2) - 1)
        inner = src.code[m.end(2):end - 1].strip().rstrip(",").strip()
        yield m.group(1), src.lit(inner), m.start()


def path_attrs(src):
    """Yield (literal-or-None, attribute_start, attribute_end) for `path = ...` in any outer attribute."""
    if "path" not in src.code or "#" not in src.code:
        return
    for m in ATTR_OPEN_RE.finditer(src.code):
        end = balanced(src.code, m.end() - 1)
        body = src.code[m.end():end - 1]
        if "path" not in body:
            continue
        for pm in PATH_ATTR_RE.finditer(body):
            yield src.lit(pm.group(1)), m.start(), end


def mod_decls(src):
    """Yield (name, attrs_text, path_literal) for every outline `mod name;` at any nesting."""
    if "mod" not in src.code:
        return
    for m in MOD_DECL_RE.finditer(src.code):
        before = src.code[:m.start()]
        cut = max(before.rfind(";"), before.rfind("}"), before.rfind("{"))
        head = before[cut + 1:]
        path_lit = None
        if "path" in head:
            pm = PATH_MOD_RE.search(head)
            if pm:
                path_lit = src.lit(pm.group(1))
        yield m.group(1), head, path_lit


def production_code(code):
    """The code with every inline `#[cfg(test)] mod name { ... }` block removed."""
    out, i = [], 0
    for m in TEST_MODULE.finditer(code):
        if m.start() < i:
            continue
        out.append(code[i:m.start()])
        i = balanced(code, m.end() - 1)
    out.append(code[i:])
    return "".join(out)


def cfg_test(attrs_text):
    return any(re.search(r"(?<![A-Za-z0-9_])test(?![A-Za-z0-9_])", c) for c in re.findall(r"cfg\s*\(([^\]]*)\)", attrs_text))


def cargo_packages(repo):
    cargo = shutil.which("cargo")
    if cargo is None:
        raise SystemExit("check_architecture: cargo is required to read the manifests (cargo metadata)")
    out = subprocess.run([cargo, "metadata", "--format-version", "1", "--no-deps", "--offline",
                          "--manifest-path", os.path.join(repo, "Cargo.toml")],
                         capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit("check_architecture: cargo metadata failed:\n" + out.stderr)
    return json.loads(out.stdout)["packages"]


def check(repo):
    errors = []

    def err(rule, msg):
        errors.append(f"{rule}: {msg}")

    for pkg in cargo_packages(repo):
        name = pkg["name"]
        for dep in pkg["dependencies"]:
            dname = dep["name"]
            if dname in PLATFORM_PACKAGES and name not in WIRING_PACKAGES:
                err("G1", f"{name} depends on {dname} (as `{dep.get('rename') or dname}`); only "
                          f"{sorted(WIRING_PACKAGES)} wire platform crates")
            if dname in TOP_PACKAGES:
                err("G1", f"{name} depends on {dname}")
            if name == CORE_PACKAGE:
                if dname not in CORE_DEPENDENCIES:
                    err("G2", f"core depends on {dname} (as `{dep.get('rename') or dname}`); allowed: {sorted(CORE_DEPENDENCIES)}")
                if dep.get("target"):
                    err("G2", f"core declares {dname} for target `{dep['target']}`; core carries no platform-specific dependency")
        if name == CORE_PACKAGE and any("custom-build" in t["kind"] for t in pkg["targets"]):
            err("G2", "core has a build script")

    sources = {}
    for root in (os.path.join(repo, "crates"), os.path.join(repo, "src")):
        for f in rs_files(root):
            sources[f] = Source(f)

    crate_dir = {p: os.path.realpath(os.path.join(repo, "crates", p)) for p in PLATFORMS + ("core",)}
    realpaths = {f: os.path.realpath(f) for f in sources}
    for owner in ("core",) + PLATFORMS:
        banned = PLATFORMS if owner == "core" else tuple(p for p in PLATFORMS if p != owner)
        prefix = crate_dir[owner] + os.sep
        for f, src in sources.items():
            if not realpaths[f].startswith(prefix):
                continue
            rel = os.path.relpath(f, repo)
            if "agent_desktop_" in src.code:
                for b in banned:
                    if BANNED_CRATE_RE[b].search(src.code):
                        err("G3", f"{rel} names agent_desktop_{b}")
            targets = [(m, lit) for m, lit, _ in includes(src)] + [("#[path]", lit) for lit, _, _ in path_attrs(src)]
            for macro, lit in targets:
                if lit is None:
                    err("G4", f"{rel} computes the path of {macro}; only a plain string literal is allowed")
                    continue
                target = os.path.realpath(os.path.join(os.path.dirname(f), lit))
                for b in banned:
                    if target.startswith(crate_dir[b] + os.sep):
                        err("G4", f"{rel} reads {lit}, inside the {b} crate")

    core_src = os.path.join(repo, "crates", "core", "src")
    seen = set()
    for f, src in sources.items():
        if not f.startswith(core_src + os.sep):
            continue
        rel = os.path.relpath(f, core_src).replace(os.sep, "/")
        hits = []
        if re.search(r"\bcfg(?:_attr)?\s*!?\s*\([^;{]*?(?<![A-Za-z0-9_])(target_os|target_family|target_vendor|target_env|windows|unix)(?![A-Za-z0-9_])", src.code):
            hits.append("platform cfg")
        if re.search(r"\b(?:std|core)\s*::\s*os(?![A-Za-z0-9_])", src.code) or \
                re.search(r"\b(?:std|core)\s*::\s*\{[^;]*?(?<![A-Za-z0-9_:])os\s*(?:::|,|\}|as\b)", src.code):
            hits.append("std::os")
        if re.search(r"(?<![A-Za-z0-9_])(libc|winapi|windows_sys)(?![A-Za-z0-9_])", src.code):
            hits.append("OS binding crate")
        if re.search(r"(?<![A-Za-z0-9_:])windows\s*::", src.code):
            hits.append("windows crate")
        for m in re.finditer(r"\bextern\s+(__S\d+__)", src.code):
            if src.lit(m.group(1)) != "Rust":
                hits.append("foreign ABI")
        if hits:
            if rel in CORE_OS_ALLOWLIST:
                seen.add(rel)
            else:
                err("G5", f"crates/core/src/{rel} carries OS-conditional code ({', '.join(sorted(set(hits)))}); keep it "
                          "behind PlatformAdapter, or add the file to CORE_OS_ALLOWLIST in review")
    for stale in sorted(CORE_OS_ALLOWLIST - seen):
        err("G5", f"CORE_OS_ALLOWLIST lists crates/core/src/{stale}, which no longer carries OS-conditional code")

    serving = set()
    for f, src in sources.items():
        rel = os.path.relpath(f, repo).replace(os.sep, "/")
        if TEST_FILE.search(rel):
            continue
        if LISTENER.search(production_code(src.code)):
            if rel in LISTENER_ALLOWLIST:
                serving.add(rel)
            else:
                err("G12", f"{rel} opens a listener or server; every call is its own process and serves nothing, "
                           "so a new server needs a LISTENER_ALLOWLIST entry in review")
        if rel not in HOST_MARKER_ALLOWLIST and any(HOST_MARKER in lit for lit in src.lits):
            err("G12", f"{rel} names {HOST_MARKER}, the marker of the removed command host")
    for stale in sorted(LISTENER_ALLOWLIST - serving):
        err("G12", f"LISTENER_ALLOWLIST lists {stale}, which no longer opens a listener")

    provider_sockets = set()
    for path in provider_files(repo):
        rel = os.path.relpath(path, repo).replace(os.sep, "/")
        with open(path, encoding="utf-8", errors="replace") as fh:
            text = fh.read()
        network = PROVIDERS_NETWORK.search(text)
        local = PROVIDERS_SOCKET.search(text)
        if network:
            err("G12", f"{rel} reaches the network ({network.group(0).strip()}); a provider drives a desktop and "
                       "serves nothing on a network")
        if local and rel not in PROVIDERS_SOCKET_ALLOWLIST:
            err("G12", f"{rel} opens a socket ({local.group(0).strip()}); a provider drives a desktop and "
                       "serves nothing, so a socket here needs a PROVIDERS_SOCKET_ALLOWLIST entry in review")
        if local:
            provider_sockets.add(rel)
    for stale in sorted(set(PROVIDERS_SOCKET_ALLOWLIST) - provider_sockets):
        err("G12", f"PROVIDERS_SOCKET_ALLOWLIST lists {stale}, which no longer opens a socket")

    for p in PLATFORMS:
        if not os.path.exists(os.path.join(repo, "crates", p, "Cargo.toml")):
            continue
        top = os.path.join(repo, "crates", p, "src")
        if not os.path.isdir(top):
            err("G6", f"crates/{p}/src is missing")
            continue
        entries = {e for e in os.listdir(top) if os.path.isfile(os.path.join(top, e)) or has_files(os.path.join(top, e))}
        for extra in sorted(entries - PLATFORM_LAYERS - PLATFORM_FILES - PLATFORM_OPTIONAL):
            err("G6", f"crates/{p}/src/{extra} is outside the shared layout {sorted(PLATFORM_LAYERS | PLATFORM_FILES)}")
        for missing in sorted((PLATFORM_LAYERS | PLATFORM_FILES) - entries):
            err("G6", f"crates/{p}/src/{missing} is missing from the shared layout")
    for root, files_ok, dirs_ok, label in ((core_src, CORE_TOP_FILES, CORE_DOMAINS, "core domain"),
                                           (os.path.join(repo, "src"), BINARY_TOP_FILES, BINARY_DIRS, "binary folder")):
        if not os.path.isdir(root):
            err("G7", f"{os.path.relpath(root, repo)} is missing")
            continue
        rel_root = os.path.relpath(root, repo)
        for e in sorted(os.listdir(root)):
            full = os.path.join(root, e)
            if os.path.isfile(full) and e not in files_ok:
                err("G7", f"{rel_root}/{e} sits at the crate root; place it in a folder")
            if os.path.isdir(full) and has_files(full) and e not in dirs_ok:
                err("G7", f"{rel_root}/{e}/ is not a listed {label}")
        for e in sorted(files_ok | dirs_ok):
            full = os.path.join(root, e)
            if not (os.path.isfile(full) or (os.path.isdir(full) and has_files(full))):
                err("G7", f"{rel_root}/{e} is listed but missing")

    def mod_target(f, path_lit, name):
        here = os.path.dirname(f)
        base = os.path.basename(f)
        owned_dir = here if base in ("mod.rs", "lib.rs", "main.rs") else os.path.join(here, base[:-3])
        if path_lit is None:
            return [os.path.normpath(os.path.join(owned_dir, name + ".rs")),
                    os.path.normpath(os.path.join(owned_dir, name, "mod.rs"))]
        return [os.path.normpath(os.path.join(here, path_lit))]

    declared = {}
    for f, src in sources.items():
        here = os.path.dirname(f)
        for name, attrs, path_lit in mod_decls(src):
            for target in mod_target(f, path_lit, name):
                declared[target] = (f, cfg_test(attrs))
        for macro, lit, _ in includes(src):
            if macro == "include" and lit:
                declared[os.path.normpath(os.path.join(here, lit))] = (f, True)

    cap = "|".join(CAPABILITY_HOMES)
    impl_re = re.compile(rf"\bimpl\b[^{{;]*?(?<![A-Za-z0-9_])({cap})\s+for\b")
    alias_re = re.compile(rf"(?<![A-Za-z0-9_])({cap})\s+as\s+(?!_(?![A-Za-z0-9_]))[A-Za-z_]")
    for p in PLATFORMS:
        top = os.path.join(repo, "crates", p, "src")
        for f, src in sources.items():
            if not f.startswith(top + os.sep):
                continue
            rel = os.path.relpath(f, top).replace(os.sep, "/")
            if alias_re.search(src.code):
                err("G8", f"crates/{p}/src/{rel} renames a capability trait with `as`")
            test_module = rel.endswith("_tests.rs") and declared.get(os.path.normpath(f), (None, False))[1]
            for m in impl_re.finditer(src.code):
                if rel not in CAPABILITY_HOMES[m.group(1)] and not test_module:
                    err("G8", f"crates/{p}/src/{rel} implements {m.group(1)}; it belongs in "
                              f"{' or '.join(CAPABILITY_HOMES[m.group(1)])} (test doubles go in a #[cfg(test)] *_tests.rs)")

    for f, src in sources.items():
        if not f.startswith(core_src + os.sep):
            continue
        rel = os.path.relpath(f, core_src).replace(os.sep, "/")
        if rel.startswith("commands/"):
            continue
        if rel.endswith("_tests.rs") and declared.get(os.path.normpath(f), (None, False))[1]:
            continue
        code = src.code
        if rel == "lib.rs":
            code = re.sub(r"(?m)^\s*(?:pub\s+)?mod\s+commands\s*;", "", code, count=1)
        if re.search(r"(?<![A-Za-z0-9_])commands(?![A-Za-z0-9_])", code):
            err("G9", f"crates/core/src/{rel} reaches the commands module; core domains must not depend on command code")

    for f, src in sources.items():
        here = os.path.realpath(os.path.dirname(f))
        rel = os.path.relpath(f, repo)
        for lit, _, _ in path_attrs(src):
            if lit is None:
                continue
            target = os.path.realpath(os.path.join(here, lit))
            inside = target.startswith(here + os.sep)
            try:
                in_tests = "tests" in os.path.relpath(target, os.path.realpath(repo)).split(os.sep)[:-1]
            except ValueError:
                in_tests = False
            if not (inside or in_tests):
                err("G11", f"{rel}: #[path = \"{lit}\"] leaves its folder; keep the file beside its declarer or under a tests/ folder")

    for f in sources:
        rel = os.path.relpath(f, repo).replace(os.sep, "/")
        if not rel.endswith("_tests.rs"):
            continue
        decl = declared.get(os.path.normpath(f))
        if decl is None:
            err("G10", f"{rel} is declared by no module; it does not compile")
            continue
        if "tests" in rel.split("/")[:-1]:
            continue
        declarer = decl[0]
        same = os.path.dirname(declarer) == os.path.dirname(f)
        owner = os.path.join(os.path.dirname(os.path.dirname(f)), os.path.basename(os.path.dirname(f)) + ".rs")
        if not (same or os.path.normpath(declarer) == os.path.normpath(owner)):
            err("G10", f"{rel} is declared from {os.path.relpath(declarer, repo)}; tests live beside the code they test")

    crate_roots = set()
    for p in PLATFORMS + ("core", "ffi"):
        top = os.path.join(repo, "crates", p, "src")
        crate_roots.update(os.path.normpath(os.path.join(top, r)) for r in ("lib.rs", "main.rs"))
        bin_dir = os.path.join(top, "bin")
        if os.path.isdir(bin_dir):
            for e in sorted(os.listdir(bin_dir)):
                if e.endswith(".rs"):
                    crate_roots.add(os.path.normpath(os.path.join(bin_dir, e)))
                elif os.path.isfile(os.path.join(bin_dir, e, "main.rs")):
                    crate_roots.add(os.path.normpath(os.path.join(bin_dir, e, "main.rs")))
    for f in sources:
        rel = os.path.relpath(f, repo).replace(os.sep, "/")
        norm = os.path.normpath(f)
        if not re.match(r"crates/[^/]+/src/", rel) or rel.endswith("_tests.rs"):
            continue
        if norm not in crate_roots and norm not in declared:
            err("G18", f"{rel} is declared by no module; it does not compile. Declare it or delete it")

    linux_src = os.path.join(repo, "crates", "linux", "src")
    linux_reached = linux_reached_files(linux_src, sources, mod_target) if os.path.isdir(linux_src) else set()
    if os.path.isdir(linux_src):
        for base, dirs, files in os.walk(linux_src):
            for name in sorted(files):
                if not name.endswith(".rs"):
                    err("G18", f"{os.path.relpath(os.path.join(base, name), repo).replace(os.sep, '/')} is not Rust; "
                               "crates/linux/src holds .rs files only")
        measured_files, measured_lines = linux_runtime(linux_reached)
        if measured_files > LINUX_RUNTIME_FILE_BUDGET or measured_lines > LINUX_RUNTIME_LINE_BUDGET:
            err("G19", f"linux runtime footprint is {measured_files} files / {measured_lines} lines, over the budget "
                       f"{LINUX_RUNTIME_FILE_BUDGET}/{LINUX_RUNTIME_LINE_BUDGET}")
        if measured_files < LINUX_RUNTIME_FILE_BUDGET or measured_lines < LINUX_RUNTIME_LINE_BUDGET:
            err("G19", f"linux runtime footprint is {measured_files} files / {measured_lines} lines, under the budget "
                       f"{LINUX_RUNTIME_FILE_BUDGET}/{LINUX_RUNTIME_LINE_BUDGET}; lower the budget to "
                       f"{measured_files}/{measured_lines}")
    linux_session_checks(repo, sources, linux_reached, err)
    linux_invariant_checks(repo, sources, linux_reached, declared, err)
    linux_shape_checks(repo, sources, linux_reached, err)
    return errors


def enum_variants(code):
    """Yield (enum name, variant names) for every enum in the code."""
    for m in re.finditer(r"(?<![A-Za-z0-9_])enum\s+([A-Za-z_]\w*)[^{;]*\{", code):
        end = balanced(code, m.end() - 1)
        body, depth, top = code[m.end():end - 1], 0, []
        for ch in body:
            if ch in "([{":
                depth += 1
            elif ch in ")]}":
                depth -= 1
            elif depth == 0:
                top.append(ch)
            if depth == 0 and ch in ")]}":
                top.append(" ")
        names = [re.match(r"\s*([A-Za-z_]\w*)", seg) for seg in "".join(top).split(",")]
        yield m.group(1), [n.group(1) for n in names if n]


def linux_session_checks(repo, sources, reached, err):
    seen_env, seen_branch = set(), set()
    for f in sorted(reached):
        src = sources[f]
        rel = os.path.relpath(f, repo).replace(os.sep, "/")
        code = production_code(src.code)
        lits = {src.lits[int(i)] for i in STR.findall(code)}
        named = lambda name: any(l == name or l.startswith(name + "=") for l in lits)
        for name in COMPOSITOR_LITERALS:
            if named(name):
                err("G13", f"{rel} names {name}; a compositor or desktop is never named, route by what the session advertises")
        read = [n for n in SESSION_ENV_LITERALS if named(n)]
        if read:
            if rel in SESSION_ENV_ALLOWLIST:
                seen_env.add(rel)
            else:
                err("G13", f"{rel} reads the display-session environment ({', '.join(read)}); only the files in "
                           "SESSION_ENV_ALLOWLIST may")
        branch = []
        for name, variants in enum_variants(code):
            if (any(X11_VARIANT.fullmatch(v) for v in variants) and any(WAYLAND_VARIANT.fullmatch(v) for v in variants)) \
                    or ("NotX11" in variants and "NoManager" in variants):
                branch.append(f"enum {name}")
        for name in SESSION_BRANCH_FNS:
            if re.search(rf"(?<![A-Za-z0-9_])fn\s+{name}(?![A-Za-z0-9_])", code):
                branch.append(f"fn {name}")
        if branch:
            if rel in SESSION_BRANCH_ALLOWLIST:
                seen_branch.add(rel)
            else:
                err("G14", f"{rel} branches on the session kind ({', '.join(branch)}); only the files in "
                           "SESSION_BRANCH_ALLOWLIST may")
        call = CONNECT_CALL.search(code)
        if call and rel not in CONNECT_HOMES:
            err("G15", f"{rel} opens a display connection ({re.sub(chr(92) + 's+', '', call.group(0))}); only the files in "
                       "CONNECT_HOMES may, so a new home is a review decision")
        if named("GetAll"):
            err("G15", f"{rel} names Properties.GetAll; it crashes Qt applications, so read one property at a time with Get")
        if G15_RESOLVE_IMPORT_BAN and rel.startswith(RESOLVE_DIR) and RESOLVE_IMPORT.search(code):
            err("G15", f"{rel} reads the display, window or placement modules; the resolve tree stays free of them")
    for stale in sorted(SESSION_ENV_ALLOWLIST - seen_env):
        err("G13", f"SESSION_ENV_ALLOWLIST lists {stale}, which no longer reads the display-session environment")
    for stale in sorted(SESSION_BRANCH_ALLOWLIST - seen_branch):
        err("G14", f"SESSION_BRANCH_ALLOWLIST lists {stale}, which no longer branches on the session kind")


def attrs_before(code, pos):
    """The attribute text between the previous item boundary and code[pos]."""
    start = max(code.rfind(";", 0, pos), code.rfind("}", 0, pos), code.rfind("{", 0, pos)) + 1
    return code[start:pos]


def split_top(text):
    parts, depth, cur = [], 0, []
    for i, ch in enumerate(text):
        if ch in "([{" or (ch == "<" and text[i - 1:i + 1] != "-<"):
            depth += 1
        elif ch in ")]}" or (ch == ">" and text[i - 1:i] != "-"):
            depth -= 1
        if ch == "," and depth == 0:
            parts.append("".join(cur))
            cur = []
        else:
            cur.append(ch)
    parts.append("".join(cur))
    return [p.strip() for p in parts if p.strip()]


def trait_impl_spans(code):
    """(start, end) of every `impl ... for ... { }` block."""
    spans = []
    for m in TRAIT_IMPL_HEAD.finditer(code):
        end = balanced(code, m.end() - 1)
        spans.append((m.start(), end))
    return spans


def passthrough_fns(code):
    """Names of fns outside trait impls whose whole body is one call over their own parameters, in order."""
    spans = trait_impl_spans(code)
    found = []
    for m in FN_HEAD.finditer(code):
        if any(a <= m.start() < b for a, b in spans) or cfg_test(attrs_before(code, m.start())):
            continue
        i = m.end() - 1
        if code[i] == "<":
            depth = 0
            while i < len(code):
                depth += (code[i] == "<") - (code[i] == ">" and code[i - 1] != "-")
                i += 1
                if depth == 0:
                    break
            while code[i].isspace():
                i += 1
            if code[i] != "(":
                continue
        close = balanced(code, i)
        names = []
        for p in split_top(code[i + 1:close - 1]):
            if re.fullmatch(r"&?\s*(?:'\w+\s+)?(?:mut\s+)?self(?:\s*:.*)?", p, re.S):
                continue
            pm = re.match(r"(?:mut\s+)?([A-Za-z_]\w*)\s*:", p)
            if not pm:
                names = None
                break
            names.append(pm.group(1))
        if not names:
            continue
        j = close
        while j < len(code) and code[j] not in "{;":
            j += 1
        if j >= len(code) or code[j] != "{":
            continue
        body = re.sub(r"\s+", "", code[j + 1:balanced(code, j) - 1])
        if body.startswith("Ok(") and body.endswith(")"):
            body = body[3:-1]
        cm = PASSTHROUGH_CALL.fullmatch(body)
        if cm and cm.group("args").split(",") == names and not PASSTHROUGH_NOT_CALLEE.fullmatch(cm.group("callee")):
            found.append(m.group(1))
    return found


def module_path(rel):
    parts = rel.removeprefix("crates/linux/src/").removesuffix(".rs").split("/")
    return parts[:-1] if parts[-1] == "mod" else parts


def use_prefix(code, name):
    pattern = re.compile(r"(?<![A-Za-z0-9_])use\s+([A-Za-z_][\w:\s]*?)::\s*(?:" + re.escape(name)
                         + r"(?![A-Za-z0-9_])|\{[^{};]*?(?<![A-Za-z0-9_])" + re.escape(name) + r"(?![A-Za-z0-9_])[^{};]*?\})")
    found = pattern.search(code)
    return [seg.strip() for seg in found.group(1).split("::")] if found else []


def resolve_trait(impl_rel, prefix, name, code, defs):
    if len(defs) == 1:
        return defs[0]
    here = module_path(impl_rel)
    segments = prefix or use_prefix(code, name)
    if not segments:
        same = [d for d in defs if d == impl_rel]
        return same[0] if same else None
    if segments[0] == "crate":
        target = segments[1:]
    elif segments[0] == "self":
        target = here + segments[1:]
    elif segments[0] == "super":
        target = here[:-1] + segments[1:]
    else:
        target = segments
    found = [d for d in defs if module_path(d)[-len(target):] == target] if target else []
    return found[0] if len(found) == 1 else None


def linux_invariant_checks(repo, sources, reached, declared, err):
    """G20-G25: the Linux state machines and security invariants, read off the real sources."""
    def rel_of(f):
        return os.path.relpath(f, repo).replace(os.sep, "/")

    def body_of(code, name):
        m = re.search(rf"(?<![A-Za-z0-9_])fn\s+{name}\s*[<(]", code)
        if not m:
            return None
        brace = code.find("{", m.end())
        return code[m.start():balanced(code, brace)] if brace >= 0 else None

    def match_arm(code, arrow):
        i = arrow + 2
        while i < len(code) and code[i] in " \t\n:":
            i += 1
        if i < len(code) and code[i] == "{":
            return code[i:balanced(code, i)]
        depth, j = 0, i
        while j < len(code):
            ch = code[j]
            if ch in "([{":
                depth += 1
            elif ch in ")]}":
                if depth == 0:
                    break
                depth -= 1
            elif ch == "," and depth == 0:
                break
            j += 1
        return code[i:j]

    for f in sorted(reached):
        rel = rel_of(f)
        code = sources[f].code
        for m in KILL_CALL.finditer(code):
            if rel not in KILL_ALLOWED:
                err("G20", f"{rel} signals a process outside the process-control home "
                           f"{sorted(KILL_ALLOWED)}; a start-time or identity check must not be bypassed")
        if rel != CONTROL_HOME:
            for m in CONTROL_CALL.finditer(code):
                if not rel.startswith(CONTROL_CALLERS):
                    err("G21", f"{rel} calls {m.group(0).strip()} outside {CONTROL_CALLERS}; "
                               "the surface-read transaction owns the window write")

    consent = os.path.normpath(os.path.join(repo, "crates/linux/src/system/process/consent_surface.rs"))
    if consent in sources:
        for rel, named in CONSENT_ENTRY_POINTS:
            full = os.path.normpath(os.path.join(repo, rel))
            if full not in sources:
                continue
            code = sources[full].code
            if "consent_surface" not in code:
                err("G22", f"{rel} never reaches consent_surface; every input and action entry point must refuse consent dialogs")
            for name in named:
                body = body_of(code, name)
                if body is None or "consent_surface" not in body:
                    err("G22", f"{rel}::{name} does not reach consent_surface before delivery")

    owner = os.path.normpath(os.path.join(repo, OWNER_DATA_CONTROL))
    if owner in sources:
        for m in OWNER_SPAWN.finditer(sources[owner].code):
            err("G22", f"{OWNER_DATA_CONTROL} spawns a thread for the owner write; the bound must be polled in-line, "
                       "not handed to a thread (Finding #53)")

    for f in sorted(sources):
        rel = rel_of(f)
        if not rel.startswith("crates/linux/src/"):
            continue
        decl = declared.get(os.path.normpath(f))
        test_like = rel.endswith("_tests.rs") or "/test_support/" in rel or (decl is not None and decl[1])
        if test_like and PREDICTABLE_TEMP.search(sources[f].code) and not ATOMIC_PRIVATE_DIR.search(sources[f].code):
            err("G23", f"{rel} builds a shared temp path from the process id; another user can precreate it. "
                       "Use the private ScratchDir helper")

    for f in sorted(reached):
        rel = rel_of(f)
        code = sources[f].code
        for name in PHYSICAL_GATE_CALLS:
            if any(
                NO_OP_GATE_ARGUMENT.match(arg)
                for m in re.finditer(rf"(?<![A-Za-z0-9_]){name}\s*\(", code)
                for arg in call_arguments(code, m.end() - 1)
            ):
                err("G25", f"{rel} hands {name} a literal no-op gate; the consent check must answer "
                           "again before every pressing batch")
                break

    resolve = os.path.normpath(os.path.join(repo, RESOLVE_SAVED_REF))
    if resolve in sources:
        code = sources[resolve].code
        if "FullPredicate" not in code:
            err("G24", f"{RESOLVE_SAVED_REF} judges a saved ref without FullPredicate")
        for m in re.finditer(r"(?<![A-Za-z0-9_])is_dead_element_token\s*\(", code):
            guard_end = code.find("=>", m.end())
            if guard_end < 0 or ";" in code[m.end():guard_end]:
                continue
            arm = match_arm(code, guard_end)
            if arm is not None and "FullPredicate" not in arm:
                err("G24", f"{RESOLVE_SAVED_REF} falls back on a dead token without FullPredicate in the "
                           "is_dead_element_token arm; resolve_by_proof alone re-lands on the predicate"
                           "\'s twin (Finding #55)")



def linux_shape_checks(repo, sources, reached, err):
    defined, impls, passes = {}, [], {}
    for f in sorted(reached):
        src = sources[f]
        rel = os.path.relpath(f, repo).replace(os.sep, "/")
        code = production_code(src.code)
        for m in TRAIT_DEF.finditer(code):
            if not cfg_test(attrs_before(code, m.start())):
                defined[(rel, m.group(1))] = True
        for m in TRAIT_IMPL_HEAD.finditer(code):
            if not cfg_test(attrs_before(code, m.start())):
                prefix = [seg.strip() for seg in m.group("prefix").split("::") if seg.strip()]
                impls.append((rel, prefix, m.group("trait"), code))
        if not PASSTHROUGH_HOME.fullmatch(rel):
            for name in passthrough_fns(code):
                passes.setdefault(f"{rel}::{name}", 0)
                passes[f"{rel}::{name}"] += 1
    seen16 = set()
    definitions = {}
    for rel, name in sorted(defined):
        definitions.setdefault(name, []).append(rel)
    counts = {}
    for impl_rel, prefix, name, code in impls:
        owner = resolve_trait(impl_rel, prefix, name, code, definitions.get(name, []))
        if owner is not None:
            counts[(owner, name)] = counts.get((owner, name), 0) + 1
    for rel, name in sorted(defined):
        key = f"{rel}::{name}"
        count = counts.get((rel, name), 0)
        if count < 2:
            if key in SINGLE_IMPL_TRAIT_ALLOWLIST:
                seen16.add(key)
            else:
                err("G16", f"{rel} defines trait {name} with {count} production impl(s); a trait needs two, "
                           "so use the concrete type or list it in SINGLE_IMPL_TRAIT_ALLOWLIST")
    for stale in sorted(SINGLE_IMPL_TRAIT_ALLOWLIST - seen16):
        err("G16", f"SINGLE_IMPL_TRAIT_ALLOWLIST lists {stale}, which no longer exists or now has two production impls")
    seen17 = set()
    for key in sorted(passes):
        if key in PASSTHROUGH_ALLOWLIST:
            seen17.add(key)
        else:
            err("G17", f"{key} only forwards its parameters to one call; call the target directly or list it in "
                       "PASSTHROUGH_ALLOWLIST")
    for stale in sorted(PASSTHROUGH_ALLOWLIST - seen17):
        err("G17", f"PASSTHROUGH_ALLOWLIST lists {stale}, which no longer is a pass-through fn")


def linux_reached_files(linux_src, sources, mod_target):
    """The .rs files under crates/linux/src reachable from a crate root through non-test `mod` declarations."""
    roots = [os.path.join(linux_src, "lib.rs"), os.path.join(linux_src, "main.rs")]
    bin_dir = os.path.join(linux_src, "bin")
    if os.path.isdir(bin_dir):
        for e in sorted(os.listdir(bin_dir)):
            roots.append(os.path.join(bin_dir, e) if e.endswith(".rs") else os.path.join(bin_dir, e, "main.rs"))
    known = {os.path.normpath(f): f for f in sources}
    reached, stack = set(), [os.path.normpath(r) for r in roots if os.path.normpath(r) in known]
    while stack:
        f = stack.pop()
        if f in reached:
            continue
        reached.add(f)
        src = sources[known[f]]
        production = types.SimpleNamespace(code=production_code(src.code), lit=src.lit)
        for name, attrs, path_lit in mod_decls(production):
            for target in mod_target(known[f], path_lit, name):
                if not cfg_test(attrs) and target in known and not TEST_FILE.search(os.path.relpath(target, linux_src).replace(os.sep, "/")):
                    stack.append(target)
    return {known[f] for f in reached}


def linux_runtime(reached):
    """(files, physical lines) of the reached linux runtime files."""
    lines = 0
    for f in reached:
        with open(f, encoding="utf-8") as fh:
            lines += len(fh.read().splitlines())
    return len(reached), lines


CLEAN = {
    "Cargo.toml": '[workspace]\nmembers = ["crates/core", "crates/macos", "crates/windows", "crates/linux", "crates/ffi", "src"]\n'
                  'resolver = "2"\n[workspace.dependencies]\nserde = "1"\nsmallvec = "1"\n'
                  'agent-desktop-core = { path = "crates/core" }\n',
    "crates/core/Cargo.toml": '[package]\nname = "agent-desktop-core"\nversion = "0.0.0"\nedition = "2021"\n'
                              '[dependencies]\nserde.workspace = true\nsmallvec.workspace = true\nlibc = "0.2"\n',
    "crates/core/src/lib.rs": "pub mod commands;\npub mod tree;\n",
    "crates/core/src/tree/mod.rs": "pub mod node;\n",
    "crates/core/src/tree/node.rs": "pub struct Node<'a>(&'a str);\nconst Q: char = '\"';\n"
                                    "const S: &str = include_str!(r\"node.rs\");\n"
                                    "/* outer /* nested */ still a comment: impl SystemOps for X */\n"
                                    "const T: &str = \"mod fake_tests; include_str!(\\\"../../../macos/src/lib.rs\\\") std::os::unix\";\n"
                                    "#[cfg(test)]\n#[path = \"node_tests.rs\"]\nmod tests;\n",
    "crates/core/src/tree/node_tests.rs": "#[test]\nfn t() {}\n",
    "crates/core/src/commands/mod.rs": "pub mod version;\n",
    "crates/core/src/commands/version.rs": "pub fn execute() {}\n",
    "crates/ffi/Cargo.toml": '[package]\nname = "agent-desktop-ffi"\nversion = "0.0.0"\nedition = "2021"\n'
                             '[target.\'cfg(target_os = "macos")\'.dependencies]\nagent-desktop-macos = { path = "../macos" }\n',
    "crates/ffi/src/lib.rs": "\n",
    "src/Cargo.toml": '[package]\nname = "agent-desktop"\nversion = "0.0.0"\nedition = "2021"\n[[bin]]\nname = "agent-desktop"\npath = "main.rs"\n'
                      '[target.\'cfg(target_os = "linux")\'.dependencies]\nagent-desktop-linux = { path = "../crates/linux" }\n',
    "src/main.rs": "mod batch;\nmod cli;\nmod cli_args;\nmod command_policy;\nmod diagnostic;\nmod dispatch;\n"
                   "mod visual_debug;\n#[cfg(test)]\n#[path = \"tests/main_tests.rs\"]\nmod main_tests;\nfn main() {}\n",
    "src/tests/main_tests.rs": "\n",
}
for _d in sorted(BINARY_DIRS - {"tests"}):
    CLEAN[f"src/{_d}/mod.rs"] = "\n"
for _d in sorted(CORE_DOMAINS - {"tree", "commands"}):
    CLEAN["crates/core/src/lib.rs"] += f"mod {_d};\n"
    CLEAN[f"crates/core/src/{_d}/mod.rs"] = "\n"
for _p in PLATFORMS:
    CLEAN[f"crates/{_p}/Cargo.toml"] = (f'[package]\nname = "agent-desktop-{_p}"\nversion = "0.0.0"\nedition = "2021"\n'
                                        "[dependencies]\nagent-desktop-core.workspace = true\n")
    CLEAN[f"crates/{_p}/src/lib.rs"] = "mod actions;\nmod adapter;\nmod input;\nmod notifications;\nmod system;\nmod tree;\n"
    CLEAN[f"crates/{_p}/src/adapter.rs"] = "pub struct A;\nimpl PlatformAdapter for A {}\n"
    for _layer, _trait in (("tree", "ObservationOps"), ("actions", "ActionOps"), ("input", "InputOps"), ("system", "SystemOps")):
        CLEAN[f"crates/{_p}/src/{_layer}/mod.rs"] = "mod adapter;\n"
        CLEAN[f"crates/{_p}/src/{_layer}/adapter.rs"] = f"use agent_desktop_core::{_trait} as _;\nimpl {_trait} for crate::adapter::A {{}}\n"
    CLEAN[f"crates/{_p}/src/notifications/mod.rs"] = "#[cfg(test)]\n#[path = \"double_tests.rs\"]\nmod double_tests;\n"
    CLEAN[f"crates/{_p}/src/notifications/double_tests.rs"] = "struct D;\nimpl SystemOps for D {}\n"

PLANTS = {
    "G1": [("crates/linux/Cargo.toml", CLEAN["crates/linux/Cargo.toml"] + 'agent-desktop-windows = { path = "../windows" }\n'),
           ("crates/linux/Cargo.toml", CLEAN["crates/linux/Cargo.toml"] + 'other = { package = "agent-desktop-macos", path = "../macos" }\n'),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + '[dev-dependencies]\nagent-desktop-macos = { path = "../macos" }\n')],
    "G2": [("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + '[target.x86_64-unknown-linux-gnu.dependencies]\nserde_json = "1"\n'),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + 'zbus = "5"\n'),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + '"windows-sys" = "0.61"\n'),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + 'base64 = { package = "windows-sys", version = "0.61" }\n'),
           ("Cargo.toml", CLEAN["Cargo.toml"].replace('smallvec = "1"', 'smallvec = { package = "x11rb", version = "0.14" }')),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"].replace("[package]\n", '[package]\nbuild = "custom.rs"\n')),
           ("crates/core/Cargo.toml", CLEAN["crates/core/Cargo.toml"] + '[dependencies.thiserror]\npackage = "zbus"\nversion = "5"\n')],
    "G3": [("crates/core/src/tree/leak.rs", "use agent_desktop_macos::MacOSAdapter;\n"),
           ("crates/linux/src/tree/leak.rs", "fn f() { let _ = agent_desktop_windows::X; }\n")],
    "G4": [("crates/core/src/tree/leak.rs", "const S: &str = include_str!(\"../../../macos/src/adapter.rs\");\n"),
           ("crates/core/src/tree/leak.rs", "const S: &str = include_str! { \"../../../macos/src/adapter.rs\" };\n"),
           ("crates/core/src/tree/leak.rs", "const S: &str = include_str!(\"../../../\\x6dacos/src/adapter.rs\");\n"),
           ("crates/core/src/tree/leak.rs", "const S: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../macos/src/adapter.rs\"));\n"),
           ("crates/windows/src/tree/mod.rs", "#[path = \"../../../linux/src/adapter.rs\"]\nmod other;\n")],
    "G5": [("crates/core/src/tree/leak.rs", "#[cfg(target_os = \"windows\")]\nfn f() {}\n"),
           ("crates/core/src/tree/leak.rs", "use std::{fs::Permissions, os::unix::fs::PermissionsExt};\n"),
           ("crates/core/src/tree/leak.rs", "use std::os::{unix::fs::OpenOptionsExt};\n"),
           ("crates/core/src/tree/leak.rs", "use std::os as native;\n"),
           ("crates/core/src/tree/leak.rs", "use libc as native;\nfn f() { unsafe { native::getpid() }; }\n"),
           ("crates/core/src/tree/leak.rs", "unsafe extern \"system\" { fn GetTickCount() -> u32; }\n")],
    "G6": [("crates/macos/src/cf_type.rs", "pub struct CfType;\n"),
           ("crates/windows/src/sys/mod.rs", "\n"),
           ("crates/linux/src/adapter.rs", None)],
    "G7": [("crates/core/src/loose.rs", "pub struct Loose;\n"),
           ("crates/core/src/misc/mod.rs", "\n"),
           ("src/helper.rs", "\n"),
           ("crates/core/src/wait/mod.rs", None)],
    "G8": [("crates/linux/src/input/keyboard.rs", "impl SystemOps for crate::adapter::A {}\n"),
           ("crates/linux/src/system/adapter.rs", "use agent_desktop_core::SystemOps as LifecycleOps;\nimpl LifecycleOps for crate::adapter::A {}\n"),
           ("crates/linux/src/input/fake_adapter.rs", "impl SystemOps for crate::adapter::A {}\n"),
           ("crates/linux/src/input/mod.rs", "mod adapter;\n#[path = \"real_tests.rs\"]\nmod real_tests;\n"),
           ("crates/linux/src/input/keys.rs", "impl/* c /* n */ */SystemOps for crate::adapter::A {}\n")],
    "G9": [("crates/core/src/tree/leak.rs", "use crate::commands;\nfn f() { commands::version::execute(); }\n"),
           ("crates/core/src/tree/leak.rs", "use crate::{commands::version, tree};\n"),
           ("crates/core/src/lib.rs", CLEAN["crates/core/src/lib.rs"] + "pub(crate) use crate::commands::version::execute as command_version;\n")],
    "G10": [("crates/core/src/tree/orphan_tests.rs", "#[test]\nfn t() {}\n"),
            ("src/main.rs", CLEAN["src/main.rs"].replace("#[cfg(test)]\n#[path = \"tests/main_tests.rs\"]\nmod main_tests;\n", "")),
            ("crates/core/src/tree/node.rs", "pub struct Node;\nconst _: &str = r#\"#[path = \"node_tests.rs\"] mod tests;\"#;\n")],
    "G11": [("crates/core/src/tree/mod.rs", "pub mod node;\n#[cfg(test)]\n#[path = \"../input/mod.rs\"]\nmod misplaced;\n"),
            ("crates/core/src/tree/mod.rs", "pub mod node;\n#[cfg_attr(test, path = \"../input/mod.rs\")]\nmod misplaced;\n"),
            ("crates/core/src/tree/mod.rs", "pub mod node;\n#[path = \"@ABS@/crates/core/src/input/mod.rs\"]\nmod misplaced;\n")],
}
PLANTS["G12"] = [
    ("providers/macos/provider.sh", "#!/bin/sh\nsocat TCP-LISTEN:9000,fork EXEC:sh\n"),
    ("providers/macos/vmhost.swift", "import Network\nlet l = try NWListener(using: .tcp)\n"),
    ("providers/macos/vmhost.swift", "let d = VZVirtioSocketDeviceConfiguration()\n"),
    ("providers/macos/guestagent.swift", "let fd = socket(AF_INET, SOCK_STREAM, 0)\n"),
    ("crates/macos/src/system/host.rs", "fn f() { let _ = std::os::unix::net::UnixListener::bind(\"/tmp/h.sock\"); }\n"),
    ("crates/core/src/system/host.rs", "fn f() { let _ = std::net::TcpListener::bind((\"127.0.0.1\", 0)); }\n"),
    ("crates/windows/src/system/host.rs", "fn f() { let _ = CreateNamedPipeW; }\n"),
    ("src/host.rs", "const MARKER: &str = \"AGENT_DESKTOP_INTERNAL_COMMAND_HOST=1\";\n"),
]
PLANTS["G18"] = [
    ("crates/core/src/tree/orphan.rs", "pub struct Orphan;\n"),
    ("crates/linux/src/tree/orphan.rs", "pub struct Orphan;\n"),
    ("crates/windows/src/system/orphan.rs", "pub struct Orphan;\n"),
    ("crates/linux/src/tree/stray.py", "print(1)\n"),
]
PLANTS["G19"] = [("crates/linux/src/tree/extra.rs", "pub struct Extra;\n")]
PLANTS["G13"] = [
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = std::env::var(\"WAYLAND_DISPLAY\"); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = std::env::var(\"WAYLAND_\\x44ISPLAY\"); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = std::env::var(\"XDG_CURRENT_DESKTOP\"); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = std::env::var(\"SWAYSOCK\"); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = std::env::var(\"HYPR\\x4cAND_INSTANCE_SIGNATURE\"); }\n"),
]
PLANTS["G14"] = [
    ("crates/linux/src/input/leak.rs", "enum Kind { X11, Wayland }\n"),
    ("crates/linux/src/input/leak.rs", "enum Kind { X11(u32), Other, Wayland { fd: i32 } }\n"),
    ("crates/linux/src/input/leak.rs", "enum Why { NotX11, NoManager }\n"),
    ("crates/linux/src/input/leak.rs", "fn is_wayland() -> bool { false }\n"),
    ("crates/linux/src/input/leak.rs", "fn on_x11() -> bool { false }\n"),
]
PLANTS["G15"] = [
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = x11rb::rust_connection::RustConnection::connect(None); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = x11rb::connect(None); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = wayland_client::Connection::connect_to_env(); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = Connection::from_socket(s); }\n"),
    ("crates/linux/src/input/leak.rs", "fn f() { let _ = call(\"GetAll\"); }\n"),
]
PLANTS["G16"] = [
    ("crates/linux/src/tree/leak.rs", "trait Solo {}\nstruct X;\nimpl Solo for X {}\n"),
    ("crates/linux/src/tree/leak.rs", "pub(crate) trait Unused {}\n"),
    ("crates/linux/src/tree/leak.rs", "trait Solo<T> {}\nstruct X;\nimpl<T> crate::tree::Solo<T> for X {}\n#[cfg(test)]\nmod t { struct Y; impl super::Solo<u8> for Y {} }\n"),
]
PLANTS["G17"] = [
    ("crates/linux/src/tree/leak.rs", "fn go(a: u32, b: u32) -> u32 { inner(a, b) }\n"),
    ("crates/linux/src/tree/leak.rs", "struct S;\nimpl S { fn go(&self, a: u32) -> Result<u32, E> { Ok(self.inner.go(a)?.into()) } }\n"),
    ("crates/linux/src/tree/leak.rs", "async fn go(a: u32) -> u32 { other::go(a).await }\n"),
]
DECLARE_LEAK = {"crates/linux/src/tree/mod.rs": "mod adapter;\nmod leak;\n"}
DECLARE_INPUT_LEAK = {"crates/linux/src/input/mod.rs": "mod adapter;\nmod leak;\n"}
SUPPORT = {"G13": DECLARE_INPUT_LEAK, "G14": DECLARE_INPUT_LEAK, "G15": DECLARE_INPUT_LEAK, "G16": DECLARE_LEAK, "G17": DECLARE_LEAK, "G19": {"crates/linux/src/tree/mod.rs": "mod adapter;\nmod extra;\n"},
           "G2": {"crates/core/custom.rs": "fn main() {}\n"},
           "G8": {"crates/linux/src/input/real_tests.rs": "impl SystemOps for crate::adapter::A {}\n"}}


PLANTS.update({
    "G20": [("crates/linux/src/system/kill.rs", "fn f() { unsafe { libc::kill(-1, 9); } }\n")],
    "G21": [("crates/linux/src/input/leak.rs", "fn f() { activate_window(caps, 1); }\n")],
    "G22": [("crates/linux/src/input/deliver.rs", "fn mouse_event() {}\nfn drag() {}\n"),
            ("crates/linux/src/actions/dispatch.rs", "fn f() {}\n"),
            ("crates/linux/src/actions/window_click.rs", "fn f() {}\n"),
            ("crates/linux/src/system/focus/key_dispatch.rs", "fn f() {}\n"),
            ("crates/linux/src/system/focus/escape_popup.rs", "fn f() {}\n"),
            ("crates/linux/src/system/shell/open.rs", "fn f() {}\n"),
            ("crates/linux/src/input/clipboard/owner/owner_data_control.rs",
             "fn f() { std::thread::spawn(move || write_bounded(fd, &bytes)); }\n")],
    "G23": [("crates/linux/src/tree/temp_tests.rs",
             'fn f() { let d = std::env::temp_dir().join(format!("ad-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap(); }\n')],
    "G24": [("crates/core/src/refs/resolve_saved_ref.rs",
             "use x::FullPredicate;\nfn resolve_saved_ref_landing() {\n"
             "    match go(e) {\n"
             "        Err(error) if is_dead_element_token(&error) => { resolve_by_proof(adapter, &tokenless, deadline, lease) }\n"
             "        Err(error) => Err(error),\n"
             "    }\n}\n")],
    "G25": [("crates/linux/src/input/mod.rs",
             "mod adapter;\nfn f(world: &W) { world.send_keysyms(&chunks, &mut || Ok(()), deadline); }\n"),
            ("crates/linux/src/input/mod.rs",
             "mod adapter;\nfn f(world: &W) { world.send_plans(plans, &mut |_| Ok(()), deadline); }\n")],
})

SUPPORT.update({
    "G20": {"crates/linux/src/system/mod.rs": "mod adapter;\nmod kill;\n"},
    "G21": {"crates/linux/src/input/mod.rs": "mod adapter;\nmod leak;\n"},
    "G22": {"crates/linux/src/input/mod.rs": "mod adapter;\nmod deliver;\n",
            "crates/linux/src/actions/mod.rs": "mod adapter;\nmod dispatch;\n",
            "crates/linux/src/system/mod.rs": "mod adapter;\nmod process;\n",
            "crates/linux/src/system/process/mod.rs": "mod consent_surface;\n",
            "crates/linux/src/system/process/consent_surface.rs": "fn refuse_at() {}\n"},
})


def self_test():
    """Plant one violation per case in a minimal clean workspace; every case must fire, the clean tree must pass."""
    global CORE_OS_ALLOWLIST, LISTENER_ALLOWLIST, PROVIDERS_SOCKET_ALLOWLIST
    global LINUX_RUNTIME_FILE_BUDGET, LINUX_RUNTIME_LINE_BUDGET
    global SESSION_ENV_ALLOWLIST, SESSION_BRANCH_ALLOWLIST, CONNECT_HOMES, G15_RESOLVE_IMPORT_BAN
    global SINGLE_IMPL_TRAIT_ALLOWLIST, PASSTHROUGH_ALLOWLIST
    global cargo_packages
    saved_shape = (SINGLE_IMPL_TRAIT_ALLOWLIST, PASSTHROUGH_ALLOWLIST)
    saved_session = (SESSION_ENV_ALLOWLIST, SESSION_BRANCH_ALLOWLIST, CONNECT_HOMES, G15_RESOLVE_IMPORT_BAN)
    saved_budgets = (LINUX_RUNTIME_FILE_BUDGET, LINUX_RUNTIME_LINE_BUDGET)
    saved = CORE_OS_ALLOWLIST
    saved_listeners = LISTENER_ALLOWLIST
    saved_provider_sockets = PROVIDERS_SOCKET_ALLOWLIST
    saved_cargo_packages = cargo_packages
    tmp = tempfile.mkdtemp(prefix="arch-selftest-")
    meta_cache = {}
    current_manifest_key = [None]
    prev_touched = set()
    try:
        def write_entry(path, text):
            full = os.path.join(tmp, path)
            if text is None:
                if os.path.lexists(full):
                    if os.path.isdir(full):
                        shutil.rmtree(full)
                    else:
                        os.remove(full)
                return
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "w", encoding="utf-8") as fh:
                fh.write(text.replace("@ABS@", tmp.replace(os.sep, "/")))

        def prune_empty_parents(path):
            parent = os.path.dirname(os.path.join(tmp, path))
            while parent != tmp and parent.startswith(tmp + os.sep):
                try:
                    os.rmdir(parent)
                except OSError:
                    break
                parent = os.path.dirname(parent)

        for path, text in CLEAN.items():
            write_entry(path, text)

        def cached_cargo_packages(repo):
            if repo != tmp:
                return saved_cargo_packages(repo)
            key = current_manifest_key[0]
            if key not in meta_cache:
                meta_cache[key] = saved_cargo_packages(repo)
            return meta_cache[key]

        cargo_packages = cached_cargo_packages

        def build(overrides):
            for path in list(prev_touched):
                if path not in overrides:
                    if path in CLEAN:
                        write_entry(path, CLEAN[path])
                    else:
                        write_entry(path, None)
                        prune_empty_parents(path)
            for path, text in overrides.items():
                write_entry(path, text)
                if text is None:
                    prune_empty_parents(path)
            prev_touched.clear()
            prev_touched.update(overrides.keys())
            files = dict(CLEAN)
            files.update(overrides)
            current_manifest_key[0] = tuple(
                sorted((p, t) for p, t in files.items() if p.endswith("Cargo.toml") or p.endswith("build.rs"))
            )

        CORE_OS_ALLOWLIST = set()
        LISTENER_ALLOWLIST = set()
        PROVIDERS_SOCKET_ALLOWLIST = {}
        SESSION_ENV_ALLOWLIST, SESSION_BRANCH_ALLOWLIST, CONNECT_HOMES = set(), set(), {}
        SINGLE_IMPL_TRAIT_ALLOWLIST, PASSTHROUGH_ALLOWLIST = set(), set()
        build({})
        LINUX_RUNTIME_FILE_BUDGET = LINUX_RUNTIME_LINE_BUDGET = 75592
        measured = [re.search(r"is (\d+) files / (\d+) lines", e) for e in check(tmp) if e.startswith("G19:")]
        if not measured or not measured[0]:
            raise SystemExit("self-test: the clean fixture did not report its linux runtime footprint")
        LINUX_RUNTIME_FILE_BUDGET, LINUX_RUNTIME_LINE_BUDGET = int(measured[0].group(1)), int(measured[0].group(2))
        clean = check(tmp)
        if clean:
            raise SystemExit("self-test: the clean fixture workspace reports violations:\n  " + "\n  ".join(clean))
        for rule, cases in PLANTS.items():
            for path, text in cases:
                overrides = dict(SUPPORT.get(rule, {}))
                overrides[path] = text
                build(overrides)
                if not [e for e in check(tmp) if e.startswith(rule + ":")]:
                    raise SystemExit(f"self-test: {rule} did not fire for its planted case in {path}")
        solo = "crates/linux/src/tree/leak.rs"
        two_impls = "trait Pair {}\nstruct X;\nstruct Y;\nimpl Pair for X {}\nimpl Pair for Y {}\n"
        build({**DECLARE_LEAK, solo: two_impls + "impl ObservationOps for X {}\n#[cfg(test)]\nmod t { trait Local {} struct Z; impl Local for Z {} }\n"})
        if [e for e in check(tmp) if e.startswith("G16:") and "Pair" in e]:
            raise SystemExit("self-test: G16 fired for a trait with two production impls")
        build({**DECLARE_LEAK, solo: "trait Fake {}\nstruct X;\nimpl Fake for X {}\n#[cfg(test)]\nmod t { struct Y; impl super::Fake for Y {} }\n"})
        if not [e for e in check(tmp) if e.startswith("G16:") and "Fake" in e]:
            raise SystemExit("self-test: G16 counted an impl inside a test module")
        other = "crates/linux/src/tree/other.rs"
        both = {"crates/linux/src/tree/mod.rs": "mod adapter;\nmod leak;\nmod other;\n"}
        one_impl = "trait Dup {}\nstruct X;\nimpl Dup for X {}\n"
        build({**both, solo: one_impl, other: one_impl})
        merged = [e for e in check(tmp) if e.startswith("G16:") and "Dup" in e]
        if len(merged) != 2:
            raise SystemExit("self-test: G16 merged two same-named traits of different modules into one count")
        build({**both, solo: "pub trait Dup {}\nstruct X;\nimpl Dup for X {}\n", other: "struct Y;\nimpl crate::tree::leak::Dup for Y {}\n"})
        if [e for e in check(tmp) if e.startswith("G16:") and "Dup" in e]:
            raise SystemExit("self-test: G16 missed an impl that names its trait by module path")
        SINGLE_IMPL_TRAIT_ALLOWLIST = {f"{solo}::Solo"}
        build({**DECLARE_LEAK, solo: "trait Solo {}\nstruct X;\nimpl Solo for X {}\n"})
        if [e for e in check(tmp) if e.startswith("G16:")]:
            raise SystemExit("self-test: G16 fired for an allow-listed trait")
        build({**DECLARE_LEAK, solo: two_impls.replace("Pair", "Solo")})
        if not [e for e in check(tmp) if e.startswith("G16:") and "no longer" in e]:
            raise SystemExit("self-test: a stale SINGLE_IMPL_TRAIT_ALLOWLIST entry was not reported")
        SINGLE_IMPL_TRAIT_ALLOWLIST = set()
        forward = "fn go(a: u32, b: u32) -> u32 { inner(a, b) }\n"
        home = "crates/linux/src/actions/adapter.rs"
        build({home: CLEAN[home] + forward})
        if [e for e in check(tmp) if e.startswith("G17:")]:
            raise SystemExit("self-test: G17 fired inside a capability home")
        for text in ("fn go(a: u32, b: u32) -> u32 { inner(b, a) }\n", "fn go(a: u32) -> u32 { inner(a + 1) }\n",
                     "fn go(a: u32) -> u32 { let x = a; inner(x) }\n", "fn go() -> u32 { inner() }\n",
                     "struct W(u32);\nfn go(a: u32) -> W { W(a) }\n",
                     "struct S;\nimpl Tr for S { fn go(&self, a: u32) -> u32 { inner(a) } }\n"):
            build({**DECLARE_LEAK, solo: text})
            if [e for e in check(tmp) if e.startswith("G17:")]:
                raise SystemExit(f"self-test: G17 fired for a non-forwarding shape: {text.strip()}")
        PASSTHROUGH_ALLOWLIST = {f"{solo}::go"}
        build({**DECLARE_LEAK, solo: forward})
        if [e for e in check(tmp) if e.startswith("G17:")]:
            raise SystemExit("self-test: G17 fired for an allow-listed fn")
        build({})
        if not [e for e in check(tmp) if e.startswith("G17:") and "no longer" in e]:
            raise SystemExit("self-test: a stale PASSTHROUGH_ALLOWLIST entry was not reported")
        PASSTHROUGH_ALLOWLIST = set()
        build({"crates/core/src/tree/asset.py": "print(1)\n"})
        if [e for e in check(tmp) if e.startswith("G18:")]:
            raise SystemExit("self-test: G18 fired for a non-Rust file outside crates/linux/src")
        def fires(rule, needle=""):
            return [e for e in check(tmp) if e.startswith(rule + ":") and needle in e]

        home = "crates/linux/src/input/home.rs"
        declare_home = {"crates/linux/src/input/mod.rs": "mod adapter;\nmod home;\n"}
        SESSION_ENV_ALLOWLIST = {home}
        build({**declare_home, home: "fn f() { let _ = std::env::var(\"DISPLAY\"); }\n"})
        if fires("G13"):
            raise SystemExit("self-test: G13 fired for an allow-listed session read")
        build({**declare_home, home: "fn f() { let _ = std::env::var(\"SWAYSOCK\"); let _ = std::env::var(\"DISPLAY\"); }\n"})
        if not fires("G13", "SWAYSOCK"):
            raise SystemExit("self-test: G13 did not fire for a compositor literal inside an allow-listed home")
        SESSION_ENV_ALLOWLIST = set()
        build({**DECLARE_INPUT_LEAK, "crates/linux/src/input/leak.rs": "#[cfg(test)]\nmod tests { fn f() { let _ = \"SWAYSOCK\"; let _ = \"DISPLAY\"; } }\n"})
        if fires("G13"):
            raise SystemExit("self-test: G13 fired for a literal inside a test module")
        SESSION_ENV_ALLOWLIST = {home}
        build({})
        if not fires("G13", "no longer"):
            raise SystemExit("self-test: a stale SESSION_ENV_ALLOWLIST entry was not reported")
        SESSION_ENV_ALLOWLIST = set()
        SESSION_BRANCH_ALLOWLIST = {home}
        build({**declare_home, home: "enum Kind { X11, Wayland }\n"})
        if fires("G14"):
            raise SystemExit("self-test: G14 fired for an allow-listed home")
        build({})
        if not fires("G14", "no longer"):
            raise SystemExit("self-test: a stale SESSION_BRANCH_ALLOWLIST entry was not reported")
        SESSION_BRANCH_ALLOWLIST = set()
        build({"crates/linux/src/input/mod.rs": "mod adapter;\n#[cfg(test)]\nmod fake;\n",
               "crates/linux/src/input/fake.rs": "fn on_wayland() -> bool { true }\n"})
        if fires("G14"):
            raise SystemExit("self-test: G14 fired for an on_wayland fn in a #[cfg(test)]-declared file")
        CONNECT_HOMES = {home: "self-test"}
        build({**declare_home, home: "fn f() { let _ = x11rb::connect(None); }\n"})
        if fires("G15"):
            raise SystemExit("self-test: G15 fired for a connect inside a listed home")
        CONNECT_HOMES = {}
        leak = "crates/linux/src/tree/resolve/leak.rs"
        declare_leak = {"crates/linux/src/tree/mod.rs": "mod adapter;\nmod resolve;\n",
                        "crates/linux/src/tree/resolve/mod.rs": "mod leak;\n"}
        for text in ("use crate::system::display::Thing;\n", "use crate::system::{x11, other};\n",
                     "use crate::tree::placement::P;\n", "fn f() { crate::system::window::go(); }\n"):
            build({**declare_leak, leak: text})
            if not fires("G15", "resolve tree"):
                raise SystemExit(f"self-test: G15 resolve import ban did not fire for {text.strip()}")
        build({**declare_leak, leak: "use crate::tree::resolve::Other;\nuse crate::system::context::C;\n"})
        if fires("G15"):
            raise SystemExit("self-test: G15 resolve import ban fired for an allowed import")
        LINUX_RUNTIME_FILE_BUDGET += 1
        build({})
        if not [e for e in check(tmp) if e.startswith("G19:") and "lower the budget to" in e]:
            raise SystemExit("self-test: a stale linux file budget was not reported")
        LINUX_RUNTIME_FILE_BUDGET -= 1
        LINUX_RUNTIME_LINE_BUDGET += 1
        if not [e for e in check(tmp) if e.startswith("G19:") and "lower the budget to" in e]:
            raise SystemExit("self-test: a stale linux line budget was not reported")
        LINUX_RUNTIME_LINE_BUDGET -= 1
        CORE_OS_ALLOWLIST = {"tree/node.rs"}
        build({})
        if not [e for e in check(tmp) if e.startswith("G5:") and "no longer" in e]:
            raise SystemExit("self-test: a stale CORE_OS_ALLOWLIST entry was not reported")
        CORE_OS_ALLOWLIST = set()
        LISTENER_ALLOWLIST = {"crates/core/src/lib.rs"}
        build({})
        if not [e for e in check(tmp) if e.startswith("G12:") and "no longer" in e]:
            raise SystemExit("self-test: a stale LISTENER_ALLOWLIST entry was not reported")
        LISTENER_ALLOWLIST = set()
        PROVIDERS_SOCKET_ALLOWLIST = {"providers/macos/vmhost.swift": "self-test"}
        build({})
        if not [e for e in check(tmp) if e.startswith("G12:") and "no longer opens a socket" in e]:
            raise SystemExit("self-test: a stale PROVIDERS_SOCKET_ALLOWLIST entry was not reported")
        build({"crates/linux/src/system/mod.rs": "mod adapter;\nmod process;\n",
               "crates/linux/src/system/process/mod.rs": "mod bounded_command;\n",
               "crates/linux/src/system/process/bounded_command.rs": "fn f() { unsafe { libc::kill(-1, 9); } }\n"})
        if fires("G20"):
            raise SystemExit("self-test: G20 fired inside an allowed process-control home")
        build({"crates/linux/src/system/mod.rs": "mod adapter;\nmod window;\n",
               "crates/linux/src/system/window/mod.rs": "mod window_op;\n",
               "crates/linux/src/system/window/window_op.rs": "fn f() { write_window(caps, 1); }\n"})
        if fires("G21"):
            raise SystemExit("self-test: G21 fired inside the surface-read transaction")
        build({**SUPPORT["G22"],
               "crates/linux/src/input/deliver.rs":
               "fn mouse_event() { consent_surface::refuse_at(); }\nfn drag() { consent_surface::refuse_at(); }\n"})
        if fires("G22"):
            raise SystemExit("self-test: G22 fired for a delivery plan that refuses consent surfaces")
        build({**SUPPORT["G22"],
               "crates/linux/src/input/clipboard/owner/owner_data_control.rs":
               "fn f() { loop { if write_bounded(fd, &bytes) { break; } } }\n"})
        if fires("G22"):
            raise SystemExit("self-test: G22 fired for a spawn-free bounded owner write")
        build({**SUPPORT["G22"],
               "crates/linux/src/system/focus/key_dispatch.rs":
               "fn f() { consent_surface::refuse_consent_surface(pid, deadline); }\n"})
        if fires("G22"):
            raise SystemExit("self-test: G22 fired for a key dispatch that refuses consent surfaces")
        build({"crates/linux/src/tree/temp_tests.rs":
               'fn f() { let d = std::env::temp_dir().join("x"); DirBuilder::new().mode(0o700).create(&d).unwrap(); }\n'})
        if fires("G23"):
            raise SystemExit("self-test: G23 fired for an atomically created 0700 directory")
        build({"crates/core/src/refs/resolve_saved_ref.rs":
               "use x::FullPredicate;\nfn resolve_saved_ref_landing() {\n"
               "    match go(e) {\n"
               "        Err(error) if is_dead_element_token(&error) => {\n"
               "            if FullPredicate::of_entry(entry).mask() == 0 { return Err(error); }\n"
               "            resolve_by_proof(adapter, &tokenless, deadline, lease)\n"
               "        }\n"
               "        Err(error) => Err(error),\n"
               "    }\n}\n"})
        if fires("G24"):
            raise SystemExit("self-test: G24 fired for a dead-token arm that checks FullPredicate")
        build({"crates/linux/src/input/mod.rs":
               "mod adapter;\nfn f(world: &W) { world.send_keysyms(&chunks, &mut gate, deadline); }\n"})
        if fires("G25"):
            raise SystemExit("self-test: G25 fired for a gate that answers on its own")
        build({"crates/linux/src/input/mod.rs":
               "mod adapter;\nfn f() { let mut gate = || Ok(()); deliver(&chunks, &mut gate); }\n"})
        if fires("G25"):
            raise SystemExit("self-test: G25 fired outside the physical delivery calls")
        build({"crates/linux/src/input/mod.rs":
               "mod adapter;\nfn f(world: &W) { world.send_pointer(kind, target, plan, gate, "
               "deadline_from(|| Ok(()))); }\n"})
        if fires("G25"):
            raise SystemExit("self-test: G25 fired for an unrelated nested closure")

    finally:
        cargo_packages = saved_cargo_packages
        SINGLE_IMPL_TRAIT_ALLOWLIST, PASSTHROUGH_ALLOWLIST = saved_shape
        CORE_OS_ALLOWLIST = saved
        LISTENER_ALLOWLIST = saved_listeners
        PROVIDERS_SOCKET_ALLOWLIST = saved_provider_sockets
        LINUX_RUNTIME_FILE_BUDGET, LINUX_RUNTIME_LINE_BUDGET = saved_budgets
        SESSION_ENV_ALLOWLIST, SESSION_BRANCH_ALLOWLIST, CONNECT_HOMES, G15_RESOLVE_IMPORT_BAN = saved_session
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    repo = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("--") else ".")
    if "--skip-self-test" not in sys.argv:
        self_test()
    errors = check(repo)
    for e in errors:
        print(e)
    if errors:
        print(f"architecture check failed: {len(errors)} violation(s)", file=sys.stderr)
        sys.exit(1)
    print("architecture check passed")


if __name__ == "__main__":
    main()
