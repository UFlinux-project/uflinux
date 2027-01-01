"""Exercise the distribution launcher overlay against the package metadata."""
import importlib.util
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "aports/uflinux"
LOCALES = ROOT / "settings/locale/display-locales.tsv"
HYLKI = "co.hyprlab.Hylki.desktop"
CELLULOID = "io.github.celluloid_player.Celluloid.desktop"
DESKTOP_ENTRY = """[Desktop Entry]
Type=Application
Name=Hylki
Name[cs]=Hylki
X-GNOME-FullName[cs]=Hylki Email Client
GenericName=Email Client
Keywords=Email;Mail;
Keywords[cs]=Pošta;
Exec=/bin/true %U
MimeType=x-scheme-handler/mailto;
Icon=mail
StartupWMClass=co.hyprlab.Hylki
Actions=new-message;

[Desktop Action new-message]
Name=New Message
Exec=/bin/true mailto:
"""


class LauncherNames(unittest.TestCase):
    def setUp(self):
        self.launchers = SimpleNamespace(**runpy.run_path(str(PACKAGE / "uflinux-launchers.py")))
        self.catalog = json.loads((PACKAGE / "launcher-names.json").read_text(encoding="utf-8"))
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.source = self.root / self.launchers.SOURCE
        self.overrides = self.root / self.launchers.OVERRIDES
        self.source.mkdir(parents=True)

    def test_every_launcher_covers_the_display_locales(self):
        locales = {line.split("\t")[0] for line in LOCALES.read_text(encoding="utf-8").splitlines()}
        self.assertEqual(self.catalog[HYLKI]["names"]["en"], "Email")
        self.assertEqual(self.catalog["app.drey.KeyRack.desktop"]["names"]["en"], "Passwords")
        self.assertEqual(self.catalog[CELLULOID]["names"]["en"], "Video Player")
        self.assertEqual(self.catalog[CELLULOID]["names"]["cs"], "Přehrávač videa")
        for app_id, app in self.catalog.items():
            with self.subTest(app=app_id):
                self.assertEqual(set(app["names"]), locales)
                for code, label in app["names"].items():
                    self.assertTrue(label and label == label.strip()
                                    and not any(ord(ch) < 32 for ch in label), code)
        for code in locales:
            labels = {app["names"][code].casefold() for app in self.catalog.values()}
            self.assertEqual(len(labels), len(self.catalog), code)

    def test_refresh_updates_existing_launchers_and_removes_only_its_own(self):
        source = self.source / HYLKI
        source.write_text(DESKTOP_ENTRY)
        self.launchers.refresh(self.root, self.catalog)
        output = self.overrides / HYLKI
        contents = output.read_text()
        self.assertIn("Name=Email\n", contents)
        self.assertNotIn("X-GNOME-FullName", contents)
        self.assertIn("Keywords[cs]=Pošta;Hylki;\n", contents)
        self.assertIn("MimeType=x-scheme-handler/mailto;\n", contents)
        self.assertIn("StartupWMClass=co.hyprlab.Hylki\n", contents)
        self.assertEqual(contents.split("[Desktop Action")[1], DESKTOP_ENTRY.split("[Desktop Action")[1])
        self.assertEqual(source.read_text(), DESKTOP_ENTRY)

        updated = DESKTOP_ENTRY.replace("Exec=/bin/true %U", "Exec=/bin/false %U")
        source.write_text(updated.replace("New Message", "Compose"))
        self.launchers.refresh(self.root, self.catalog)
        self.assertIn("Exec=/bin/false %U\n", output.read_text())
        self.assertIn("Name=Compose\n", output.read_text())
        other = self.overrides / "other.desktop"
        other.write_text(DESKTOP_ENTRY)
        source.unlink()
        self.launchers.refresh(self.root, self.catalog)
        self.assertFalse(output.exists())
        self.assertEqual(other.read_text(), DESKTOP_ENTRY)

    def test_amberol_routes_through_wrapper_and_htop_stays_hidden(self):
        amberol = self.launchers.AMBEROL
        original = DESKTOP_ENTRY.replace("/bin/true %U", "amberol %U")
        (self.source / amberol).write_text(original.replace("Icon=mail", "Icon=music\nDBusActivatable=true"))
        (self.source / "htop.desktop").write_text(DESKTOP_ENTRY)
        wrapper = self.root / "usr/libexec/uflinux-amberol"
        wrapper.parent.mkdir()
        wrapper.touch(mode=0o755)
        self.launchers.refresh(self.root, self.catalog)
        amberol = (self.overrides / amberol).read_text()
        self.assertIn("Exec=/usr/libexec/uflinux-amberol %U\n", amberol)
        self.assertIn("DBusActivatable=false\n", amberol)
        htop = (self.overrides / "htop.desktop").read_text()
        self.assertIn("Name=Process Viewer\n", htop)
        self.assertIn("Hidden=true\nNoDisplay=true\n", htop)

    def test_inventory_checks_for_untranslated_and_outdated_launchers(self):
        catalog = {HYLKI: self.catalog[HYLKI]}
        (self.source / HYLKI).write_text(DESKTOP_ENTRY)
        (self.source / CELLULOID).write_text(DESKTOP_ENTRY)
        with self.assertRaisesRegex(SystemExit, "preinstalled app has no localized launcher name"):
            self.launchers.refresh(self.root, catalog, verify=True)
        catalog[CELLULOID] = self.catalog[CELLULOID]
        with self.assertRaisesRegex(SystemExit, "generated launcher is missing"):
            self.launchers.refresh(self.root, catalog, verify=True)
        self.launchers.refresh(self.root, catalog)
        self.launchers.refresh(self.root, catalog, verify=True)

    def test_optional_email_and_calendar_follow_hylki(self):
        calendar = "co.hyprlab.Hylki.Calendar.desktop"
        catalog = {key: self.catalog[key] for key in (HYLKI, calendar, CELLULOID)}
        (self.source / CELLULOID).write_text(DESKTOP_ENTRY.replace("x-scheme-handler/mailto", "video/mp4"))
        self.assertNotIn("Hylki", (PACKAGE / "uflinux-mimeapps.list").read_text())
        for installed in (False, True, False):
            for app in (HYLKI, calendar):
                if installed:
                    (self.source / app).write_text(DESKTOP_ENTRY)
                else:
                    (self.source / app).unlink(missing_ok=True)
            self.launchers.refresh(self.root, catalog)
            self.launchers.refresh(self.root, catalog, verify=True)
            for app in (HYLKI, calendar):
                self.assertEqual((self.overrides / app).is_file(), installed)
            cache = (self.overrides / "mimeinfo.cache").read_text()
            self.assertEqual("x-scheme-handler/mailto=" in cache, installed)

    def test_index_tracks_launcher_additions_changes_and_removals(self):
        catalog = {HYLKI: self.catalog[HYLKI]}
        source = self.source / HYLKI
        source.write_text(DESKTOP_ENTRY)
        cache = self.overrides / "mimeinfo.cache"
        self.launchers.refresh(self.root, catalog)
        self.assertIn(f"x-scheme-handler/mailto={HYLKI};", cache.read_text())
        cache.write_text("[MIME Cache]\n")
        with self.assertRaisesRegex(SystemExit, "stale MIME index"):
            self.launchers.refresh(self.root, catalog, verify=True)
        source.write_text(DESKTOP_ENTRY.replace("x-scheme-handler/mailto", "message/rfc822"))
        self.launchers.refresh(self.root, catalog)
        self.assertIn(f"message/rfc822={HYLKI};", cache.read_text())
        self.assertNotIn("mailto", cache.read_text())
        self.launchers.refresh(self.root, {})
        self.assertFalse(cache.exists())

    def test_system_defaults_are_available_to_gio(self):
        if importlib.util.find_spec("gi") is None:
            self.skipTest("PyGObject is needed to exercise GIO associations")
        config = self.root / "etc/xdg"
        config.mkdir(parents=True)
        defaults = (PACKAGE / "uflinux-mimeapps.list").read_text()
        (config / "mimeapps.list").write_text(defaults)
        expected = {}
        for line in defaults.split("[Added Associations]")[0].splitlines():
            mime, _, app_id = line.partition("=")
            if app_id:
                expected[mime] = app_id.rstrip(";")
        for app_id in set(expected.values()):
            types = ";".join(k for k, v in expected.items() if v == app_id)
            (self.source / app_id).write_text(DESKTOP_ENTRY.replace("x-scheme-handler/mailto", types))
        self.launchers.refresh(self.root, self.catalog)
        env = dict(os.environ, HOME=str(self.root), XDG_CONFIG_HOME=str(self.root / ".config"),
                   XDG_DATA_HOME=str(self.root / ".local/share"), XDG_CONFIG_DIRS=str(config),
                   XDG_DATA_DIRS=f"{self.overrides.parent}:{self.source.parent}:/usr/share")
        probe = """
from gi.repository import Gio
import json, sys
for mime, app_id in json.loads(sys.argv[1]).items():
    handler = Gio.AppInfo.get_default_for_type(mime, False)
    assert handler and handler.get_id() == app_id, (mime, handler)
    assert app_id in {a.get_id() for a in Gio.AppInfo.get_all_for_type(mime)}, mime
"""
        subprocess.run([sys.executable, "-c", probe, json.dumps(expected)], env=env, check=True)

    def test_scanner_keeps_localized_name_when_hidden(self):
        scanner = "org.gnome.SimpleScan.desktop"
        (self.source / scanner).write_text(DESKTOP_ENTRY.replace("Type=Application",
                                                                "Type=Application\nNoDisplay=false"))
        self.launchers.refresh(self.root, self.catalog)
        script = (PACKAGE / "uflinux-printing-sync").read_text()
        script = script.replace("/usr/share/", str(self.root / "usr/share") + "/")
        script = script.replace("/etc/runlevels/", str(self.root / "runlevels") + "/")
        home = self.root / "home"
        user_entry = home / ".local/share/applications" / scanner
        env = dict(os.environ, HOME=str(home))
        subprocess.run(["sh", "-ec", script], env=env, check=True)
        primary = self.launchers.desktop_group(user_entry.read_text())[1]
        metadata = self.launchers.desktop_keys(primary)
        self.assertEqual(metadata["NoDisplay"], "true")
        self.assertEqual(metadata["Name[cs]"], self.catalog[scanner]["names"]["cs"])
        self.assertEqual(sum(line.startswith("NoDisplay=") for line in primary), 1)

        runlevel = self.root / "runlevels/default"
        runlevel.mkdir(parents=True)
        (runlevel / "cupsd").touch()
        subprocess.run(["sh", "-ec", script], env=env, check=True)
        self.assertFalse(user_entry.exists())
        self.assertIn("Name=Document Scanner\n", (self.overrides / scanner).read_text())

    def test_gio_uses_same_name_for_launchers_and_pickers(self):
        if importlib.util.find_spec("gi") is None:
            self.skipTest("PyGObject is needed to exercise GIO name resolution")
        for app_id in (HYLKI, CELLULOID):
            (self.source / app_id).write_text(DESKTOP_ENTRY)
        config = self.root / "config"
        config.mkdir()
        (config / "mimeapps.list").write_text(f"[Default Applications]\nx-scheme-handler/mailto={HYLKI};\n")
        self.launchers.refresh(self.root, self.catalog)
        env = dict(os.environ, XDG_DATA_HOME=str(self.root / "user"), XDG_CONFIG_HOME=str(config),
                   XDG_DATA_DIRS=f"{self.overrides.parent}:{self.source.parent}",
                   XDG_CURRENT_DESKTOP="UFlinux", LC_ALL="C.UTF-8")
        probe = """
import sys
from gi.repository import Gio, GioUnix
email = Gio.AppInfo.get_default_for_type("x-scheme-handler/mailto", False)
video = GioUnix.DesktopAppInfo.new(sys.argv[2])
assert email is not None and email.get_id() == sys.argv[1]
handlers = {a.get_id() for a in Gio.AppInfo.get_all_for_type("x-scheme-handler/mailto")}
assert sys.argv[2] in handlers, handlers
assert email.get_executable() == "/bin/true"
for app in (email, video):
    assert app.get_display_name() == app.get_name()
    print(app.get_name())
"""
        def names(code):
            return subprocess.check_output([sys.executable, "-c", probe, HYLKI, CELLULOID],
                                           text=True, env=dict(env, LANGUAGE=code)).splitlines()

        for code in ("en", "cs", "ar", "pt_BR", "zh_HK", "sr@latin", "uz@cyrillic"):
            with self.subTest(locale=code):
                self.assertEqual(names(code), [self.catalog[app]["names"][code] for app in (HYLKI, CELLULOID)])
        self.assertEqual(names("xx_UNSUPPORTED"), ["Email", "Video Player"])

        user_apps = Path(env["XDG_DATA_HOME"]) / "applications"
        user_apps.mkdir(parents=True)
        (user_apps / HYLKI).write_text(DESKTOP_ENTRY.replace("Name=Hylki\n", "Name=My Mail\n"))
        self.assertEqual(names("en"), ["My Mail", "Video Player"])
