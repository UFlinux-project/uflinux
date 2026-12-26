"""Device resizing must fit into Alpine's filesystem startup ordering."""
from graphlib import TopologicalSorter
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DeviceBootOrderTests(unittest.TestCase):
    def test_resize_does_not_deadlock_filesystem_startup(self):
        # Relevant edges from Alpine's modules, hwclock, fsck, root,
        # localmount and bootmisc services. 'clock' is provided by hwclock.
        graph = {
            "modules": set(),
            "clock": {"modules"},
            "fsck": {"clock", "modules"},
            "root": {"clock", "fsck"},
            "localmount": {"fsck", "root", "clock", "modules"},
            "bootmisc": {"localmount", "clock", "root"},
            "uflinux-device": set(),
        }
        # Source the real service with dependency commands stubbed out; start()
        # is only defined, so no disk or filesystem commands are executed.
        script = '''
need() { printf 'after %s\\n' "$@"; }
after() { printf 'after %s\\n' "$@"; }
before() { printf 'before %s\\n' "$@"; }
. "$1"
depend
'''
        edges = subprocess.check_output(
            ["sh", "-c", script, "sh", str(ROOT / "aports/uflinux/uflinux-device.initd")],
            text=True)
        for line in edges.splitlines():
            direction, service = line.split()
            if direction == "after":
                graph["uflinux-device"].add(service)
            else:
                graph.setdefault(service, set()).add("uflinux-device")
        order = list(TopologicalSorter(graph).static_order())
        self.assertLess(order.index("fsck"), order.index("uflinux-device"))
        self.assertLess(order.index("localmount"), order.index("uflinux-device"))
        self.assertLess(order.index("uflinux-device"), order.index("uflinux-zram"))

    def test_initramfs_hands_over_a_read_only_root_for_checks(self):
        profile = (ROOT / "profiles/device-rootfs.sh").read_text()
        assignment = next(line for line in profile.splitlines() if line.startswith('rootargs='))
        for rootfs in ("xfs",):
            with self.subTest(rootfs=rootfs):
                args = subprocess.check_output(
                    ["sh", "-c", 'root_partuuid=test; rootfs="$1"; ' + assignment
                     + '; printf "%s" "$rootargs"', "sh", rootfs], text=True).split()
                self.assertIn("rootflags=ro", args)
                self.assertIn("root=UUID=test", args)

    def test_the_generated_kernel_command_line_keeps_the_root_and_policy(self):
        # Raspberry Pi writes boot_arguments output straight into cmdline.txt,
        # so the hand-over arguments and the mitigation policy have to survive
        # that trip together.
        profile = (ROOT / "profiles/device-rootfs.sh").read_text()
        assignment = next(line for line in profile.splitlines() if line.startswith('rootargs='))
        script = '''
root_partuuid=test; rootfs="$1"; %s
. "$2"
boot_arguments standard "console=ttyS0,115200n8 $rootargs"
''' % assignment
        line = subprocess.check_output(
            ["sh", "-c", script, "sh", "xfs", str(ROOT / "aports/uflinux/uflinux-boot-menu")],
            text=True).split()
        self.assertIn("root=UUID=test", line)
        self.assertIn("rootflags=ro", line)
        self.assertIn("mitigations=off", line)


class OpenRcRecoveryTests(unittest.TestCase):
    def test_only_persistent_services_get_restart_defaults(self):
        defaults = ROOT / "aports/uflinux/uflinux-supervision.conf"
        script = """
            RC_SVCNAME=$1
            . "$2"
            echo "${supervisor-}" "${respawn_delay-}" "${respawn_max-}" "${respawn_period-}"
        """
        supervised = ("connman", "iwd", "uflinux-device", "uflinux-acpid")
        for service in (*supervised, "dbus", "greetd", "elogind", "connman-vpn",
                        "uflinux-bluetooth", "uflinux-routes", "uflinux-zram", ""):
            with self.subTest(service=service):
                settings = subprocess.check_output(
                    ["sh", "-ec", script, "sh", service, defaults], text=True, env={}).split()
                expected = ["supervise-daemon", "3", "5", "60"] if service in supervised else []
                self.assertEqual(settings, expected)

    def test_acpid_keeps_its_own_pid_with_supervision(self):
        script = """
            supervisor=$1
            . "$2"
            echo "$pidfile"
            echo "$command_args"
        """
        for supervisor in ("supervise-daemon", "start-stop-daemon"):
            pidfile, args = subprocess.check_output(
                ["sh", "-ec", script, "sh", supervisor, ROOT / "settings/data/uflinux-acpid.initd"],
                text=True).splitlines()
            self.assertIn("-p /run/uflinux-acpid.pid ", args)
            self.assertEqual(pidfile == "/run/uflinux-acpid.pid", supervisor == "start-stop-daemon")
