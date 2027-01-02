#!/usr/bin/env python3
"""Write new translations into a catalogue tree, keeping every other row's bytes.

Usage: localization-merge.py <po-dir> <domain> <keys.json> <data.json> [--drop-stale]

keys.json  the English source strings, as [["ctx","msgid","plural"], ...]
data.json  {locale: [[form, ...], ...]} in the same order as keys.json

The merge keeps every row the template still lists exactly as it stands, drops the
rows it no longer lists, and appends the rows it added, with the template's comment
and flags. `msgmerge` cannot do that here: the committed catalogues are not in
template order, so it rewrites every file. See localization-powrite.py for the
.po writer, and localization-gaps.md §32 for the round that introduced both.
"""
import importlib.util
import json
import re
import sys
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "powrite", Path(__file__).with_name("localization-powrite.py"))
powrite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(powrite)

PARENT = {"bn_IN": "bn", "ca@valencia": "ca", "de_CH": "de", "es_MX": "es",
          "pt_BR": "pt", "sr@ije": "sr", "zh_HK": "zh_TW"}

# Cyrillic Serbian to Latin, longest first so the digraphs win.
SR_LATIN = [("Љ", "Lj"), ("Њ", "Nj"), ("Ћ", "Ć"), ("Џ", "Dž"), ("Ш", "Š"), ("Ђ", "Đ"),
            ("Ч", "Č"), ("Ѕ", "S"), ("Ј", "J"), ("Љ", "Lj"), ("Њ", "Nj"),
            ("љ", "lj"), ("њ", "nj"), ("ћ", "ć"), ("џ", "dž"), ("ш", "š"), ("ђ", "đ"),
            ("ч", "č"), ("ж", "ž"), ("а", "a"), ("б", "b"), ("в", "v"), ("г", "g"),
            ("д", "d"), ("е", "e"), ("з", "z"), ("и", "i"), ("ј", "j"), ("к", "k"),
            ("л", "l"), ("м", "m"), ("н", "n"), ("о", "o"), ("п", "p"), ("р", "r"),
            ("с", "s"), ("т", "t"), ("у", "u"), ("ф", "f"), ("х", "h"), ("ц", "c"),
            ("А", "A"), ("Б", "B"), ("В", "V"), ("Г", "G"), ("Д", "D"), ("Е", "E"),
            ("Ж", "Ž"), ("З", "Z"), ("И", "I"), ("Ј", "J"), ("К", "K"), ("Л", "L"),
            ("М", "M"), ("Н", "N"), ("О", "O"), ("П", "P"), ("Р", "R"), ("С", "S"),
            ("Т", "T"), ("У", "U"), ("Ф", "F"), ("Х", "H"), ("Ц", "C")]
SR_LATIN_CAP = {"Љ": "Lj", "Њ": "Nj", "Ћ": "Ć", "Џ": "Dž", "Ш": "Š", "Ђ": "Đ", "Ч": "Č"}

# Cyrillic Belarusian to Latin (łacinka).
BE_LATIN = [("Дж", "Dž"), ("Дз", "Dz"), ("дж", "dž"), ("дз", "dz"), ("Ё", "Jo"), ("ё", "jo"),
            ("Ж", "Ž"), ("ж", "ž"), ("З", "Z"), ("з", "z"), ("І", "I"), ("і", "i"),
            ("Й", "j"), ("й", "j"), ("К", "K"), ("к", "k"), ("Л", "L"), ("л", "l"),
            ("М", "M"), ("м", "m"), ("Н", "N"), ("н", "n"), ("О", "O"), ("о", "o"),
            ("П", "P"), ("п", "p"), ("Р", "R"), ("р", "r"), ("С", "S"), ("с", "s"),
            ("Т", "T"), ("т", "t"), ("У", "U"), ("у", "u"), ("Ў", "Ŭ"), ("ў", "ŭ"),
            ("Ф", "F"), ("ф", "f"), ("Х", "Ch"), ("х", "ch"), ("Ц", "C"), ("ц", "c"),
            ("Ч", "Č"), ("ч", "č"), ("Ш", "Š"), ("ш", "š"), ("Ы", "Y"), ("ы", "y"),
            ("Э", "E"), ("э", "e"), ("Ю", "Ju"), ("ю", "ju"), ("Я", "Ja"), ("я", "ja"),
            ("А", "A"), ("а", "a"), ("Б", "B"), ("б", "b"), ("В", "V"), ("в", "v"),
            ("Г", "G"), ("г", "g"), ("Д", "D"), ("д", "d"), ("Е", "Je"), ("е", "je"),
            ("Ь", ""), ("ь", ""), ("Ъ", ""), ("ъ", ""), ("Ю", "Ju"), ("ю", "ju")]

