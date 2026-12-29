#!/usr/bin/env python3
"""Translations too short to be a translation of their message, judged in their own script.

A fill pass that truncated a row leaves the first letters of the intended
sentence behind: `{`, `c`, `o` for `{count} update is available`. `msgfmt`
accepts those, `msgcmp` counts them as translated, and the coverage tool is
satisfied, so the fragment is printed at the user instead of the sentence.

Length alone cannot see the damage, because the right length depends on the
script: Chinese and Japanese answer a long English label in three characters,
Khmer and Burmese expand it. The script therefore measures, over the whole
tree, how long a message of a given length is in a given script, and reports
the rows that fall far below their own script's norm.

This is an audit, not a gate. Documentation fragments and hardware labels are
legitimately short, so the reading is a list to read through, and the budget
option exists so it can become a gate once the list is empty.

    python3 scripts/localization-truncation-audit.py --max-short 704 .
"""
import argparse
import collections
import signal
import statistics
import sys
from pathlib import Path

RANGES = [
    ("latin", 0x0041, 0x024F), ("latin", 0x1E00, 0x1EFF),
    ("cyrillic", 0x0400, 0x04FF),
    ("arabic", 0x0600, 0x06FF), ("hebrew", 0x0590, 0x05FF),
    ("greek", 0x0370, 0x03FF), ("armenian", 0x0530, 0x058F),
    ("devanagari", 0x0900, 0x097F), ("bengali", 0x0980, 0x09FF),
    ("gurmukhi", 0x0A00, 0x0A7F), ("gujarati", 0x0A80, 0x0AFF),
    ("odia", 0x0B00, 0x0B7F), ("tamil", 0x0B80, 0x0BFF),
    ("telugu", 0x0C00, 0x0C7F), ("kannada", 0x0C80, 0x0CFF),
    ("malayalam", 0x0D00, 0x0D7F), ("sinhala", 0x0D80, 0x0DFF),
    ("thai", 0x0E00, 0x0E7F), ("lao", 0x0E80, 0x0EFF),
    ("tibetan", 0x0F00, 0x0FFF), ("myanmar", 0x1000, 0x109F),
    ("georgian", 0x10A0, 0x10FF), ("ethiopic", 0x1200, 0x137F),
    ("khmer", 0x1780, 0x17FF), ("cherokee", 0x13A0, 0x13FF),
    ("han", 0x4E00, 0x9FFF), ("kana", 0x3040, 0x30FF),
    ("hangul", 0xAC00, 0xD7AF),
]

# Scripts that answer English in far fewer characters than the ratio test assumes.
COMPACT = {"han", "kana", "hangul", "none"}


def script(text):
    """The script a translation is written in, decided by its own letters."""
    tally = collections.Counter()
    for ch in text:
        o = ord(ch)
        for name, lo, hi in RANGES:
            if lo <= o <= hi:
                tally[name] += 1
                break
    return tally.most_common(1)[0][0] if tally else "none"


def domain(p):
    s = str(p)
    for marker, name in (("aports/uflinux-install/", "install-cli"),
                         ("docs/", "docs"), ("webpage/", "webpage"),
                         ("uflinux-hardinfo2-gtk4", "hardinfo2"),
                         ("store/", "software"), ("uflinux-files/", "files"),
                         ("uflinux-webbrowser/", "webbrowser")):
        if marker in s:
            return name
    # Nothing matched. This script is also copied into the application repositories,
    # where none of the markers above appear, so say which repository and which po
    # subdirectory the row came from rather than claiming a settings domain that the
    # catalog belongs to.
    parts = Path(s).parts
    repo = parts[0] if parts else "catalogs"
    sub = p.parent.name if p.parent.name != "po" else ""
    return f"{repo}/{sub}" if sub else repo


