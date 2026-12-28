#!/usr/bin/env python3
"""Validate agent-facing documentation: budgets, path references, links, and docs-site contracts."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BUDGETS = {"AGENTS.md": 1800, "apps/docs/AGENTS.md": 3600}
DOC_ROOTS = ("crates/", "src/", "skills/", "tests/", "docs/", "scripts/", "apps/docs/", "benchmarks/", "probes/", ".github/", ".agents/")
APP_ROOTS = ("app/", "components/", "lib/", "content/", "geistdocs.tsx", "proxy.ts", "source.config.ts", "next.config", "package.json")
SKIP_PATH_PREFIXES = ("http://", "https://", "mailto:", "node_modules/", ".source/", ".next/", "--", "@", "~", "$", "/")
LINK_RE = re.compile(r"\[[^\]]*\]\(([^)]+)\)")
CODE_RE = re.compile(r"`([^`\n]+)`")
HEADING_RE = re.compile(r"^#{1,6} .*\.$")
MATCHER_ENTRY_RE = re.compile(r'"((?:[^"\\]|\\.)*)"')
PROXY_EXCLUDED_PATHS = ("/api", "/api/health", "/desktop/api/elements", "/desktop/favicon.ico")
PROXY_ROUTED_PATHS = ("/desktop", "/desktop/tools", "/en/desktop/tools")


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


GIT_REPOSITORY_ENV = (
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
)


@contextmanager
def isolated_git_environment():
    """Keep fixture git commands out of the caller's repository and index."""
    saved = {key: os.environ.pop(key) for key in GIT_REPOSITORY_ENV if key in os.environ}
    try:
        yield
    finally:
        os.environ.update(saved)


def tracked_markdown(root: Path) -> set[Path] | None:
    """Return tracked Markdown files, or None outside a git checkout."""
    try:
        result = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z", "--", "*.md", "*.mdx"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return None
    if result.returncode != 0:
        return None
    return {root / item for item in result.stdout.split("\0") if item}


def repository_files(root: Path, files: list[Path]) -> list[Path]:
    tracked = tracked_markdown(root)
    if tracked is None:
        return files
    return [path for path in files if path in tracked]


def heading_periods(text: str) -> list[int]:
    """Line numbers of headings ending in a period, outside fences and frontmatter."""
    found: list[int] = []
    fenced = False
    frontmatter = bool(text.startswith("---"))
    for number, line in enumerate(text.splitlines(), 1):
        if frontmatter:
            if number > 1 and line.strip() == "---":
                frontmatter = False
            continue
        if line.strip().startswith("```"):
            fenced = not fenced
            continue
        if not fenced and HEADING_RE.match(line):
            found.append(number)
    return found


def code_spans(text: str) -> list[str]:
    return [match.group(1).strip().rstrip(".,;:)") for match in CODE_RE.finditer(text)]


def normalize_path_token(token: str) -> str | None:
    if not token or any(char.isspace() for char in token):
        return None
    if token.startswith(SKIP_PATH_PREFIXES):
        return None
    if any(char in token for char in "<>|{}"):
        return None
    if "[" in token and "]" not in token:
        return None
    return token.split("#", 1)[0] or None


def check_paths(root: Path, relative: str, bases: tuple[Path, ...], errors: list[str]) -> None:
    text = read(root / relative)
    for token in code_spans(text):
        token = normalize_path_token(token)
        if token is None:
            continue
        if not token.startswith(DOC_ROOTS + APP_ROOTS):
            continue
        pattern = re.sub(r"\[[^\]]*\]", "*", token).replace("...", "*")
        if not any(list(base.glob(pattern)) for base in bases):
            errors.append(f"{relative}: path does not exist: {token}")


def check_budget(root: Path, errors: list[str]) -> None:
    for relative, limit in BUDGETS.items():
        path = root / relative
        if not path.exists():
            errors.append(f"{relative}: missing")
            continue
        size = len(path.read_bytes())
        if size > limit:
            errors.append(f"{relative}: {size} bytes exceeds the {limit}-byte budget")


