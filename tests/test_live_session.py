"""Run the actual greetd launcher with fake Cage and desktop processes."""
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest

SOURCE = Path(__file__).resolve().parents[1] / "aports/uflinux"


class LiveSessionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.runtime = self.root / "runtime"
        self.runtime.mkdir()
        (self.root / "live").touch()
        self.script = (SOURCE / "uflinux-live-session").read_text()
        for original, replacement in (
            ("/run/uflinux-live", "live"), ("/usr/libexec/uflinux-setup/cage", "cage"), ("/usr/bin/uflinux-session", "desktop"),
            ("/dev/dri/renderD128", "live"), ("/sys/class/drm", "drm"),
        ):
            self.script = self.script.replace(original, str(self.root / replacement))
        self.fake("desktop", '''test -z "${UFLINUX_SETUP_KEYMAP_FD:-}${UFLINUX_LIVE_SESSION:-}${WLR_RENDERER:-}${GSK_RENDERER:-}${GDK_DISABLE:-}"
test ! -e "$XDG_RUNTIME_DIR/bus"
echo desktop''')
        self.fake("dbus-run-session", '''test "$1" = --
shift
touch "$XDG_RUNTIME_DIR/bus"
"$@" || :
rm "$XDG_RUNTIME_DIR/bus"''')

    def fake(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        path.chmod(0o755)

    def launch(self, cage, success=True):
        self.fake("cage", '''test "$*" = "-s -mlast -d -- /usr/bin/uflinux-installer --live-session"
test "$WLR_LIBINPUT_NO_DEVICES" = 1
echo "${WLR_RENDERER:-auto} ${GSK_RENDERER:-default} ${XKB_DEFAULT_LAYOUT:-us}:${XKB_DEFAULT_VARIANT:-}"
''' + cage)
        result = subprocess.run(["sh", "-c", self.script], text=True, capture_output=True,
                                env={"PATH": str(self.root) + ":/usr/bin:/bin",
                                     "XDG_RUNTIME_DIR": str(self.runtime)}, timeout=4)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertEqual(list(self.runtime.iterdir()), [])
        return result.stdout.splitlines()

    def test_only_live_initial_session_uses_launcher(self):
        live = tomllib.loads((SOURCE / "greetd-live.toml").read_text())
        self.assertEqual(live["initial_session"], {
            "user": "live", "command": "/usr/libexec/uflinux-live-session"})
        self.assertNotIn("initial_session", tomllib.loads((SOURCE / "greetd-installed.toml").read_text()))
        self.assertNotIn("uflinux-installer", (SOURCE / "uflinux-autostart").read_text())
        (self.root / "live").unlink()
        self.assertEqual(self.launch("exit 1", success=False), [])

    def test_try_stops_bus_before_starting_desktop_once(self):
        self.assertEqual(self.launch('touch "$UFLINUX_LIVE_SESSION/desktop"'),
                         ["auto default us:", "desktop"])

    def test_virtio_render_node_without_card_zero_uses_software(self):
        node = self.root / "drm/renderD128/device"
        node.mkdir(parents=True)
        (node / "driver").symlink_to("/sys/bus/virtio/drivers/virtio_gpu")
        self.assertEqual(self.launch(
            'test "$GDK_DISABLE" = gl,vulkan; touch "$UFLINUX_LIVE_SESSION/desktop"'),
            ["pixman cairo us:", "desktop"])

    def test_setup_has_no_keyboard_restart_file(self):
        self.assertEqual(self.launch('''
test -z "${UFLINUX_SETUP_LAYOUT:-}"
touch "$UFLINUX_LIVE_SESSION/painted"
test ! -e "$UFLINUX_LIVE_SESSION/resume"
touch "$UFLINUX_LIVE_SESSION/desktop"'''), ["auto default us:", "desktop"])

    def test_first_boot_only_runs_private_cage_while_pending(self):
        launcher = SOURCE.parents[1] / "settings/oobe/data/uflinux-oobe-session"
        pending = self.root / "pending"
        script = launcher.read_text().replace("/var/lib/uflinux/oobe/pending", str(pending))
        script = script.replace("/usr/libexec/uflinux-setup/cage", str(self.root / "cage"))
        self.fake("cage", '''test -z "${UFLINUX_SETUP_LAYOUT:-}"
test "$*" = "-s -mlast -d -- /usr/bin/uflinux-oobe"
echo setup''')
        self.assertEqual(subprocess.check_output(["sh", "-c", script]), b"")
        pending.touch()
        self.assertEqual(subprocess.check_output(["sh", "-c", script]), b"setup\n")

    def test_renderer_retry_is_bounded_and_does_not_leak_into_pila(self):
        self.assertEqual(self.launch("exit 1"),
                         ["auto default us:", "pixman cairo us:", "desktop"])

    def test_exit_after_paint_never_replays_installation(self):
        self.assertEqual(self.launch('touch "$UFLINUX_LIVE_SESSION/painted"; exit 1'),
                         ["auto default us:", "desktop"])
