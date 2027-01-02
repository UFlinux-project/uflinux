#!/usr/bin/env python3
"""Audit every user-facing literal in the tree against a translation mechanism.

The coverage gate measures catalogues against templates, so a string that never
reaches a template is invisible to it: no catalogue can hold it and no locale can be
missing it. This script looks at the sources instead and asks the same question of
each sentence-length literal passed to a translation call: does some mechanism exist
that can show it to a user in their language? Three do, in this tree:

  * a gettext keyword listed in a po Makefile, and the msgid in the template it writes;
  * the package site's `tr(english, czech)` pairs, which are its whole dictionary;
  * the documentation and website generators, whose prose their own extractors walk.

C concatenates adjacent literals, so a `_()` call whose argument is written across
lines is joined before it is looked up; Rust does not, and there the first literal is
the whole argument.

Usage: localization-scope-audit.py [root] [--list]
"""
import importlib.util
import re
import sys
from collections import defaultdict
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "powrite", Path(__file__).with_name("localization-powrite.py"))
powrite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(powrite)

SKIP = ("/.git/", "/target/", "/node_modules/", "/gettext-0.26/", "/dist/", "/.astro/",
        "/tests/", "/test/")
ESCAPES = {"n": "\n", "t": "\t", "r": "\r", "\\": "\\", '"': '"', "'": "'"}
LITERAL = re.compile(r'([rL]*)"((?:[^"\\\n]|\\.)*)"')
PROSE = re.compile(r"\s")
# Two-argument tr(english, czech): the package site's inline dictionary.
PAIR = re.compile(r"\btr\s*\(\s*\"((?:[^\"\\]|\\.)*)\"\s*,\s*\"")


def unescape(text):
    """A C/Rust string body, as the bytes the compiler would put in the binary.

    Octal and hex escapes name bytes, so a UTF-8 source written as `\\342\\232\\254`
    decodes to one character here, the way gettext reads it out of the binary.
    """
    out = bytearray()
    i = 0
    while i < len(text):
        char = text[i]
        if char != "\\":
            out.extend(char.encode("utf-8"))
            i += 1
            continue
        nxt = text[i + 1: i + 2]
        if nxt == "u" and text[i + 2: i + 3] == "{":
            end = text.find("}", i)
            if end < 0:
                break
            try:
                out.extend(chr(int(text[i + 3:end], 16)).encode("utf-8"))
            except ValueError:
                out.extend(text[i:i + end + 1].encode("utf-8"))
            i = end + 1
        elif nxt == "x":
            out.append(int(text[i + 2:i + 4], 16))
            i += 4
        elif nxt in ESCAPES:
            out.extend(ESCAPES[nxt].encode("utf-8"))
            i += 2
        elif nxt in "01234567":
            digits = ""
            while len(digits) < 3 and text[i + 1 + len(digits): i + 2 + len(digits)] in "01234567":
                digits += text[i + 1 + len(digits)]
            out.append(int(digits, 8))
            i += 1 + len(digits)
        else:
            out.extend(text[i:i + 2].encode("utf-8"))
            i += 2
    return out.decode("utf-8", "replace")


def strip_comments(text, hash_comments=False):
    """Blank out comments so a commented-out call is not read as a live one."""
    out = []
    i, n = 0, len(text)
    while i < n:
        char = text[i]
        if char == '"':
            out.append(char)
            i += 1
            while i < n:
                if text[i] == "\\":
                    out.append(text[i:i + 2])
                    i += 2
                    continue
                out.append(text[i])
                i += 1
                if text[i - 1] == '"':
                    break
        elif text.startswith("//", i) or (hash_comments and text[i] == "#"):
            end = text.find("\n", i)
            i = n if end < 0 else end
        elif text.startswith("/*", i):
            end = text.find("*/", i + 2)
            i = n if end < 0 else end + 2
        else:
            out.append(char)
            i += 1
    return "".join(out)


def template_strings(root):
    known = set()
    for pot in sorted(root.rglob("*.pot")):
        _, body, _ = powrite.split_blocks(pot.read_text(errors="replace"))
        for block in body:
            key = powrite.block_id(block)
            if key and key[1]:
                known.add(key[1])
    return known


def keywords(root):
    words = set()
    for makefile in root.glob("**/Makefile"):
        if any(part in str(makefile) for part in SKIP):
            continue
        words |= set(re.findall(r"-k([A-Za-z_][A-Za-z0-9_]*)",
                                makefile.read_text(errors="replace")))
    return words


def argument(text, start, c_style):
    """The first literal of a call's argument, joined over C concatenation."""
    pieces = []
    position = start
    while True:
        match = LITERAL.match(text, position)
        if not match:
            break
        pieces.append(unescape(match.group(2)))
        position = match.end()
        if not c_style:
            break
        follow = text[position:position + 80]
        position += len(follow) - len(follow.lstrip())
        if not text[position:position + 1] == '"':
            break
    return "".join(pieces) if pieces else None


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    root = Path(args[0]) if args else Path("/root/UFlinux")
    known = template_strings(root)
    words = keywords(root)
    call = re.compile(r"(?:^|[^\w!?\"])(?:" + "|".join(sorted(map(re.escape, words)))
                      + r")\s*\(\s*\"")
    print(f"{len(known)} msgids across the templates, {len(words)} gettext keywords")
    checked = 0
    missing = defaultdict(list)
    for path in sorted(list(root.rglob("*.rs")) + list(root.rglob("*.c"))
                       + list(root.rglob("*.py")) + list(root.rglob("*.mjs"))):
        name = str(path)
        if any(part in name for part in SKIP):
            continue
        text = strip_comments(path.read_text(errors="replace"),
                              hash_comments=path.suffix == ".py")
        paired = {unescape(value) for value in PAIR.findall(text)}
        # A Rust file's unit tests sit in a #[cfg(test)] module at its end, and the
        # literals there are fixtures: HTML snippets and msgids a test asserts on, not
        # wording a user can be shown.
        tests = text.find("#[cfg(test)]")
        for match in call.finditer(text):
            if 0 <= tests < match.start():
                break
            value = argument(text, match.end() - 1, path.suffix == ".c")
            if not value or len(value) < 20 or not PROSE.search(value):
                continue
            checked += 1
            if value in known or value in paired:
                continue
            line = text[:match.start()].count("\n") + 1
            missing[str(path.relative_to(root))].append((line, value))
    total = sum(len(v) for v in missing.values())
    print(f"{checked} sentence-length literals in translation calls; "
          f"{total} reachable by no mechanism, in {len(missing)} files")
    if "--list" in sys.argv:
        for path in sorted(missing):
            for line, value in missing[path]:
                print(f"  {path}:{line}  {value[:70]!r}")
    return 1 if total else 0


if __name__ == "__main__":
    sys.exit(main())
