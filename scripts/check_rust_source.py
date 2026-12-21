#!/usr/bin/env python3
"""Enforce Rust source rules: 400-line cap, doc comments only, and stale_ref call-site count."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

LINE_LIMIT = 400
EXPECTED_STALE_REF = (3, 3)
TOKEN_RE = re.compile(r'(?:b|c)?r#*"|(?:b|c)?"|b?\'|//|/\*|\n')
CFG_TEST_RE = re.compile(r'#\[\s*cfg\s*\(\s*test\s*\)\s*\]')
IDENT_RE = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')
STALE_ADAPTER_RE = re.compile(r'\bAdapterError::stale_ref\s*\(')
STALE_APP_RE = re.compile(r'\bAppError::stale_ref\s*\(')
SEMI_ITEMS = {"use", "const", "static", "type"}
ITEM_PREFIXES = {"pub", "async", "unsafe", "extern", "default"}


def string_end(src, i):
    """Return the index past a Rust string, byte/C string, raw string, or char literal."""
    prev_ident = i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_")
    if src.startswith(("br", "cr"), i) or src.startswith("r", i):
        plen = 2 if src.startswith(("br", "cr"), i) else 1
        if not prev_ident:
            j = i + plen
            while j < len(src) and src[j] == "#":
                j += 1
            if j < len(src) and src[j] == '"':
                marker = '"' + "#" * (j - i - plen)
                end = src.find(marker, j + 1)
                return len(src) if end < 0 else end + len(marker)
    if src.startswith(('b"', 'c"'), i) or src.startswith('"', i):
        plen = 2 if src.startswith(('b"', 'c"'), i) else 1
        if plen == 1 or not prev_ident:
            j, esc = i + plen, False
            while j < len(src):
                ch = src[j]
                if esc:
                    esc = False
                elif ch == "\\":
                    esc = True
                elif ch == '"':
                    return j + 1
                j += 1
            return len(src)
    if src.startswith("b'", i) or src.startswith("'", i):
        plen = 2 if src.startswith("b'", i) else 1
        if (plen == 1 or not prev_ident) and i + plen < len(src):
            j = i + plen
            if src[j] == "\\":
                end = src.find("'", j + 2)
                return None if end < 0 or end - j > 12 else end + 1
            if src[j] != "'" and src.startswith("'", j + 1):
                return j + 2
    return None


def scan_rust(src):
    """Lex Rust source into (forbidden_comments, masked_source, generated_in_header_comment)."""
    findings, masked, generated = [], [], False
    i, line, has_code = 0, 1, False
    while i < len(src):
        m = TOKEN_RE.search(src, i)
        if m is None:
            masked.append(src[i:])
            break
        chunk = src[i : m.start()]
        masked.append(chunk)
        has_code = has_code or bool(chunk.strip())
        i = m.start()
        end = string_end(src, i)
        if end is not None:
            seg = src[i:end]
            masked.append("\n" * seg.count("\n"))
            line += seg.count("\n")
            has_code = bool(seg.rsplit("\n", 1)[-1].strip()) if "\n" in seg else True
            i = end
        elif src.startswith("//", i):
            nl = src.find("\n", i + 2)
            stop = len(src) if nl < 0 else nl
            if line <= 5 and "@generated" in src[i:stop]:
                generated = True
            if not (src.startswith("//!", i) or (src.startswith("///", i) and not src.startswith("////", i))):
                findings.append((line, "end-of-line comment" if has_code else "non-doc line comment"))
            if nl < 0:
                break
            i = nl
        elif src.startswith("/*", i):
            j, depth = i + 2, 1
            while j < len(src) and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            seg = src[i:j]
            if line <= 5 and "@generated" in seg:
                generated = True
            is_doc = src.startswith("/*!", i) or (
                src.startswith("/**", i) and not src.startswith("/***", i) and not src.startswith("/**/", i)
            )
            if not is_doc:
                findings.append((line, "block comment"))
            masked.append("\n" * seg.count("\n"))
            line += seg.count("\n")
            has_code = False if "\n" in seg else has_code
            i = j
        else:
            ch = src[i]
            masked.append(ch)
            if ch == "\n":
                line, has_code = line + 1, False
            elif not ch.isspace():
                has_code = True
            i += 1
    return findings, "".join(masked), generated


def skip_balanced(src, i, open_ch, close_ch):
    """Advance past a balanced delimiter pair starting at open_ch."""
    depth = 0
    while i < len(src):
        ch, i = src[i], i + 1
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                break
    return i


def leading_keyword(src, i):
    """Return the Rust item keyword after visibility and qualifier prefixes."""
    while i < len(src):
        while i < len(src) and src[i].isspace():
            i += 1
        m = IDENT_RE.match(src, i)
        if not m:
            return None
        word, i = m.group(0), m.end()
        if word == "pub":
            while i < len(src) and src[i].isspace():
                i += 1
            if i < len(src) and src[i] == "(":
                i = skip_balanced(src, i, "(", ")")
        elif word == "const":
            j = i
            while j < len(src) and src[j].isspace():
                j += 1
            nxt = IDENT_RE.match(src, j)
            if not (nxt and nxt.group(0) in ("fn", "unsafe", "extern")):
                return "const"
        elif word not in ITEM_PREFIXES:
            return word
    return None


def strip_cfg_test(masked):
    """Remove items directly annotated with #[cfg(test)] from masked Rust source."""
    out, cur, n = [], 0, len(masked)
    while cur < n:
        m = CFG_TEST_RE.search(masked, cur)
        if not m:
            out.append(masked[cur:])
            break
        out.append(masked[cur : m.start()])
        i = m.end()
        while i < n:
            while i < n and masked[i].isspace():
                i += 1
            if masked.startswith("#[", i):
                i = skip_balanced(masked, i + 1, "[", "]")
            else:
                break
        kw = leading_keyword(masked, i)
        p = b = a = br = 0
        while i < n:
            ch = masked[i]
            prev = masked[i - 1] if i else ""
            nxt = masked[i + 1] if i + 1 < n else ""
            if ch == "(":
                p += 1
            elif ch == ")":
                p = max(0, p - 1)
            elif ch == "[":
                b += 1
            elif ch == "]":
                b = max(0, b - 1)
            elif kw in SEMI_ITEMS:
                if ch == "{":
                    br += 1
                elif ch == "}":
                    br = max(0, br - 1)
                elif ch == ";" and p == b == br == 0:
                    i += 1
                    break
            elif ch == "<" and p == b == 0 and nxt not in ("=", "<") and prev not in ("-", "=", "<"):
                a += 1
            elif ch == ">" and p == b == 0 and a > 0 and prev not in ("-", "="):
                a -= 1
            elif ch == "{":
                i = skip_balanced(masked, i, "{", "}")
                if p == b == a == 0:
                    break
                continue
            elif ch == ";" and p == b == a == 0:
                i += 1
                break
            i += 1
        cur = i
    return "".join(out)


