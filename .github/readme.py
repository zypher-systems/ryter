#!/usr/bin/env python3
"""Build .github/README.md, the README GitHub shows for this repository.

The repository lives on codevault; GitHub has a mirror of it. GitHub shows
.github/README.md in place of README.md, so the mirror's page can say where
the project is: this is README.md with a line saying so at the top, and with
every relative link and image made a full address on codevault (GitHub would
read them from .github/, where they don't lead anywhere).

Edit README.md, never .github/README.md, then run this. CI runs it with
--check and fails when the copy is out of date.

    python3 .github/readme.py          write .github/README.md
    python3 .github/readme.py --check  fail if it isn't what README.md makes
"""

import os
import posixpath
import re
import sys
from urllib.parse import quote

# Where the project lives.
HOME = "https://codevault.sh/zypher-systems/Ryter"

NAME = HOME.rstrip("/").rsplit("/", 1)[-1]
WHERE = HOME.split("://", 1)[-1]
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.path.join(ROOT, "README.md")
TARGET = os.path.join(ROOT, ".github", "README.md")

IMAGE = re.compile(r"\.(png|jpe?g|gif|svg|webp|avif|ico)$", re.I)
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
# [text](target "title") and ![alt](target), one level of brackets inside
# the text, as a badge's [![alt](image)](link) has.
LINK = re.compile(r"(!?)\[((?:[^\[\]]|\[[^\]]*\])*)\]\(\s*(<[^>]*>|[^)\s]+)((?:\s+(?:\"[^\"]*\"|'[^']*'))?)\s*\)")
REFDEF = re.compile(r"^( {0,3}\[[^\]]+\]:\s*)(<[^>]*>|\S+)(.*)$")
ATTR = re.compile(r"\b(src|href|srcset)=([\"'])(.*?)\2", re.I)


def address(target, image):
    """A link's target as a full address on codevault; others unchanged."""
    if re.match(r"^[a-z][a-z0-9+.-]*:", target, re.I) or target.startswith(("//", "#")):
        return target
    path, frag = (target.split("#", 1) + [""])[:2]
    frag = "#" + frag if frag else ""
    path, query = (path.split("?", 1) + [""])[:2]
    query = "?" + query if query else ""
    path = posixpath.normpath(path.lstrip("/")) if path.strip("/") else ""
    if path in ("", "."):
        return HOME + query + frag
    if path.startswith(".."):
        return target
    where = quote(path)
    if image or IMAGE.search(path):
        return f"{HOME}/raw/HEAD/{where}{query}"
    kind = "tree" if os.path.isdir(os.path.join(ROOT, path)) else "blob"
    return f"{HOME}/{kind}/{where}{query}{frag}"


def links(text):
    """Every relative link and image in a stretch of Markdown, made full."""

    def link(m):
        target = m.group(3)
        bare = target[1:-1] if target.startswith("<") else target
        return f"{m.group(1)}[{LINK.sub(link, m.group(2))}]({address(bare, m.group(1) == '!')}{m.group(4)})"

    def attr(m):
        name, q, value = m.group(1), m.group(2), m.group(3)
        if name.lower() == "srcset":
            value = ", ".join(" ".join([address(p.split()[0], True)] + p.split()[1:]) for p in value.split(",") if p.strip())
        else:
            value = address(value, name.lower() == "src")
        return f"{name}={q}{value}{q}"

    return ATTR.sub(attr, LINK.sub(link, text))


def outside_code(line):
    """A line's links made full, its inline code left alone: each code span
    stands aside as a placeholder while the links are read, so code in a
    link's text (a [`file`](file) link) still counts and code that only
    looks like a link doesn't."""
    spans = []

    def aside(m):
        spans.append(m.group(0))
        return f"\x00{len(spans) - 1}\x00"

    # A span opens and closes with backtick runs of one length (CommonMark).
    masked = links(re.sub(r"(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)", aside, line))
    return re.sub(r"\x00(\d+)\x00", lambda m: spans[int(m.group(1))], masked)


def build(readme):
    out, fence = [], None
    for line in readme.splitlines(keepends=True):
        m = FENCE.match(line)
        if fence:
            if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence):
                fence = None
            out.append(line)
            continue
        if m:
            fence = m.group(1)
            out.append(line)
            continue
        ref = REFDEF.match(line.rstrip("\n"))
        if ref:
            target = ref.group(2).strip("<>")
            out.append(ref.group(1) + address(target, False) + ref.group(3) + line[len(line.rstrip("\n")):])
            continue
        out.append(outside_code(line))
    head = (
        "<!-- Made from README.md by .github/readme.py: edit README.md, then run python3 .github/readme.py. -->\n\n"
        f"> **{NAME} lives on [{WHERE}]({HOME}).** This is a mirror; the code, releases and issues are there.\n\n"
    )
    return head + "".join(out)


def main():
    with open(SOURCE, encoding="utf-8") as f:
        made = build(f.read())
    if "--check" in sys.argv[1:]:
        try:
            with open(TARGET, encoding="utf-8") as f:
                have = f.read()
        except FileNotFoundError:
            have = None
        if have != made:
            print(".github/README.md isn't what README.md makes: run python3 .github/readme.py and commit it.", file=sys.stderr)
            return 1
        return 0
    os.makedirs(os.path.dirname(TARGET), exist_ok=True)
    with open(TARGET, "w", encoding="utf-8") as f:
        f.write(made)
    return 0


if __name__ == "__main__":
    sys.exit(main())
