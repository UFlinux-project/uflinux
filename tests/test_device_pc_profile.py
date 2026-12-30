"""The same GRUB menu drives both PC firmware modes."""
import os
from pathlib import Path
import shutil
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

    def test_grub_accepts_all_menu_variants(self):
        checker = shutil.which("grub-script-check") or shutil.which("grub2-script-check")
        if not checker:
            self.skipTest("GRUB script checker unavailable")
        for variant in ("live", "installed", "nvidia", "legacy", "driver-block", "nvdriver-block"):
            with self.subTest(variant=variant):
                config = self.menu("root=UUID=abc rw", variant=variant)
                subprocess.run([checker], input=config, text=True, check=True)

    def test_nvdriver_boot_block_uses_distinct_entries(self):
        config = self.menu("root=UUID=abc rw", variant="nvdriver-block")
        self.assertTrue(config.startswith("# uflinux-nvdriver begin\n"))
        self.assertTrue(config.endswith("# uflinux-nvdriver end\n"))
        for mode in ("standard", "debug", "tty"):
            self.assertIn(f"--id uflinux-nvdriver-{mode}", config)
        self.assertNotIn("gpu_unlock", config)

    def test_all_modes_keep_root_and_microcode(self):
        initrds = "/boot/amd-ucode.img /boot/intel-ucode.img /boot/initramfs"
        command = ["sh", str(MENU), "/boot/vmlinuz", initrds, "",
                   "root=UUID=abc rootfstype=xfs quiet console=ttyS0,115200", "/boot/grub"]
        result = subprocess.check_output(command, text=True)
        self.assertEqual(result.count(f"initrd {initrds}"), 3)
        self.assertEqual(result.count("root=UUID=abc"), 3)
        self.assertEqual(result.count("quiet splash"), 1)
        self.assertIn("loglevel=7 ignore_loglevel debug_init plymouth.enable=0", result)
        self.assertIn("plymouth.enable=0 rc_runlevel=tty", result)
        self.assertIn("fwsetup --is-supported", result)

    def test_power_serial_boot_paths(self):
        checker = shutil.which("grub-script-check") or shutil.which("grub2-script-check")
        for port, other in (("hvc0", "hvc1"), ("hvc1", "hvc0")):
            for variant in ("live", "installed"):
                with self.subTest(port=port, variant=variant):
                    consoles = f"console={port}" if variant == "live" else f"console=tty0 console={port},115200"
                    opts = (f"root=UUID=abc {consoles} modules=ipr rc_runlevel=tty "
                            "usbdelay=60 quiet splash loglevel=1 uflinux.smooth_boot=1")
                    menu = self.menu(opts, variant=variant)
                    if checker:
                        subprocess.run([checker], input=menu, text=True, check=True)
                    self.assertIn("terminal_input console", menu)
                    self.assertIn("terminal_output console", menu)
                    self.assertNotIn("gfxterm", menu)
                    self.assertNotIn("function uflinux_stock", menu)
                    lines = self.command_lines(menu)
                    self.assertEqual(len(lines), 6 if variant == "live" else 3)
                    for i, line in enumerate(lines):
                        words = line.split()
                        for arg in ("root=UUID=abc", "modules=ipr", "usbdelay=60",
                                    "loglevel=8", "plymouth.enable=0"):
                            self.assertIn(arg, words)
                        self.assertFalse({"quiet", "splash", "uflinux.smooth_boot=1", "loglevel=1"} & set(words))
                        self.assertEqual([w for w in words if w.startswith("console=")],
                                         ["console=tty0", "console=" + (port if i < 3 else other)])
                        self.assertEqual("rc_runlevel=tty" in words, i % 3 != 0)
                        self.assertEqual("debug_init" in words, i % 3 == 2)
                        self.assertEqual("uflinux.installer=both" in words, variant == "live" and i % 3 == 1)
                    if variant == "live":
                        for name in (port, other):
                            self.assertIn(f"Text installer (POWER {name})", menu)
                            self.assertIn(f"Debug mode (POWER {name})", menu)
                    else:
                        self.assertIn("set default=0", menu)
                        self.assertIn("menuentry 'Start UFlinux' --id uflinux-standard", menu.split("linux /")[0])
                        self.assertIn("menuentry 'UFlinux serial console'", menu)

    def test_live_menu_has_one_installer_for_both_consoles(self):
        inherited = "quiet console=tty0 console=ttyAMA0,115200 uflinux.installer=wrong"
        result = self.menu(inherited, variant="live")
        self.assertIn("set default=0", result)
        self.assertIn("'Text installer' --id uflinux-text-installer --hotkey=t", result)
        self.assertNotIn("Serial Installer", result)
        self.assertNotIn("TTY only", result)
        standard, debug, terminal = self.command_lines(result)
        for line in (standard, debug):
            self.assertNotIn("uflinux.installer=", line)
        self.assertIn("quiet plymouth.enable=0 rc_runlevel=tty uflinux.installer=both", terminal)
        self.assertIn("console=tty0 console=ttyAMA0,115200", terminal)
        self.assertEqual(terminal.count("uflinux.installer="), 1)
        installed = self.menu(inherited)
        self.assertIn('menuentry "$tty_title" --id uflinux-tty --hotkey=t', installed)
        self.assertIn("set tty_title='Console only'", installed)
        self.assertIn("submenu 'Advanced options' --id uflinux-advanced --hotkey=a", installed)
        self.assertNotIn("submenu ", result)
        self.assertIn("menuentry 'Try or install UFlinux'", result)
        self.assertLess(installed.index("submenu "), installed.index("--id uflinux-debug"))
        self.assertLess(installed.index("--id memtest"), installed.index("--id firmware"))
        self.assertNotIn("uflinux.installer=", installed)

    def test_every_entry_boots_with_mitigations_off(self):
        # The default has to reach all three entries, or the entry the user
        # picks silently keeps the slower kernel default.
        result = self.menu("root=UUID=abc rootfstype=xfs console=ttyS0,115200")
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

    def test_live_media_always_shows_the_menu_for_thirty_seconds(self):
        for policy, environment in (
            (None, None),
            ("boot_menu=hidden\n", None),
            ("boot_menu=menu\n", {"UFLINUX_BOOT_MENU": "hidden"}),
        ):
            with self.subTest(policy=policy, environment=environment):
                result = self.menu(policy=policy, environment=environment, variant="live")
                self.assertIn("set uflinux_menu=1\n", result)
                self.assertIn('if [ "$uflinux_menu" = 1 ]; then\n'
                              '    set timeout=30\n    set timeout_style=menu\n', result)

    def test_an_installed_machine_can_show_the_menu_for_five_seconds(self):
        result = self.menu("root=UUID=abc", policy="mitigations=off\nboot_menu=menu\n")
        self.assertIn("set uflinux_menu=1", result)
        self.assertIn("set timeout=5\n", result)
        self.assertIn("set timeout=5\n    set timeout_style=menu", result)

    def test_an_installed_machine_boots_straight_through_the_boot_loader(self):
        result = self.menu("root=UUID=abc", policy="mitigations=off\nboot_menu=hidden\n")
        self.assertIn("set timeout=0\n", result)
        self.assertIn("set uflinux_menu=0", result)
        # The countdown is only asked for inside the block the line guards, so a
        # hidden menu never sets a video mode and the screen is never repainted.
        self.assertIn("set timeout_style=hidden", result)
        self.assertIn("if keystatus --shift; then", result)
        guard = result.index('if [ "$show_menu" = 1 ]; then')
        self.assertLess(result.index("set uflinux_menu=0"), guard)
        self.assertLess(guard, result.index("set timeout=5"))
        self.assertLess(guard, result.index("set gfxmode="))
        self.assertLess(guard, result.index("source $ui/fonts.cfg"))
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
        self.assertIn("'Test memory (Memtest86+)' --id memtest", result)
        self.assertNotIn("Memtest86+ ", result)

    def test_no_implicit_uart_probe(self):
        menu = self.menu("root=UUID=abc", policy="boot_menu=hidden\n")
        self.assertIn('if [ "$uflinux_serial" = 1 ]; then\n    serial --unit=0', menu)
        self.assertNotIn("if serial --unit=0", menu)

    def test_smooth_boot_is_explicit_and_limited_to_installed_graphical_entries(self):
        flag = "uflinux.smooth_boot=1"
        for variant in ("installed", "nvidia", "nvdriver-block"):
            menu = self.menu(f"root=UUID=abc {flag} {flag}", variant=variant)
            for line in self.command_lines(menu):
                self.assertEqual(line.count(flag), int("quiet splash" in line))
                self.assertEqual(line.count("loglevel=1"), line.count(flag))
            self.assertIn("set gfxpayload=auto,1280x800x32,1024x768x32", menu)
        self.assertNotIn(flag, self.menu("root=UUID=abc"))
        self.assertNotIn(flag, self.menu(flag, variant="live"))

    def test_graphics_are_handed_to_standard_only(self):
        for variant in ("live", "installed"):
            menu = self.menu(variant=variant)
            header, standard, *recovery = menu.split("menuentry ")
            self.assertIn('set gfxpayload=keep', standard)
            self.assertIn('1024x768x32,800x600x32,640x480x32,auto,text', standard)
            self.assertNotIn("gfxpayload", "".join(recovery))
            self.assertIn("terminal_output --append gfxterm", header)
            self.assertIn("set gfxterm_font=", header)
            self.assertIn("set uflinux_page=main", header)
            self.assertIn("source $ui/fonts.cfg", header)
            self.assertNotIn('grub_platform" = efi', header)
