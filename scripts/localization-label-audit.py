#!/usr/bin/env python3
"""Audit the way the documentation names the parts of the desktop it describes.

The docs tell a reader where to click, and where the interface is translated, the docs
are translated too. The documentation catalogue covers all 113 languages, so a page
generated for, say, Polish inherits the wording the Store and Settings catalogues use —
`assert-catalog` in the docs repository keeps those catalogues in step. One page is
different: Czech prose is authored, and an authored page can name a button in English
while the Czech application on the screen beside it says something else. The reader then
hunts for a control that does not exist under that name.

This checks every label an authored Czech page puts in bold, in a heading or in a link
against the Czech wording of the application catalogues. A label that matches an English
message the applications do translate is a gap, unless the label stays English on purpose
— a product name, or something a machine shows in English whatever the language is.

Usage: localization-label-audit.py [root] [--list]
"""
import importlib.util
import re
import sys
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "powrite", Path(__file__).with_name("localization-powrite.py"))
powrite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(powrite)

# Labels that stay English in Czech on purpose, with why. Anything else the applications
# translate has to be translated by the page that names it.
KEEP = {
    "Store": "the product's name; the shipped desktop entry says Name[cs]=Store",
    "Standard": "an entry of the ISO boot menu, shown as the firmware renders it",
    "Debug mode": "an entry of the ISO boot menu, shown as the firmware renders it",
    "Debug": "an entry of the ISO boot menu, shown as the firmware renders it",
    "Console only": "an entry of the ISO boot menu, shown as the firmware renders it",
    "Advanced options": "a GRUB submenu, shown as the bootloader renders it",
    "Text installer": "an entry of the ISO boot menu, shown as the firmware renders it",
    "Text-based Installer": "an entry of the ISO boot menu, shown as the firmware renders it",
    "UEFI firmware": "a boot menu entry naming the machine's own setup screen",
    "Secure Boot": "a setting of the machine's firmware",
    "Desktop": "a session type the client application offers, not ours",
    "Kernel": "a category name the online catalogue publishes",
    "To": "the Czech word, not the English one",
}

# A label is what a page highlights: a heading, a bold span, or the text of a link. The
# path separators of a menu path split it, so each step of a path is checked alone.
LABELS = re.compile(r"^(?:#{2,4})\s+(.*?)\s*$|\*\*([^*\[]+?)\*\*|\[([^\]]+?)\]\(", re.M)


def labels(text):
    """Every label a page puts forward as the name of something on screen."""
    for match in LABELS.finditer(text):
        label = next((part for part in match.groups() if part), "")
        for step in re.split(r"\s*(?:→|&rarr;)\s*", label):
            step = re.sub(r"[*_`\\]", "", step).strip()
            if len(step) >= 3 and re.search(r"[A-Za-z]{3}", step):
                yield step


def czech_words(repos):
    """Czech wording the applications themselves use, by English message."""
    words = {}
    for po in sorted(repos.rglob("cs.po")):
        name = po.relative_to(repos).parts[0]
        if name == "docs" or {"node_modules", "target", "dist"} & set(po.parts):
            continue
        _, body, _ = powrite.split_blocks(po.read_text(errors="replace"))
        for block in body:
            key = powrite.block_id(block)
            if not key or not key[1]:
                continue
            value = re.search(r'^msgstr "((?:[^"\\\n]|\\.)*)"', block, re.M)
            if not value:
                continue
            text = powrite._unquote('"' + value.group(1) + '"')
            if text and text != key[1] and key[1] not in words:
                words[key[1]] = (text, name)
    return words


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    listing = "--list" in sys.argv
    root = Path(args[0]).resolve() if args else Path(__file__).resolve().parent.parent.parent
    pages, repos = root / "docs" / "src" / "content" / "docs", root
    if not pages.is_dir():
        print("no documentation checkout; nothing to audit")
        return 0
    words = czech_words(repos)
    gaps = checked = 0
    for page in sorted(pages.glob("cs/**/*.mdx")):
        for label in sorted(set(labels(page.read_text(errors="replace")))):
            checked += 1
            hit = words.get(label)
            if not hit or label in KEEP:
                continue
            gaps += 1
            if listing:
                print(f"{page.relative_to(pages.parent)}: {label!r} while "
                      f"{hit[1]} shows {hit[0]!r}")
    kept = sum(1 for page in sorted(pages.glob("cs/**/*.mdx"))
               for label in set(labels(page.read_text(errors="replace")))
               if label in words and label in KEEP)
    print(f"\n{gaps} labels in {checked} authored Czech labels name a control the "
          f"applications translate; {kept} stay English by decision")
    return 1 if gaps else 0


if __name__ == "__main__":
    sys.exit(main())