# Latin Uzbek to Cyrillic.
UZ_CYRILLIC = [("ch", "ч"), ("Ch", "Ч"), ("gh", "ғ"), ("Gh", "Ғ"), ("sh", "ш"),
               ("Sh", "Ш"), ("oʻ", "ў"), ("Oʻ", "Ў"), ("gʻ", "ғ"), ("Gʻ", "Ғ"),
               ("a", "а"), ("b", "б"), ("c", "ц"), ("d", "д"), ("e", "е"), ("f", "ф"),
               ("g", "г"),
               ("h", "ҳ"), ("i", "и"), ("j", "ж"), ("k", "к"), ("l", "л"), ("m", "м"),
               ("n", "н"), ("o", "о"), ("p", "п"), ("q", "қ"), ("r", "р"), ("s", "с"),
               ("t", "т"), ("u", "у"), ("v", "в"), ("w", "ў"), ("x", "х"), ("y", "й"),
               ("z", "з"), ("'", "ъ"),
               ("A", "А"), ("B", "Б"), ("C", "Ц"), ("D", "Д"), ("E", "Е"), ("F", "Ф"), ("G", "Г"),
               ("H", "Ҳ"), ("I", "И"), ("J", "Ж"), ("K", "К"), ("L", "Л"), ("M", "М"),
               ("N", "Н"), ("O", "О"), ("P", "П"), ("Q", "Қ"), ("R", "Р"), ("S", "С"),
               ("T", "Т"), ("U", "У"), ("V", "В"), ("W", "Ў"), ("X", "Х"), ("Y", "Й"),
               ("Z", "З")]


def transliterate(text, table):
    out, i = [], 0
    while i < len(text):
        for source, target in table:
            if text.startswith(source, i):
                out.append(target)
                i += len(source)
                break
        else:
            out.append(text[i])
            i += 1
    return "".join(out)


def placeholder_check(english, translation):
    problems = []
    for token in set(re.findall(r"\{[A-Za-z0-9_.]*\}|%[sd@]|\{n\}", english)):
        if english.count(token) != translation.count(token):
            problems.append(f"placeholder {token}")
    for token in ("<b>", "</b>", "<i>", "</i>", "<tt>", "<u>"):
        if english.count(token) != translation.count(token):
            problems.append(f"markup {token}")
    if english.startswith("\n") and not translation.startswith("\n"):
        problems.append("leading newline")
    if english.rstrip("\n").count("\n") != translation.rstrip("\n").count("\n"):
        pass  # a translation may reflow a wrapped paragraph
    if english.endswith("\n") and not translation.endswith("\n"):
        problems.append("trailing newline")
    if not translation.strip():
        problems.append("empty")
    return problems


def main():
    po_dir = Path(sys.argv[1])
    domain = sys.argv[2]
    all_keys = [tuple(k) for k in json.loads(Path(sys.argv[3]).read_text())]
    data = json.loads(Path(sys.argv[4]).read_text())
    drop_stale = "--drop-stale" in sys.argv
    template_text = (po_dir / f"{domain}.pot").read_text()
    blocks = powrite.template_blocks(template_text)
    index = {powrite.block_id(b): b for b in blocks}

    known = set(index)
    # A key table may cover several domains; only the ones in this template matter.
    keys = [key for key in all_keys if key in known]
    if not keys:
        print(f"{domain}: none of the {len(all_keys)} supplied keys are in this template, skipped")
        return
    print(f"{domain}: {len(keys)} of {len(all_keys)} supplied keys are in this template")
    for locale, forms in data.items():
        if len(forms) != len(all_keys):
            raise SystemExit(f"{locale}: {len(forms)} rows for {len(all_keys)} keys")
        for key, value in zip(all_keys, forms):
            if key not in known:
                continue
            texts = value if isinstance(value, list) else [value]
            for text in texts:
                bad = placeholder_check(key[1], text)
                if bad:
                    raise SystemExit(f"{locale}: {key[1][:50]!r}: {', '.join(bad)}")

    for child, parent in PARENT.items():
        if parent in data and child not in data:
            data[child] = data[parent]
    for child, table in (("sr@latin", SR_LATIN), ("be@latin", BE_LATIN), ("uz@cyrillic", UZ_CYRILLIC)):
        source = {"sr@latin": "sr", "be@latin": "be", "uz@cyrillic": "uz"}[child]
        if source in data and child not in data:
            data[child] = [[transliterate(form, table) for form in (v if isinstance(v, list) else [v])]
                           for v in data[source]]

    codes = [line for line in (po_dir / "GNOME-LINGUAS").read_text().splitlines()
             if line and not line.startswith("#")]
    written = 0
    for code in codes:
        filename = f"{domain}-{code}.po" if domain == "uflinux-install" else f"{code}.po"
        path = po_dir / filename
        rows = data.get(code)
        translations = {}
        if rows:
            translations = {key: (forms if isinstance(forms, list) else [forms])
                            for key, forms in zip(all_keys, rows) if key in known}
        text = path.read_text()
        if drop_stale:
            head, body, tail = powrite.split_blocks(text)
            kept = [b for b in body if not b.lstrip().startswith("#~")
                    and powrite.block_id(b) in index]
            text = powrite.join_blocks(head, kept, tail)
        out = powrite.merge(text, blocks, index, translations)
        if out != text:
            path.write_text(out)
            written += 1
    print(f"{domain}: {written} catalogues written, {len(data)} locales supplied")
    missing = [c for c in codes if c not in data]
    if missing:
        print(f"{domain}: no translation supplied for {', '.join(missing)}")


if __name__ == "__main__":
    main()