def check_links(root: Path, errors: list[str]) -> None:
    files = [root / "README.md", root / "CONTRIBUTING.md", root / "AGENTS.md", root / "apps/docs/AGENTS.md"]
    files += sorted((root / "docs").rglob("*.md"))
    files += sorted((root / "apps/docs/content/docs").rglob("*.mdx"))
    for path in repository_files(root, files):
        if not path.is_file():
            continue
        for match in LINK_RE.finditer(read(path)):
            raw = match.group(1).strip()
            target = raw.split("#", 1)[0]
            if not target or target.startswith(("http://", "https://", "mailto:", "/", "tel:")):
                continue
            if not (path.parent / target).exists():
                errors.append(f"{path.relative_to(root)}: broken link: {raw}")


def check_content_tree(root: Path, errors: list[str]) -> None:
    docs = root / "apps/docs/content/docs"
    if not docs.is_dir():
        errors.append("apps/docs/content/docs: missing")
        return
    for page in repository_files(root, sorted(docs.rglob("*.mdx"))):
        text = read(page)
        if not text.startswith("---"):
            errors.append(f"{page.relative_to(root)}: missing frontmatter")
            continue
        end = text.find("\n---", 3)
        frontmatter = text[3:end] if end >= 0 else ""
        for field in ("title:", "description:"):
            if field not in frontmatter:
                errors.append(f"{page.relative_to(root)}: frontmatter has no {field[:-1]}")
    for meta in sorted(docs.rglob("meta.json")):
        try:
            pages = json.loads(read(meta)).get("pages", [])
        except (OSError, ValueError) as error:
            errors.append(f"{meta.relative_to(root)}: invalid JSON ({error})")
            continue
        folder = meta.parent
        listed = set()
        for entry in pages:
            if entry == "..." or entry.startswith("---"):
                continue
            if entry.startswith("..."):
                if not (folder / entry[3:]).is_dir():
                    errors.append(f"{meta.relative_to(root)}: missing directory entry {entry}")
                continue
            listed.add(entry)
            if not (folder / f"{entry}.mdx").exists() and not (folder / entry).is_dir():
                errors.append(f"{meta.relative_to(root)}: missing page entry {entry}")
        for page in folder.glob("*.mdx"):
            if page.stem != "index" and page.stem not in listed:
                errors.append(f"{meta.relative_to(root)}: page {page.name} is not listed")


def matcher_patterns(text: str) -> list[str]:
    """Returns the matcher entries a Next.js proxy file declares."""
    patterns: list[str] = []
    for match in re.finditer(r"matcher:\s*", text):
        index = match.end()
        if text[index:index + 1] != "[":
            line_end = text.find("\n", index)
            patterns += MATCHER_ENTRY_RE.findall(text[index:line_end if line_end >= 0 else len(text)])
            continue
        depth = 0
        while index < len(text):
            if text[index] == "[":
                depth += 1
            elif text[index] == "]":
                depth -= 1
                if depth == 0:
                    break
            index += 1
        patterns += MATCHER_ENTRY_RE.findall(text[match.end():index])
    return patterns


def check_matcher(relative: str, text: str, errors: list[str]) -> None:
    """Checks the proxy matcher routes documentation paths and excludes both API trees.

    Matches real paths rather than searching for a pattern substring, so dropping an
    alternative is caught even when a longer alternative still contains its text.
    """
    patterns = matcher_patterns(text)
    if not patterns:
        errors.append(f"{relative}: matcher is missing")
        return
    for pattern in patterns:
        try:
            compiled = re.compile(pattern)
        except re.error as error:
            errors.append(f"{relative}: matcher is not a valid pattern ({error})")
            continue
        for path in PROXY_EXCLUDED_PATHS:
            if compiled.match(path):
                errors.append(f"{relative}: matcher must exclude {path}")
        for path in PROXY_ROUTED_PATHS:
            if not compiled.match(path):
                errors.append(f"{relative}: matcher must route {path} to the proxy")


