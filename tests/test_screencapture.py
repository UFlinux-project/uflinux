"""Static wiring checks for the Print Screen capture tool and its portal defaults."""
from configparser import ConfigParser
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
UFLINUX = ROOT / 'aports/uflinux'
SETTINGS = ROOT / 'aports/uflinux-settings'


def read(path):
    return path.read_text(encoding='utf-8')


class KeybindTests(unittest.TestCase):
    def test_print_bindings(self):
        bindings = read(ROOT / 'aports/uflinux-compositor/uflinux.c')
        self.assertIn('{"Print", "uflinux-screencapture", .app = TRUE}', bindings)
        for key in ('<Shift>Print', '<Control>Print'):
            self.assertIn('{"' + key + '", "uflinux-screencapture --record", .app = TRUE}', bindings)


class PortalTests(unittest.TestCase):
    def setUp(self):
        self.apkbuild = read(UFLINUX / 'APKBUILD')

    def test_portal_routing(self):
        self.assertIn('etc/xdg/xdg-desktop-portal/uflinux-portals.conf', self.apkbuild)
        config = ConfigParser()
        config.read_string(read(UFLINUX / 'uflinux-portals.conf'))
        self.assertEqual(config['preferred']['default'], 'uflinux')
        self.assertEqual(config['preferred']['org.freedesktop.impl.portal.ScreenCast'], 'uflinux')
        portal = read(ROOT / "settings/desktop/data/uflinux.portal")
        for interface in ("ScreenCast", "Screenshot", "GlobalShortcuts"):
            self.assertIn("org.freedesktop.impl.portal." + interface + ";", portal)
        self.assertNotIn('xdg-desktop-portal-wlr', self.apkbuild)
        self.assertNotIn('xdg-desktop-portal-gnome', self.apkbuild)

    def test_desktop_meta_pulls_in_the_capture_stack(self):
        desktop = self.apkbuild.split('desktop() {')[1]
        for package in ('uflinux-screencapture', 'gpu-screen-recorder', 'xdg-desktop-portal', 'uflinux-compositor'):
            with self.subTest(package=package):
                self.assertIn(package, desktop.split())

    def test_desktop_meta_ships_vaapi_drivers(self):
        # Without a VA-API driver the recorder exits with "no video codec
        # available" (exit 52). The gallium driver is arch-independent in
        # Alpine; both Intel drivers are available on x86_64 only.
        # The gated list must NOT appear in a literal
        # depends="..." string: scripts/check-packages.py parses every
        # depends="..." literal and demands it on every rootfs architecture.
        desktop = self.apkbuild.split('desktop() {')[1]
        self.assertIn('mesa-va-gallium', desktop)
        self.assertIn('libva-utils', desktop)
        self.assertIn('x86_64) vaapi_drivers="libva-intel-driver intel-media-driver"', desktop)
        self.assertIn('depends="$depends $vaapi_drivers"', desktop)
        for package in ('libva-intel-driver', 'intel-media-driver'):
            with self.subTest(package=package):
                self.assertNotIn(f'depends="$depends {package}', desktop)


class PackagingTests(unittest.TestCase):
    def test_the_tool_is_a_settings_subpackage(self):
        apkbuild = read(SETTINGS / 'APKBUILD')
        self.assertIn('uflinux-screencapture:screencapture', apkbuild.split('options=')[0])
        self.assertIn('install -Dm755 "$target/uflinux-screencapture" "$pkgdir/usr/bin/uflinux-screencapture"', apkbuild)
        self.assertIn('amove usr/bin/uflinux-screencapture usr/share/applications/org.uflinux.ScreenCapture.desktop', apkbuild)

    def test_the_desktop_entry_launches_the_tool(self):
        entry = read(ROOT / 'settings/data/org.uflinux.ScreenCapture.desktop')
        self.assertIn('Exec=uflinux-screencapture', entry)
        # The tool is a key-triggered utility, not a launcher entry.
        self.assertIn('NoDisplay=true', entry)


class PageTests(unittest.TestCase):
    """The Screen Capture page has to be reachable and covered by the tests."""

    def test_page_is_registered(self):
        # Prefix, not the closed tuple: the table carries a third field for whether
        # entering the page asks the service for it, and that flag is not what this
        # test is pinning.
        self.assertIn('("screen-capture", mark("Screen Capture")', read(ROOT / 'settings/shared/app.rs'))
        self.assertIn('"screen-capture" => screen_capture::page(app, parent)',
                      read(ROOT / 'settings/app/src/pages/mod.rs'))

    def test_smoke_and_vm_tests_cover_the_page(self):
        self.assertIn('screen-capture', read(ROOT / 'tests/settings-smoke.sh'))
        self.assertIn("'screen-capture'", read(ROOT / 'tests/settings-installed.py'))

    def test_documentation_lists_the_page(self):
        self.assertIn('screen-capture', read(ROOT / 'docs/settings.md'))
        self.assertIn('screen-capture', read(ROOT / 'settings/README.md'))


if __name__ == '__main__':
    unittest.main()
