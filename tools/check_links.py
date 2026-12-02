#!/usr/bin/env python3
"""Checks the repository's Markdown files.

    python3 tools/check_links.py

A relative link must name a file that exists. A link that starts with / names a path from the
repository root, as on GitHub. Its #anchor must match a heading of that file, turned into an id
the way GitHub does it. Links with a scheme, such as https:, are not checked.
The k-th "## D<n>" heading of docs/decisions.md must be D<k>, so a repeated number, a gap, and a
number out of order all fail. A heading must have a blank line before it, unless it is line 1.
Prints every problem and exits 1 if there is one. Standard library only.
"""

import re
import subprocess
import sys
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The destination may be followed by a title in "", '', or ().
LINK = re.compile(r"""\[[^\]]*\]\(([^)\s]+)(?:\s+(?:"[^"]*"|'[^']*'|\([^)]*\)))?\s*\)""")
HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")


def markdown_files():
    # Without -z, git quotes a name with non-ASCII characters and escapes them as octal.
    out = subprocess.run(["git", "ls-files", "-z", "*.md"], cwd=ROOT, capture_output=True, text=True, check=True)
    return [ROOT / name for name in out.stdout.split("\0") if name]


def prose_lines(text):
    """Yields (line number, line) for each line outside fenced code."""
    fenced = False
    for number, line in enumerate(text.splitlines(), 1):
        if line.lstrip().startswith("```"):
            fenced = not fenced
            continue
        if not fenced:
            yield number, line


def slug(heading):
    # GitHub keeps the letters, marks, numbers, connector punctuation, spaces, and hyphens of the
    # heading's text, lowercases it, and turns each space into a hyphen.
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading).replace("`", "").lower()
    kept = "".join(c for c in text if c in " -" or unicodedata.category(c)[0] in "LMN" or unicodedata.category(c) == "Pc")
    return kept.replace(" ", "-")


def anchors(path):
    seen = {}
    out = set()
    for _, line in prose_lines(path.read_text()):
        match = HEADING.match(line)
        if not match:
            continue
        base = slug(match.group(2))
        count = seen.get(base, 0)
        seen[base] = count + 1
        out.add(base if count == 0 else f"{base}-{count}")
    return out


def main():
    problems, checked, cache = [], 0, {}
    for path in markdown_files():
        text = path.read_text()
        lines = text.splitlines()
        for number, line in prose_lines(text):
            where = f"{path.relative_to(ROOT)}:{number}"
            if HEADING.match(line) and number > 1 and lines[number - 2].strip():
                problems.append(f"{where}: no blank line before the heading")
            for target in LINK.findall(re.sub(r"`[^`]*`", "", line)):
                if re.match(r"[a-z]+:", target):
                    continue
                checked += 1
                file_part, _, anchor = target.partition("#")
                base = ROOT if file_part.startswith("/") else path.parent
                dest = (base / file_part.lstrip("/")).resolve() if file_part else path
                if not dest.exists():
                    problems.append(f"{where}: {target}: no such file")
                    continue
                if anchor:
                    if dest not in cache:
                        cache[dest] = anchors(dest) if dest.suffix == ".md" else set()
                    if anchor not in cache[dest]:
                        problems.append(f"{where}: {target}: no heading with id {anchor!r}")
    k = 0
    for number, line in prose_lines((ROOT / "docs/decisions.md").read_text()):
        if match := re.match(r"##\s+D(\d+)\b", line):
            k += 1
            if match[1] != str(k):
                problems.append(f"docs/decisions.md:{number}: D{match[1]} should be D{k}")
    for line in problems:
        print(line)
    print(f"{checked} relative links, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