def check_docs_site(root: Path, errors: list[str]) -> None:
    config = root / "apps/docs/next.config.mjs"
    if not config.exists():
        errors.append("apps/docs/next.config.mjs: missing")
    else:
        text = read(config)
        for needle in ("createGeistdocs(", "cacheComponents: true", "partialPrefetching: true"):
            if needle not in text:
                errors.append(f"apps/docs/next.config.mjs: missing {needle}")
    proxy = root / "apps/docs/proxy.ts"
    if not proxy.exists():
        errors.append("apps/docs/proxy.ts: missing")
    else:
        check_matcher("apps/docs/proxy.ts", read(proxy), errors)
    for path in sorted((root / "apps/docs").rglob("*")):
        if not path.is_file() or "node_modules" in path.parts or ".next" in path.parts:
            continue
        if path.suffix not in {".ts", ".tsx", ".mjs", ".js"}:
            continue
        text = read(path)
        if "@vercel/geistdocs/dist" in text:
            errors.append(f"{path.relative_to(root)}: deep import from @vercel/geistdocs/dist")
        if re.search(r"export const (dynamic|revalidate|fetchCache)", text):
            errors.append(f"{path.relative_to(root)}: route-level cache export")
    agent = root / "apps/docs/AGENTS.md"
    if agent.exists() and "BEGIN:nextjs-agent-rules" not in read(agent):
        errors.append("apps/docs/AGENTS.md: generated Next.js agent block is missing")


def check_skills(root: Path, errors: list[str]) -> None:
    files = list((root / "skills").glob("*/SKILL.md")) + list((root / ".agents/skills").glob("*/SKILL.md"))
    for skill in repository_files(root, sorted(files)):
        text = read(skill)
        if not text.startswith("---"):
            errors.append(f"{skill.relative_to(root)}: missing frontmatter")
            continue
        end = text.find("\n---", 3)
        frontmatter = text[3:end] if end >= 0 else ""
        name = re.search(r"^name:\s*(.+)$", frontmatter, re.MULTILINE)
        if not name or name.group(1).strip() != skill.parent.name:
            errors.append(f"{skill.relative_to(root)}: name must match directory")
        if not re.search(r"^description:\s*\S", frontmatter, re.MULTILINE):
            errors.append(f"{skill.relative_to(root)}: description is empty")


def check_headings(root: Path, errors: list[str]) -> None:
    files = [root / "AGENTS.md", root / "apps/docs/AGENTS.md", root / "CONTRIBUTING.md", root / "README.md"]
    files += sorted((root / "docs").glob("*.md"))
    files += sorted((root / "skills").rglob("*.md"))
    files += sorted((root / ".agents/skills").rglob("*.md"))
    for path in repository_files(root, files):
        if path.is_file():
            for line in heading_periods(read(path)):
                errors.append(f"{path.relative_to(root)}:{line}: heading ends with a period")


def check_referenced_paths(root: Path, errors: list[str]) -> None:
    files = [
        root / "docs/releasing.md",
        root / "CONTRIBUTING.md",
    ]
    files += sorted((root / "docs/solutions").rglob("*.md"))
    for path in repository_files(root, files):
        if not path.is_file():
            continue
        for token in code_spans(read(path)):
            token = re.sub(r":\d+(?:-\d+)?$", "", token)
            if not token.startswith(DOC_ROOTS) or any(char.isspace() for char in token):
                continue
            if any(char in token for char in "<>|{}"):
                continue
            pattern = re.sub(r"\[[^\]]*\]", "*", token.split("#", 1)[0]).replace("...", "*")
            if pattern and not list(root.glob(pattern)):
                errors.append(f"{path.relative_to(root)}: referenced path does not exist: {token}")


def check(root: Path) -> list[str]:
    errors: list[str] = []
    check_budget(root, errors)
    check_paths(root, "AGENTS.md", (root,), errors)
    check_paths(root, "apps/docs/AGENTS.md", (root, root / "apps/docs"), errors)
    check_links(root, errors)
    check_content_tree(root, errors)
    check_docs_site(root, errors)
    check_skills(root, errors)
    check_referenced_paths(root, errors)
    check_headings(root, errors)
    return errors


