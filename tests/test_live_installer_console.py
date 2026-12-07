"""Check which live getty is replaced and what happens when PID 1 respawns it."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

LAUNCHER = Path(__file__).resolve().parents[1] / "aports/uflinux/uflinux-live-console"


class LiveInstallerConsoleTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.launcher = self.root / "console"
        script = LAUNCHER.read_text()
        for original, name in (
            ("/proc/cmdline", "cmdline"),
            ("/run/uflinux-live", "live"),
            ("/run/uflinux-text-installer-started", "started"),
            ("/usr/bin/uflinux-installer-tui", "tui"),
            ("/sbin/getty", "getty"),
        ):
            script = script.replace(original, str(self.root / name))
        self.launcher.write_text(script)
        (self.root / "live").touch()
        self.fake("getty", 'printf "%s\\n" "$@"')
        self.fake("busybox", 'printf "%s %s\\n" "$1" "$2"')
        self.fake("tui", ':')
        self.fake("stty", 'if [ "$1" = size ]; then echo "0 0"; else printf "stty %s %s %s %s\\n" "$@"; fi')
        self.fake("su", 'printf "su %s\\n" "$*"')

    def fake(self, name, script):
        path = self.root / name
        path.write_text("#!/bin/sh\n" + script + "\n")
        path.chmod(0o755)

    def invoke(self, *args):
        env = dict(os.environ, PATH=f"{self.root}:/usr/bin:/bin")
        return subprocess.check_output(["sh", str(self.launcher), *args], env=env, text=True).splitlines()

    def test_selected_local_console_starts_once(self):
        (self.root / "cmdline").write_text("quiet uflinux.installer=local\n")
        self.assertEqual(self.invoke("serial", "ttyS0", "115200", "vt100"),
                         ["-L", "115200", "ttyS0", "vt100"])
        args = ("local", "tty2", "38400", "linux")
        self.assertEqual(self.invoke(*args), ["chvt 2", "-i", "-n", "-l", str(self.launcher),
                                             "38400", "tty2", "linux"])
        self.assertEqual(self.invoke(*args), ["38400", "tty2", "linux"])

    def test_serial_readiness_and_fallback(self):
        (self.root / "cmdline").write_text("uflinux.installer=serial\n")
        args = ("serial", "ttyAMA0", "115200", "vt100")
        normal = ["-L", "115200", "ttyAMA0", "vt100"]
        (self.root / "live").unlink()
        self.assertEqual(self.invoke(*args), normal)
        (self.root / "live").touch()
        self.assertEqual(self.invoke(*args), ["-i", "-n", "-l", str(self.launcher), *normal])
        self.assertEqual(self.invoke(*args), normal)
        self.assertEqual(self.invoke("--"), ["stty rows 24 cols 80",
                                            f"su -s /bin/sh live -c exec {self.root / 'tui'} --boot-console"])

    def test_both_consoles_have_independent_one_shot_launches(self):
        (self.root / "cmdline").write_text("uflinux.installer=both\n")
        local = ("local", "tty2", "38400", "linux")
        serial = ("serial", "ttyS0", "115200", "vt100")
        self.assertIn("-n", self.invoke(*serial))
        self.assertIn("-n", self.invoke(*local))
        self.assertEqual(self.invoke(*local), ["38400", "tty2", "linux"])
        self.assertEqual(self.invoke(*serial), ["-L", "115200", "ttyS0", "vt100"])

    def test_standard_boot_keeps_normal_getty(self):
        (self.root / "cmdline").write_text("quiet splash\n")
        self.assertEqual(self.invoke("local", "tty2", "38400", "linux"), ["38400", "tty2", "linux"])
        self.assertEqual(list(self.root.glob("started-*")), [])
