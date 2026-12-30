"""Exercise the early-init wrapper without mounting or starting a daemon."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WRAPPER = ROOT / "aports/uflinux/uflinux-initramfs-init"
DEVICE_PROFILE = ROOT / "profiles/device-rootfs.sh"


class InitramfsWrapperTest(unittest.TestCase):
    def run_wrapper(self, source):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            original = directory / "alpine-init"
            patched = directory / "patched-init"
            busybox = directory / "busybox"
            original.write_text(source)
            busybox.write_text('#!/bin/sh\nexec "$@"\n')
            busybox.chmod(0o755)
            wrapper = WRAPPER.read_text().replace('/bin/busybox', str(busybox))
            wrapper = wrapper.replace('/usr/share/mkinitfs/initramfs-init', str(original))
            wrapper = wrapper.replace('/tmp/uflinux-init', str(patched))
            subprocess.run(['sh', '-c', wrapper], check=True)
            return patched.read_text() if patched.exists() else None

    def test_power_live_handoff_uses_one_getty_on_the_selected_console(self):
        launcher = "hvc0::respawn:/usr/libexec/uflinux-live-console serial hvc0 115200 vt100\n"
        extra = "hvc1::respawn:/sbin/getty -L 0 hvc1 vt100\n"
        installed = "hvc0::respawn:/sbin/getty -L 115200 hvc0 vt100\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "etc").mkdir()
            tab = root / "etc/inittab"
            active = root / "active"
            hook = WRAPPER.with_name("uflinux-initramfs-splash").read_text()
            hook = hook.replace("/sys/class/tty/console/active", str(active))
            for console, before, expected in [
                ("tty0 hvc1", launcher + extra, launcher.replace("hvc0", "hvc1")),
                ("hvc1", launcher, launcher.replace("hvc0", "hvc1")),
                ("hvc0", launcher, launcher),
                ("hvc1", installed, installed),
            ]:
                tab.write_text(before)
                active.write_text(console + "\n")
                subprocess.run(["sh", "-c", hook, "hook", "handoff", tmp], check=True)
                self.assertEqual(tab.read_text(), expected)

    def test_injects_both_boot_paths_and_handoffs(self):
        script = '''exit 0
recovery_shell() {
 echo "Entering recovery"
}
# shared memory area (later system will need it)
# read the kernel options.
# workaround for vmware
$MOCK mount -t tmpfs -o "$rootflags" tmpfs "$sysroot"
if [ "$SINGLEMODE" = "yes" ]; then
 :
fi
cat "$ROOT"/proc/mounts 2>/dev/null | while read -r _dev DIR _type _opts ; do :; done
if [ "$SINGLEMODE" = "yes" ]; then
 :
fi
\tif echo "$KOPT_modules $rootfstype" | grep -qw btrfs; then
\t\t/sbin/btrfs device scan >/dev/null || \\
\t\t\techo "Failed to scan devices for btrfs filesystem."
\tfi
cat "$ROOT"/proc/mounts 2>/dev/null | while read -r _dev DIR _type _opts ; do :; done
'''
        patched = self.run_wrapper(script)
        self.assertEqual(patched.count('uflinux-initramfs-splash live-root'), 1)
        self.assertIn('/desktop.sha256', patched)
        self.assertLess(patched.index("uflinux-bootsplash stop"), patched.index("Entering recovery"))
        self.assertEqual(patched.count('uflinux-initramfs-splash prepare'), 1)
        self.assertEqual(patched.count('uflinux-initramfs-splash start'), 3)
        self.assertEqual(patched.count('uflinux-initramfs-splash handoff'), 2)
        self.assertLess(patched.index('uflinux-initramfs-splash prepare'),
                        patched.index('uflinux-initramfs-splash start'))
        self.assertNotIn("uflinux-initramfs-resize", patched)

    def test_unknown_alpine_init_boots_without_injection(self):
        self.assertIsNone(self.run_wrapper('exit 0\n# upstream structure changed\n'))

    def test_device_profile_ships_what_the_wrapper_execs(self):
        # mkinitfs -i replaces /init but never copies Alpine's initramfs-init,
        # and device images do not use the feature that normally provides it,
        # so the profile has to list the wrapper's own dependencies.
        profile = DEVICE_PROFILE.read_text()
        listed = re.search(r'^initramfs_boot_files="([^"]*)"', profile, re.M)
        self.assertIsNotNone(listed, "profile must name the wrapper's files")
        files = listed.group(1).split()
        self.assertIn("usr/share/mkinitfs/initramfs-init", files)
        for hook in re.findall(r"/usr/libexec/[a-z-]+", WRAPPER.read_text()):
            self.assertIn(hook.lstrip("/"), files, hook)
        # Listing them is only half of it: mkinitfs drops missing entries
        # silently, so the profile has to fail the build instead.
        self.assertIn("$initramfs_boot_files", profile.split("for file in")[1])

    def test_thin_initramfs(self):
        self.assertIn("lvm uflinux-thin", DEVICE_PROFILE.read_text())
        self.assertIn("thin_check", (ROOT / "aports/uflinux/APKBUILD").read_text())

    def test_device_profile_ships_early_modules(self):
        # The initramfs only loads what /etc/modules names, and no package owns
        # that file, so a board whose display chain is made of loadable drivers
        # depends on the profile writing it and handing it to mkinitfs.
        profile = DEVICE_PROFILE.read_text()
        self.assertIn("UFLINUX_INITRAMFS_MODULES", profile)
        self.assertIn("initramfs_generated_files=\"etc/modules\"", profile)
        self.assertIn("$initramfs_generated_files", profile.split("custom_files=")[1])
        self.assertIn("$initramfs_generated_files", profile.split("for file in")[1])
        # The generated file has to exist before mkinitfs runs, or it is skipped.
        self.assertLess(profile.index("initramfs_generated_files=\"etc/modules\""),
                        profile.index("/sbin/mkinitfs"))


if __name__ == '__main__':
    unittest.main()