def validate_path(root, rel):
    """Reject symlinks, path escapes, and non-regular files; return (Path|None, error|None)."""
    cur = root
    for part in Path(rel).parts:
        cur = cur / part
        if cur.is_symlink():
            return None, f"{rel}: symlinked Rust source paths are forbidden"
    if not cur.exists():
        return None, None
    try:
        resolved = cur.resolve(strict=True)
        resolved.relative_to(root)
    except (OSError, ValueError) as err:
        return None, f"{rel}: invalid source path ({err})"
    return (resolved, None) if resolved.is_file() else (None, f"{rel}: expected regular file")


def self_test():
    """Verify comment, generated, stale_ref, and symlink rules on synthetic inputs."""
    assert scan_rust("a\nb\nc\nd\n// @generated\n")[2] is True
    assert scan_rust('let s = r#"\n// @generated\n"#;\n')[2] is False
    assert scan_rust('/// doc\nlet c = cr#"// text"#;\nlet q = \'"\';\n/** /* nested */ */\n')[0] == []
    bad = '//// four\n/*** three */\n/**/\nlet x = cr#"a"#; // eol\nfn f<\'a>() {} // life\n'
    assert [ln for ln, _ in scan_rust(bad)[0]] == [1, 2, 3, 4, 5]
    sample = (
        '#[cfg(test)] const T: bool = 1 < 2;\n'
        '#[cfg(test)] use a::{b, c};\n'
        '#[cfg(test)] fn arr() -> [u8; (1 < 2) as usize] { let _ = AdapterError::stale_ref("@e"); [0] }\n'
        '#[cfg(test)] fn g<const N: usize = { 1 }>() { let _ = AppError::stale_ref("@e"); }\n'
        'fn prod() { AdapterError::stale_ref("@s:e1"); AppError::stale_ref("@s:e2"); }\n'
    )
    prod = strip_cfg_test(scan_rust(sample)[1])
    assert (len(STALE_ADAPTER_RE.findall(prod)), len(STALE_APP_RE.findall(prod))) == (1, 1)

    class Link:
        def __truediv__(self, _): return self
        def is_symlink(self): return True

    assert validate_path(Link(), "x.rs")[1] is not None
    with tempfile.TemporaryDirectory() as d:
        r = Path(d).resolve()
        (r / "a.rs").write_text("fn a(){}\n")
        try:
            (r / "b.rs").symlink_to(r / "a.rs")
        except (OSError, NotImplementedError):
            pass
        else:
            assert validate_path(r, "b.rs")[1] is not None


def main():
    """Run self-tests, then check tracked and untracked non-ignored .rs files."""
    self_test()
    root = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent
    raw = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.rs"],
        cwd=root,
    )
    failures, adapter_calls, app_calls = [], 0, 0
    for rel in sorted({p.decode("utf-8") for p in raw.split(b"\0") if p}):
        path, err = validate_path(root, rel)
        if err:
            failures.append(err)
            continue
        if not path:
            continue
        src = path.read_text(encoding="utf-8")
        findings, masked, generated = scan_rust(src)
        if not generated:
            lines = len(src.splitlines()) if src else 0
            if lines > LINE_LIMIT:
                failures.append(f"{rel}: {lines} lines (limit {LINE_LIMIT})")
            failures.extend(f"{rel}:{ln}: {kind}s are forbidden" for ln, kind in findings)
        if rel.startswith(("crates/", "src/")) and "stale_ref" in masked and not rel.endswith("_tests.rs"):
            prod = strip_cfg_test(masked)
            adapter_calls += len(STALE_ADAPTER_RE.findall(prod))
            app_calls += len(STALE_APP_RE.findall(prod))
    if (adapter_calls, app_calls) != EXPECTED_STALE_REF:
        failures.append(
            f"stale_ref call-site count mismatch: {adapter_calls}/{app_calls} "
            f"(expected {EXPECTED_STALE_REF[0]}/{EXPECTED_STALE_REF[1]})"
        )
    if failures:
        print("\n".join(failures), file=sys.stderr)
        raise SystemExit(1)
    print(f"OK: Rust source rules passed (<= {LINE_LIMIT} lines, doc comments only, stale_ref {adapter_calls}/{app_calls})")


if __name__ == "__main__":
    main()