def write(root: Path, relative: str, text: str) -> None:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def self_test() -> None:
    import tempfile

    with tempfile.TemporaryDirectory(prefix="agent-docs-") as temporary:
        root = Path(temporary)
        write(root, "AGENTS.md", "# A\n\nUse `scripts/missing.py`.\n")
        write(root, "apps/docs/AGENTS.md", "# A\n\n<!-- BEGIN:nextjs-agent-rules -->\n")
        write(root, "apps/docs/next.config.mjs", "createGeistdocs()\n")
        matcher = (
            "/((?!vc-ap-[^/]+/|desktop/api(?:/|$)|desktop/favicon.ico|desktop/diagrams/"
            "|api(?:/|$)|_next/static|_next/image|favicon.ico|sitemap.xml|robots.txt).*)"
        )
        write(root, "apps/docs/proxy.ts", f'export const config = {{ matcher: ["{matcher}"] }};\n')
        write(root, "README.md", "[gone](missing.md)\n")
        write(root, "CONTRIBUTING.md", "# C\n")
        write(root, "docs/a.md", "# A\n")
        write(root, "docs/guide.md", "# Guide\n\n[root](CONTRIBUTING.md) [up](../CONTRIBUTING.md)\n")
        write(root, "skills/x/SKILL.md", "---\nname: y\ndescription: d\n---\n")
        write(root, ".agents/skills/z/SKILL.md", "---\nname: z\ndescription: d\n---\n")
        write(root, "apps/docs/content/docs/meta.json", '{"pages":["a"]}')
        write(root, "apps/docs/content/docs/a.mdx", "# A\n")
        write(root, "apps/docs/content/docs/b.mdx", "---\ntitle: B\ndescription: B\n---\n")
        write(root, "docs/solutions/lesson.md", "# Lesson\n\nSee `crates/missing.rs`.\n")
        write(root, "docs/ends.md", "## Ends.\n")
        write(root, "docs/fenced.md", "```bash\n# Install the CLI.\n```\n")
        caller_index = root / "caller-index"
        previous_index = os.environ.get("GIT_INDEX_FILE")
        os.environ["GIT_INDEX_FILE"] = str(caller_index)
        try:
            with isolated_git_environment():
                subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
                subprocess.run(["git", "-C", str(root), "add", "."], check=True)
                write(root, "docs/ignored.md", "# Ignored.\n\n[gone](missing.md)\n")
                errors = "\n".join(check(root))
                for expected in ("path does not exist", "broken link", "missing frontmatter", "page b.mdx is not listed", "name must match", "referenced path does not exist"):
                    assert expected in errors, (expected, errors)
                assert errors.count("heading ends with a period") == 1, errors
                assert "docs/guide.md: broken link: CONTRIBUTING.md" in errors, errors
                assert "broken link: ../CONTRIBUTING.md" not in errors, errors
                assert "ignored.md" not in errors, errors
                assert not any("matcher" in error for error in errors), errors
                without_top_level_api = matcher.replace("|api(?:/|$)", "", 1)
                assert without_top_level_api != matcher
                write(root, "apps/docs/proxy.ts", f'export const config = {{ matcher: ["{without_top_level_api}"] }};\n')
                assert "api(?:/|$)" in read(root / "apps/docs/proxy.ts")
                regressed = "\n".join(check(root))
                assert "matcher must exclude /api" in regressed, regressed
                assert not caller_index.exists(), "self-test wrote the caller's git index"
        finally:
            if previous_index is None:
                os.environ.pop("GIT_INDEX_FILE", None)
            else:
                os.environ["GIT_INDEX_FILE"] = previous_index
    print("agent docs check self-test passed")


def main() -> None:
    if "--self-test" in sys.argv[1:]:
        self_test()
        return
    self_test()
    errors = check(ROOT)
    if errors:
        print(f"agent docs check failed: {len(errors)} violation(s)", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        raise SystemExit(1)
    print("agent docs check passed")


if __name__ == "__main__":
    main()
