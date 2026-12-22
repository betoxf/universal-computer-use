#!/usr/bin/env python3
"""Enforce the mechanical part of the editorial standard on agent-facing prose."""

from __future__ import annotations

import os
import re
import subprocess
import sys
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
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
BANNED = (
    "delve", "foster", "leverage", "utilize", "facilitate", "empower", "streamline",
    "cutting-edge", "paradigm shift", "game changer", "tapestry", "realm", "beacon",
    "multifaceted", "meticulous", "paramount", "transformative", "elevate", "embark",
    "supercharge", "ever-evolving", "seamless", "innovative",
)
FILLER = (
    "it's worth noting", "at the end of the day", "when it comes to", "at its core",
    "in today's world", "the reality is", "the truth is", "going forward",
    "let's dive in", "in order to",
)
BANNED_RE = re.compile(r"\b(" + "|".join(re.escape(word) for word in BANNED) + r")\b", re.IGNORECASE)
FILLER_RE = re.compile("|".join(re.escape(phrase) for phrase in FILLER), re.IGNORECASE)
CODE_RE = re.compile(r"`[^`\n]*`")
HEADING_RE = re.compile(r"^#{1,6}\s+(.*)$")
CLICK_RE = re.compile(r"\[click here\]", re.IGNORECASE)
GENERATED_START = "<!-- BEGIN:nextjs-agent-rules -->"
GENERATED_END = "<!-- END:nextjs-agent-rules -->"


def default_files(root: Path) -> list[Path]:
    files = [
        root / "AGENTS.md", root / "apps/docs/AGENTS.md", root / "CONTRIBUTING.md",
        root / "README.md", root / "CONCEPTS.md", root / ".github/PULL_REQUEST_TEMPLATE.md",
    ]
    files += sorted((root / "docs").glob("*.md"))
    files += sorted((root / ".agents/skills").rglob("*.md"))
    files += sorted((root / "skills").rglob("*.md"))
    files = [path for path in files if path.is_file()]
    try:
        result = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z", "--", "*.md", "*.mdx"],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return files
    if result.returncode != 0:
        return files
    tracked = {root / item for item in result.stdout.split("\0") if item}
    return [path for path in files if path in tracked]


def prose_lines(path: Path) -> list[tuple[int, str]]:
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    result: list[tuple[int, str]] = []
    fenced = False
    generated = False
    frontmatter = bool(lines and lines[0].strip() == "---")
    for number, line in enumerate(lines, 1):
        if frontmatter:
            if number > 1 and line.strip() == "---":
                frontmatter = False
            continue
        if line.strip().startswith("```"):
            fenced = not fenced
            continue
        if GENERATED_START in line:
            generated = True
            continue
        if GENERATED_END in line:
            generated = False
            continue
        if fenced or generated:
            continue
        result.append((number, CODE_RE.sub("", line)))
    return result


def check_file(path: Path) -> list[str]:
    errors: list[str] = []
    for number, line in prose_lines(path):
        for match in BANNED_RE.finditer(line):
            errors.append(f"{path}:{number}: banned word: {match.group(0)}")
        for match in FILLER_RE.finditer(line):
            errors.append(f"{path}:{number}: filler phrase: {match.group(0)}")
        if "\u2014" in line:
            errors.append(f"{path}:{number}: em dash")
        if CLICK_RE.search(line):
            errors.append(f"{path}:{number}: non-descriptive link text: click here")
        heading = HEADING_RE.match(line)
        if heading and heading.group(1).rstrip().endswith("."):
            errors.append(f"{path}:{number}: heading ends with a period")
    return errors


def check(root: Path) -> list[str]:
    errors: list[str] = []
    for path in default_files(root):
        errors.extend(check_file(path))
    return errors


def self_test() -> None:
    import tempfile

    with tempfile.TemporaryDirectory(prefix="agent-prose-") as temporary:
        path = Path(temporary) / "sample.md"
        path.write_text(
            "# Good\n\nWe delve into it. It's worth noting this — and [click here](x).\n"
            "\n```\nseamless\n```\n\n## Ends.\n",
            encoding="utf-8",
        )
        errors = "\n".join(check_file(path))
        for expected in ("banned word", "filler phrase", "em dash", "click here", "heading ends"):
            assert expected in errors, (expected, errors)

        root = Path(temporary)
        (root / "AGENTS.md").write_text("We delve into it.\n", encoding="utf-8")
        caller_index = root / "caller-index"
        previous_index = os.environ.get("GIT_INDEX_FILE")
        os.environ["GIT_INDEX_FILE"] = str(caller_index)
        try:
            with isolated_git_environment():
                subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
                subprocess.run(["git", "-C", str(root), "add", "AGENTS.md"], check=True)
                (root / "docs").mkdir()
                (root / "docs/ignored.md").write_text("We delve into it.\n", encoding="utf-8")
                repository_errors = "\n".join(check(root))
                assert "banned word" in repository_errors, repository_errors
                assert "ignored.md" not in repository_errors, repository_errors
                assert not caller_index.exists(), "self-test wrote the caller's git index"
        finally:
            if previous_index is None:
                os.environ.pop("GIT_INDEX_FILE", None)
            else:
                os.environ["GIT_INDEX_FILE"] = previous_index
    print("prose check self-test passed")


def main() -> None:
    if "--self-test" in sys.argv[1:]:
        self_test()
        return
    self_test()
    args = [arg for arg in sys.argv[1:] if not arg.startswith("-")]
    files = [Path(arg) for arg in args] if args else default_files(ROOT)
    errors: list[str] = []
    for path in files:
        errors.extend(check_file(path))
    if errors:
        print(f"prose check failed: {len(errors)} violation(s)", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        raise SystemExit(1)
    print("prose check passed")


if __name__ == "__main__":
    main()
