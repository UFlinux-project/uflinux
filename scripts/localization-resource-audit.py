#!/usr/bin/env python3
"""Audit the translatable resources that gettext extracts outside the Rust mode.

Desktop entries, AppStream bundles and polkit prompts reach the user too — the
launcher name and comment, the store's description of an application, the search
keywords, the text of an authorization dialog — and each of them is localized one of
two ways:

  * the strings go into a catalogue, and `msgfmt --desktop` / `msgfmt --xml` fills
    the localized fields when the file is installed;
  * the file carries the translations itself, as `Name[de]=` keys or
    `<summary xml:lang="de">` nodes, and no catalogue is involved.

Either is fine. A field that is neither is a gap: it shows English in every language.
A field localized inline for only part of the languages is a gap too, and the worse
one, because the install step drops the inline fields a catalogue does not cover.

Usage: localization-resource-audit.py [root] [--list]
"""
import importlib.util
import re
import sys
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "powrite", Path(__file__).with_name("localization-powrite.py"))
powrite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(powrite)

DESKTOP_FIELDS = ("Name", "GenericName", "Comment", "Keywords")
# The elements an ITS file marks translatable in an AppStream bundle. `<name>` is
# only the component's own name, so the script takes the first one; a developer name
# sits in the same tag further down and is not translated anywhere.
APPSTREAM_FIELDS = ("summary", "p", "li", "keyword")
POLKIT_FIELDS = ("description", "message")

# A catalogue code and every spelling of it that a localized field may use. The
# bundles write BCP 47, so a script tag appears where the catalogue uses an @-variant,
# and a default script may be spelled out or left out.
SPELLINGS = {
    "bn_IN": {"bn-IN"}, "ca@valencia": {"ca-ES-valencia", "ca-valencia"},
    "de_CH": {"de-CH"}, "es_MX": {"es-MX"}, "pt_BR": {"pt-BR"},
    "sr@ije": {"sr-Cyrl-ije", "sr-ije"}, "zh_HK": {"zh-Hant-HK", "zh-HK"},
    "sr@latin": {"sr-Latn"}, "be@latin": {"be-Latn"}, "uz@cyrillic": {"uz-Cyrl"},
    "sr": {"sr", "sr-Cyrl"}, "be": {"be", "be-Cyrl"}, "uz": {"uz", "uz-Latn"},
    "kk": {"kk", "kk-Cyrl"}, "mn": {"mn", "mn-Cyrl"},
    "bs": {"bs", "bs-Latn"}, "yi": {"yi", "yi-Hebr"}, "zh_CN": {"zh-CN", "zh-Hans-CN"},
    "zh_TW": {"zh-TW", "zh-Hant-TW"},
}

# What a field may say in every language because it is a name, not a sentence.
NAMES = {"UFlinux"}

# Names of things, not sentences: a component's own name is a brand, a release
# note's author, a licence id. Nothing translates them in any language.
BRAND = re.compile(r"[\w.-]+( contributors| Foundation| project)?$")


def codes(root):
    for linguas in sorted(root.glob("**/GNOME-LINGUAS")):
        found = [line for line in linguas.read_text().splitlines()
                 if line and not line.startswith("#")]
        if len(found) > 10:
            return found
    raise SystemExit("no GNOME-LINGUAS with a locale list under " + str(root))


def template_strings(root):
    known = set()
    for pot in sorted(root.rglob("*.pot")):
        _, body, _ = powrite.split_blocks(pot.read_text(errors="replace"))
        for block in body:
            key = powrite.block_id(block)
            if key and key[1]:
                known.add(key[1])
    return known


def missing_locales(spellings, locales):
    return [code for code in locales
            if code not in spellings and not (SPELLINGS.get(code, {code}) & spellings)]


def report(problems, value, field, spellings, locales):
    if value in known_global or value in NAMES:
        return
    if not spellings:
        problems.append(f"{field}: {value[:60]!r} is in no template and localized inline "
                        f"for no language")
        return
    absent = missing_locales(spellings, locales)
    if absent:
        problems.append(f"{field}: {value[:40]!r} is localized inline for "
                        f"{len(locales) - len(absent)} of {len(locales)}, missing "
                        + ", ".join(absent[:8]) + ("…" if len(absent) > 8 else ""))


def check_desktop(path, locales):
    text = path.read_text(errors="replace")
    problems = []
    for field in DESKTOP_FIELDS:
        inline = set(re.findall(rf"^{field}\[([^\]]+)\]=", text, re.M))
        for value in re.findall(rf"^{field}=(.*)$", text, re.M):
            if len(value) < 2:
                continue
            report(problems, value, field, inline, locales)
    return problems


def check_xml(path, fields, locales):
    text = re.sub(r"<!--.*?-->", "", path.read_text(errors="replace"), flags=re.S)
    problems = []
    seen_name = False
    for tag, value in re.findall(rf"<({'|'.join(fields)})>(.*?)</\1>", text, re.S):
        value = " ".join(re.sub(r"<[^>]+>", " ", value).split())
        if len(value) < 3 or not re.search(r"[A-Za-z]{3}", value):
            continue
        if tag == "name":
            if seen_name:
                continue
            seen_name = True
        if BRAND.match(value):
            # A brand, a licence id, the name of whoever wrote the release note.
            continue
        inline = set(re.findall(rf"<{tag} xml:lang=\"([^\"]+)\"", text))
        report(problems, value, tag, inline, locales)
    return problems


known_global = set()


def main():
    global known_global
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    root = Path(args[0]) if args else Path("/root/UFlinux")
    locales = codes(root)
    known_global = template_strings(root)
    print(f"{len(locales)} locales, {len(known_global)} msgids across the templates")
    files = gaps = 0
    for pattern, fields in (("**/*.desktop", None), ("**/*.metainfo.xml", APPSTREAM_FIELDS),
                            ("**/*.appdata.xml", APPSTREAM_FIELDS),
                            ("**/*.policy", POLKIT_FIELDS)):
        for path in sorted(root.glob(pattern)):
            name = str(path)
            if "/.git/" in name or "gettext-0.26" in name or "/node_modules/" in name:
                continue
            files += 1
            problems = (check_desktop(path, locales) if fields is None
                        else check_xml(path, fields, locales))
            if problems:
                gaps += len(problems)
                print(f"\n{path.relative_to(root)}")
                for problem in problems:
                    print(f"  {problem}")
    print(f"\n{gaps} unlocalized fields in {files} resource files")
    return 1 if gaps else 0


if __name__ == "__main__":
    sys.exit(main())