def parse_entries(path):
    """(msgid, msgid_plural, [msgstr...]) for every non-obsolete entry."""
    out = []

    forms = []
    for block in path.read_text().split("\n\n"):
        lines = [l for l in block.split("\n") if not l.startswith("#")]
        strings = []
        keyword = None
        msgid_plural = None
        got = False
        for line in lines:
            if line.startswith("msgid_plural"):
                msgid_plural = True
            if not (line.startswith("msgid") or line.startswith("msgstr")):
                continue
            if keyword == "msgid":
                strings.append(line)
            keyword = "msgid" if line.startswith("msgid") else "msgstr"
            if keyword == "msgstr":
                got = True
        if not got:
            continue
        # Reassemble each quoted value, then take msgid and msgstr in order.
        values = []
        current = None
        for line in lines:
            if line.startswith(("msgid", "msgstr")):
                if current is not None:
                    values.append("".join(current))
                current = []
                body = line.split(" ", 1)[1].strip() if " " in line else ""
                if body:
                    current.append(body)
            elif line.startswith('"') and current is not None:
                current.append(line.strip())
        if current is not None:
            values.append("".join(current))
        if len(values) < 2:
            continue
        msgid = unquote(values[0])
        rest = [unquote(v) for v in values[1:]]
        if msgid_plural:
            rest = rest[1:]
        if msgid and any(v.strip() for v in rest):
            out.append((msgid, msgid_plural, rest))
    return out


def unquote(quoted):
    out = []
    for part in _quoted(quoted):
        text = part[1:-1]
        text = text.replace("\\n", "\n").replace("\\t", "\t").replace("\\r", "\r")
        out.append(text.replace('\\"', '"').replace("\\\\", "\\"))
    return "".join(out)


def _quoted(text):
    result, i, n = [], 0, len(text)
    while i < n:
        if text[i] == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == '"':
                    break
                j += 1
            result.append(text[i:j + 1])
            i = j + 1
        else:
            i += 1
    return result


def main():
    # The list is long and usually read through `head`, whose closed pipe is
    # the end of the job, not an error.
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    ap = argparse.ArgumentParser(
        description="Report translations too short for their message, in their own script.")
    ap.add_argument("root", nargs="?", default=".", help="tree to walk (default: here)")
    ap.add_argument("--max-short", type=int, default=0,
                    help="fail above this many suspect rows")
    ap.add_argument("--list", action="store_true", help="print every suspect row")
    args = ap.parse_args()

    root = Path(args.root)
    files = [p for p in sorted(root.rglob("*.po"))
             if "node_modules" not in str(p) and "/target/" not in str(p)]
    if not files:
        print(f"no catalogs under {root}", file=sys.stderr)
        return 2

    samples = collections.defaultdict(list)
    ratios = collections.defaultdict(list)
    for p in files:
        for msgid, plural, forms in parse_entries(p):
            for i, form in enumerate(forms):
                text = form.strip()
                if not text:
                    continue
                samples[(domain(p), msgid, script(text))].append((str(p), i, len(text)))
                if len(msgid) >= 14:
                    ratios[script(text)].append(len(text) / len(msgid))
    typical = {sc: statistics.median(v) for sc, v in ratios.items() if len(v) >= 40}

    rows = []
    for (dom, msgid, sc), vals in samples.items():
        if sc not in typical or sc in COMPACT:
            continue
        if len(msgid) < 14 or msgid != msgid.strip():
            continue
        expect = typical[sc] * len(msgid)
        for f, i, length in vals:
            if length <= 8 and length < 0.2 * expect:
                rows.append((f, i, dom, msgid, sc, length, round(expect, 1)))
    rows.sort()

    counts = collections.Counter(r[2] for r in rows)
    for dom, n in sorted(counts.items()):
        print(f"{dom:<28} {n}")
    print(f"{len(rows)} suspect rows in {len(counts)} domains; "
          f"scripts seen: {', '.join(sorted({r[4] for r in rows}))}")
    if args.list:
        for f, i, dom, msgid, sc, length, expect in rows:
            print(f"{f:<58} [{sc}] {msgid[:50]!r} {length} chars, expected ~{expect}")
    return 1 if len(rows) > args.max_short else 0


if __name__ == "__main__":
    sys.exit(main())
