"""The same GRUB menu drives both PC firmware modes."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
MENU = ROOT / "aports/uflinux/uflinux-boot-menu"
INITRDS = "/boot/amd-ucode.img /boot/intel-ucode.img /boot/initramfs"
# The generator reads the policy from this path only, so the tests point it at
# a temporary file by way of the copy made below.
POLICY = MENU.read_text().replace("/etc/uflinux/boot.conf", "$TEST_BOOT_CONF")


class DevicePcProfileTests(unittest.TestCase):
    def menu(self, options="", policy=None, environment=None, variant="installed"):
        """Render a menu with the given inherited options and boot.conf policy."""
        with tempfile.TemporaryDirectory() as temporary:
            conf = Path(temporary) / "boot.conf"
            if policy is not None:
                conf.write_text(policy)
            # The generator only runs when invoked under its own name, so the
            # copy has to keep it.
            script = Path(temporary) / "uflinux-boot-menu"
            script.write_text(POLICY)
            env = dict(os.environ, TEST_BOOT_CONF=str(conf))
            for override in ("UFLINUX_MITIGATIONS", "UFLINUX_BOOT_MENU"):
                env.pop(override, None)
            env.update(environment or {})
            return subprocess.check_output(
                ["sh", str(script), "/boot/vmlinuz", INITRDS, "", options, "/boot/grub", variant],
                text=True, env=env)

    def command_lines(self, result):
        return [line.strip() for line in result.splitlines() if line.strip().startswith("linux ")]

    def test_all_modes_keep_root_and_microcode(self):
        initrds = "/boot/amd-ucode.img /boot/intel-ucode.img /boot/initramfs"
        command = ["sh", str(MENU), "/boot/vmlinuz", initrds, "",
                   "root=UUID=abc rootfstype=f2fs quiet console=ttyS0,115200", "/boot/grub"]
        result = subprocess.check_output(command, text=True)
        self.assertEqual(result.count(f"initrd {initrds}"), 3)
        self.assertEqual(result.count("root=UUID=abc"), 3)
        self.assertEqual(result.count("quiet splash"), 1)
        self.assertIn("loglevel=7 ignore_loglevel debug_init plymouth.enable=0", result)
        self.assertIn("plymouth.enable=0 rc_runlevel=tty", result)
        self.assertIn("fwsetup --is-supported", result)

    def test_live_menu_directs_each_installer_to_one_console(self):
        inherited = "quiet console=tty0 console=ttyAMA0,115200 uflinux.installer=wrong"
        result = self.menu(inherited, variant="live")
        self.assertIn("set default=0", result)
        self.assertIn("'UFLinux (Text-based Installer)' --id uflinux-text-installer --hotkey=t", result)
        self.assertIn("'UFLinux (Serial Installer)' --id uflinux-serial-installer --hotkey=i", result)
        self.assertNotIn("TTY only", result)
        standard, debug, local, serial = self.command_lines(result)
        for line in (standard, debug):
            self.assertNotIn("uflinux.installer=", line)
        for line, console in ((local, "local"), (serial, "serial")):
            self.assertIn(f"quiet plymouth.enable=0 rc_runlevel=tty uflinux.installer={console}", line)
            self.assertIn("console=tty0 console=ttyAMA0,115200", line)
            self.assertEqual(line.count("uflinux.installer="), 1)
        installed = self.menu(inherited)
        self.assertIn("'UFLinux (TTY only)' --id uflinux-tty --hotkey=t", installed)
        self.assertNotIn("uflinux.installer=", installed)

    def test_every_entry_boots_with_mitigations_off(self):
        # The default has to reach all three entries, or the entry the user
        # picks silently keeps the slower kernel default.
        result = self.menu("root=UUID=abc rootfstype=f2fs console=ttyS0,115200")
        lines = self.command_lines(result)
        self.assertEqual(len(lines), 3)
        for line in lines:
            self.assertEqual(line.count("mitigations="), 1, line)
            self.assertIn("mitigations=off", line)

    def test_a_missing_policy_file_still_means_off(self):
        self.assertIn("mitigations=off", self.menu("root=UUID=abc", policy=""))

    def test_the_installed_policy_enables_the_workarounds(self):
        result = self.menu("root=UUID=abc", policy="# comment\nmitigations=auto\n")
        for line in self.command_lines(result):
            self.assertEqual(line.count("mitigations=auto"), 1, line)

    def test_an_unreadable_policy_value_falls_back_to_off(self):
        # Only the two documented states exist; a typo must not boot with the
        # kernel default, which is the expensive choice.
        for value in ("nosync", "", "OFF"):
            with self.subTest(value=value):
                result = self.menu("root=UUID=abc", policy="mitigations=%s\n" % value)
                self.assertIn("mitigations=off", " ".join(self.command_lines(result)))

    def test_an_inherited_token_is_replaced_not_duplicated(self):
        # A vendor command line, or a boot.conf that changed after the entry was
        # first written, must not leave two mitigations words behind.
        result = self.menu("mitigations=auto mitigations=none root=UUID=abc",
                           policy="mitigations=auto\n")
        for line in self.command_lines(result):
            self.assertEqual(line.count("mitigations="), 1, line)
            self.assertIn("mitigations=auto", line)
            self.assertIn("root=UUID=abc", line)

    def test_the_caller_override_wins_over_the_policy_file(self):
        # The installer and the image build pass the target root's policy here,
        # because they run before it is the running system's.
        result = self.menu("root=UUID=abc", policy="mitigations=auto\n",
                           environment={"UFLINUX_MITIGATIONS": "off"})
        for line in self.command_lines(result):
            self.assertEqual(line.count("mitigations="), 1, line)
            self.assertIn("mitigations=off", line)

    def test_the_media_shows_the_menu_for_five_seconds(self):
        # The shipped policy, and a machine that has never recorded a choice.
        result = self.menu("root=UUID=abc", policy="mitigations=off\nboot_menu=menu\n")
        self.assertIn("set uflinux_menu=1", result)
        self.assertIn("set timeout=5", result)

    def test_an_installed_machine_boots_straight_through_the_boot_loader(self):
        result = self.menu("root=UUID=abc", policy="mitigations=off\nboot_menu=hidden\n")
        self.assertIn("set uflinux_menu=0", result)
        # The countdown is only asked for inside the block the line guards, so a
        # hidden menu never sets a video mode and the screen is never repainted.
        guard = result.index('if [ "$uflinux_menu" = 1 ]; then')
        self.assertLess(result.index("set uflinux_menu=0"), guard)
        self.assertLess(guard, result.index("set timeout=5"))
        self.assertLess(guard, result.index("set gfxmode="))
        self.assertLess(guard, result.index("loadfont"))
        self.assertLess(guard, result.index("gfxterm"))

    def test_an_unreadable_menu_value_keeps_the_menu_visible(self):
        # The safe reading of a hand-edited file is to show the entries: a typo
        # must not cost access to the recovery entries and the firmware setup.
        for value in ("hiddenish", "", "HIDDEN"):
            with self.subTest(value=value):
                result = self.menu("root=UUID=abc", policy="boot_menu=%s\n" % value)
                self.assertIn("set uflinux_menu=1", result)

    def test_the_caller_decides_the_menu_of_a_machine_being_installed(self):
        # The live session always shows its own menu, so the installer passes the
        # choice for the target rather than letting the media's file decide.
        result = self.menu("root=UUID=abc", policy="boot_menu=menu\n",
                           environment={"UFLINUX_BOOT_MENU": "hidden"})
        self.assertIn("set uflinux_menu=0", result)

    def test_one_line_records_the_menu_choice(self):
        # The Settings helper rewrites this line and nothing else, so a second
        # copy would leave it guessing which one the boot loader obeys.
        for policy in ("boot_menu=menu\n", "boot_menu=hidden\n"):
            result = self.menu("root=UUID=abc", policy=policy)
            self.assertEqual(len([line for line in result.splitlines()
                                  if line.startswith("set uflinux_menu=")]), 1)
            self.assertEqual(result.count("set timeout="), 2, result)

    def test_the_memory_tester_is_offered_without_a_version(self):
        # The payload the entry chainloads is named without its version, so the
        # label says nothing a release bump could get wrong.
        result = self.menu("root=UUID=abc")
        self.assertIn("'Memtest86+' --id memtest", result)
        self.assertNotIn("Memtest86+ ", result)

    def test_the_serial_console_stays_available_with_a_hidden_menu(self):
        # Headless machines are exactly the ones where the menu is worthless, so
        # the serial console is configured before the menu is decided.
        result = self.menu("root=UUID=abc", policy="boot_menu=hidden\n")
        guard = result.index('if [ "$uflinux_menu" = 1 ]; then')
        self.assertLess(result.index("if serial --unit=0"), guard)
