# Translating UFlinux

English source text is the fallback. Maintain UTF-8 PO catalogs alongside the
application. Use GNU gettext with Rust support for extraction.

Run these commands from a catalog directory in this repository. The available
directories are settings/po/settings, settings/po/installer, settings/po/oobe, settings/po/portal, settings/po/screencapture.

    make pot
    # For a new language, replace fr with its locale code.
    msginit --locale=fr --input="$(ls *.pot)" --output-file=fr.po
    # After source changes, merge existing work and review fuzzy entries.
    make update
    make check
    make install DESTDIR="$(mktemp -d)"

Edit msgstr fields, preserving placeholders, command options, keyboard
mnemonics and trailing semicolons in desktop keywords. Keep all plural forms
required by the language. Czech uses three forms (1, 2–4, other). The build
checks all catalogs and requires a complete Czech translation of the template.
Commit the PO and POT files. Compiled MO files belong in the package.

For native Rust apps, start a new process with the desired session locale.
Compile with LOCALEDIR pointing at the staged usr/share/locale directory to
test locally. Translate complete user-facing messages at the display boundary.
Use literal tr calls in Rust and mark for strings looked up later. Keep action
ids, D-Bus payloads and machine output stable.

The installer uses one catalog for the GTK and terminal interfaces. The picker
and installer backend use the same ICU territory locales. Add a language PO
such as fr.po or a regional override such as fr_CA.po to the installer directory.
English is the fallback when the catalog is unavailable.
First-boot setup ships its own `uflinux-oobe` domain with the same locale list
and fallback rules. Mark shared strings with `mark`, setup-only strings with
`setup_msg`, and live-only strings with `install_msg` in shared Rust code.
The OOBE template also includes errors from the private Python worker.
Run `make -C settings/po/oobe check` to validate all catalogs and check full
Czech coverage. Compare the installed
files with `python3 scripts/localization-coverage.py --domain uflinux-oobe --staged ROOT`.

The `uflinux-install` APK ships the GUI and TUI domain `uflinux-installer`
and a separate `uflinux-install` domain for the mounted-target CLI. Edit
`aports/uflinux-install/uflinux-install-LOCALE.po` for CLI messages.
Extract both the CLI and the shared `aports/uflinux/uflinux_setup.py` helper
as shown in the Localization workflow. Register new catalogs in the installer
APKBUILD and run `python3 scripts/update-checksums.py` after editing them.

Each gettext domain tracks the UFLinux languages with translation teams in
`GNOME-LINGUAS`. The desktop picker maps those codes to regional and script
variants through `settings/locale/display-locales.tsv`. Leave entries that need
translation empty and review draft wording in context before replacing it.

Preinstalled launcher names are in `aports/uflinux/launcher-names.json`.
Use the first column of `settings/locale/display-locales.tsv` as the locale
keys for each launcher. The desktop package uses these names in the session's
desktop entries so Start and app pickers share the same labels.

Run `python3 scripts/localization-coverage.py` from the UFLinux checkout when all
ten repositories share a parent directory. Use `--csv` for one row per locale and
domain, including the translated and source message counts. Use repeated
`--domain` options to check just the selected catalogs from this checkout.
Use `--staged` with the package staging root to verify the catalogs that ship.

Three audits look where a catalog cannot be compared with a template.
`python3 scripts/localization-scope-audit.py` reads the sources and reports any
user-facing literal no mechanism could translate: a call whose keyword no po Makefile
lists, or whose argument never reaches a template.
`python3 scripts/localization-resource-audit.py` checks desktop entries, AppStream
bundles and polkit prompts, accepting either catalog translations or the inline
`Name[de]=` and `<summary xml:lang="de">` fields some of those files carry, and
requiring one of the two to cover every locale.
`python3 scripts/localization-label-audit.py` reads the documentation next to these
repositories: the headings, bold spans and link labels of the authored Czech pages, each
checked against the Czech wording of these catalogs, because a page that names a button
in one language while the application labels it in another sends the reader looking for
a control that is not there. The labels that stay English on purpose, a product name or a
boot menu entry the firmware renders, are listed in the script with their reason. All three
take a checkout root, so they run over one repository or over all of them, and the
Localization workflow runs each of them.

Before releasing these Settings and installer translations, run the Localization
workflow with `require_complete` enabled. Record fluent review of the installer
and Settings deletion and authentication text for each locale against the
release revision. This review includes errors, confirmations and polkit prompts.
