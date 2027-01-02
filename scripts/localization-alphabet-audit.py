#!/usr/bin/env python3
"""Report translation rows that use a letter the locale's own alphabet does not have.

A row written in another language is invisible to every other gate: it compiles, it
fills a slot, and it counts as translated. Script is one tell and this is the other.
The alphabet is not looked up in a table of orthographies, it is measured: every
letter a locale uses in more than --min-rows of its own rows, across every catalogue
that locale publishes, is part of that locale's alphabet. A letter that appears once
or twice, in a language that otherwise never writes it, marks a row that came from
somewhere else: `billentyû` in Hungarian, which writes `ű`; `dúkan` in Turkmen, which
writes `ü`; `Qülsiquier` in Aragonese, which does not write `ü` at all; `Tamaño` in
Catalan, which has no `ñ`; `подижите` in a Serbian Cyrillic row, where the `ž` and the
`i` are the Latin ones.

Self-calibration matters, because the catalogues of one locale differ in size by four
orders of magnitude. The single Welsh row with `sgrîn` would set its own letter free if
the alphabet were measured per file; measured over Welsh's 10180 rows, `î` is foreign.

Two things are allowed on purpose. A wallpaper's name keeps its accent: the rows that
list the accent palettes say `Rosé Pine` in every language, and a proper noun is not a
translation. And a locale's second script stays available: Serbian in its ijekavian
variant is written in both, so its Latin letters are not foreign. Rows whose letter is
part of the language's real inventory are allowed by name, with the reason beside each
one, so the list cannot quietly grow.

Usage:
    scripts/localization-alphabet-audit.py [--max-foreign N] [--min-rows N]
                                          [--list] [directory]

Exit status is 0 while the number of flagged rows is at or below --max-foreign
(unlimited without it), 1 above it.
"""

from __future__ import annotations

import argparse
import collections
import glob
import importlib.util
import re
import sys
import unicodedata
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location(
    "script_audit", HERE / "localization-script-audit.py")
_script_audit = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_script_audit)

# Brand names keep their accent in every language, so the letters inside them are not
# evidence about the language.
BRANDS = ("Rosé Pine",)

# Letters a locale is allowed to write in a handful of rows, because the language
# really does write them. Afrikaans `óf … óf` and the Dutch spelling it inherits,
# German `Café`, Basque `hormapiña`, French `contiguë`, West Frisian and Dutch
# `koördinaten`, Scottish Gaelic's grave accents, Galician `ecrã`, Walloon `Construïs`,
# and Serbian ijekavian's second script.
ALLOWED = {
    "af": "óö", "de": "é", "de_CH": "é", "eu": "ñ", "fr": "ë", "fy": "ö", "gd": "óí",
    "gl": "ã", "nl": "ö", "sr@ije": "čž", "uk": "é", "wa": "ï",
}


# These words contain legitimate infrequent letters. Match whole words so
# a typo elsewhere in the same row still counts, even with the same letter.
RARE_WORDS = {
    "ast": {"güei"},  # today
    "cy": {"hŷn"},  # older
    "eo": {"teĥnikaj", "teĥnologioj"},  # technical, technologies
    "et": {"šifri"},  # genitive of šiffer
    "fr": {"sûres"},  # safe
    "ie": {"comença"},  # begins
    "nn": {"òg"},  # also
    "pt": {"pôde"},  # past tense of poder
    "pt_BR": {"pôde"},
    "vi": {"phẳng", "hẳn", "kỹ"},  # flat, fully, technical
    "wa": {"pârî", "hârs"},  # pairing and speaker labels
}


def unreviewed(locale: str, text: str) -> str:
    words = RARE_WORDS.get(locale)
    if not words:
        return text
    return re.sub(r"\w+", lambda m: " " if m[0].casefold() in words else m[0], text)


def latin_letter(ch: str) -> bool:
    return not ch.isascii() and unicodedata.name(ch, "").startswith("LATIN")


def locale_of(path: str) -> str:
    name = Path(path).stem
    return name.removeprefix("uflinux-install-")


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--max-foreign", type=int, help="fail above this many rows")
    ap.add_argument("--min-rows", type=int, default=3,
                    help="rows a letter must reach to count as the locale's own")
    ap.add_argument("--list", action="store_true", dest="show")
    ap.add_argument("directory", nargs="?", default=".")
    args = ap.parse_args(argv)

    rows: dict[str, list[tuple[str, str, str]]] = collections.defaultdict(list)
    root = Path(args.directory)
    for path in sorted(glob.iglob(f"{root}/**/*.po", recursive=True)):
        if "/node_modules/" in path or "/target/" in path or "/dist/" in path:
            continue
        for msgid, msgstrs in _script_audit.msgstrs(Path(path).read_text()):
            for text in msgstrs:
                if text and msgid:
                    rows[locale_of(path)].append((path, msgid, text))

    total = 0
    for locale, entries in sorted(rows.items()):
        counts: collections.Counter[str] = collections.Counter()
        for _p, _m, text in entries:
            counts.update({c for c in text if latin_letter(c)})
        alphabet = {c for c, n in counts.items() if n > args.min_rows}
        allowed = set(ALLOWED.get(locale, ""))
        hits = []
        for path, msgid, text in entries:
            bare = "".join(text.replace(b, " ") for b in BRANDS)
            bad = sorted({c for c in unreviewed(locale, bare)
                          if latin_letter(c) and c not in alphabet
                          and c.swapcase() not in alphabet
                          and c not in allowed and c.swapcase() not in allowed})
            if bad:
                hits.append((path, msgid, text, "".join(bad)))
        if not hits:
            continue
        total += len(hits)
        if args.show:
            print(f"\n== {locale}  ({len(entries)} rows in the locale)")
            for path, msgid, text, why in hits[:10]:
                print(f"   [{why}] {path} {msgid[:32]!r} => {text[:62]!r}")
            if len(hits) > 10:
                print(f"   … {len(hits) - 10} more")

    print(f"{total} rows using a letter the locale never uses")
    if args.max_foreign is not None and total > args.max_foreign:
        print(f"over the budget of {args.max_foreign}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
