"""Regress retained QMP closures preventing a second power-button connection."""
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from vm_control import qmp, memory_mib, check_boot_errors, expect_login_prompt, auth_controls, masked_length, greeter_button, live_choices, press_key, DOAS_PROMPT, PASSWORD_PROMPT, SHELL_PROMPT, root_filesystem


class GreeterTests(unittest.TestCase):
    def test_masked_length_ignores_blinking_caret(self):
        for background in (30, 240):
            pixels = bytearray([background] * (380 * 40 * 3))
            for x in range(380):
                for y in range(40):
                    if (40 <= x < 250 and x % 10 < 6 and 17 <= y < 23) or x == 251:
                        i = (380 * y + x) * 3
                        pixels[i:i+3] = bytes([255 - background] * 3)
            frame = b'P6\n380 40\n255\n' + pixels
            self.assertEqual(masked_length(frame, dict(x=0, width=380), (100, 20)), 21)

    def test_auth_controls_require_painted_button_in_dialog(self):
        dialog = dict(x=0, y=0, width=290, height=225)
        entry, button = auth_controls(self.frame(password=True), dialog)
        self.assertEqual(button, (190, 185, 300, 230))
        self.assertEqual(entry, (190, 147, 300, 230))
        self.assertIsNone(auth_controls(self.frame(password=True, button=False), dialog))
        self.assertIsNone(auth_controls(self.frame(password=True), dict(dialog, x=200)))

    def frame(self, password=False, button=True):
        width, height = 300, 230
        pixels = bytearray(bytes((33, 33, 36)) * width * height)
        def blue(x, y):
            offset = (y * width + x) * 3
            pixels[offset:offset + 3] = bytes((53, 132, 228))
        if button:
            for y in range(170 if password else 140, 200 if password else 170):
                for x in range(150, 230):
                    blue(x, y)
        if password:
            for y in range(80, 158):
                for x in range(30, 270):
                    if y < 82 or y >= 156 or x < 32 or x >= 268:
                        blue(x, y)
        return f'P6\n{width} {height}\n255\n'.encode() + pixels

    def test_password_focus_outline_does_not_hide_prompt_transition(self):
        initial = greeter_button(self.frame())
        password = greeter_button(self.frame(password=True))
        self.assertGreaterEqual(password[1], initial[1] + 10)
        self.assertIn(password[0], range(150, 230))
        self.assertIn(password[1], range(170, 200))

    def test_unrendered_frame_is_not_ready(self):
        self.assertIsNone(greeter_button(self.frame(button=False)))

    def test_truncated_frame_is_rejected(self):
        with self.assertRaisesRegex(RuntimeError, 'screenshot format'):
            greeter_button(self.frame()[:-1])


class LiveChoiceTests(unittest.TestCase):
    def test_sidebar_is_ignored_when_finding_try(self):
        width, height = 1280, 800
        pixels = bytearray(width * height * 3)
        def rect(x, y, w, h):
            for row in range(y, y + h):
                start = (row * width + x) * 3
                pixels[start:start + 3*w] = bytes((53, 132, 228)) * w
        def frame():
            return f'P6\n{width} {height}\n255\n'.encode() + pixels
        rect(10, 70, 220, 32)
        self.assertIsNone(live_choices(frame()))
        rect(770, 415, 360, 140)
        trial, install = live_choices(frame())
        self.assertIn(trial[0], range(390, 750))
        self.assertIn(install[0], range(770, 1130))
        self.assertIn(trial[1], range(415, 555))
        with self.assertRaises(RuntimeError):
            live_choices(frame()[:-1])


class ControlTests(unittest.TestCase):
    def test_repeated_password_letters_have_separate_key_presses(self):
        held = set()
        typed = []
        def keyboard(command, arguments):
            self.assertEqual(command, 'input-send-event')
            for event in arguments['events']:
                key = event['data']['key']['data']
                if event['data']['down']:
                    if key not in held:
                        typed.append(key)
                    held.add(key)
                else:
                    held.discard(key)
        with patch('vm_control.time.sleep'):
            press_key(keyboard, 's')
            press_key(keyboard, 's')
        self.assertEqual(typed, ['s', 's'])
        self.assertFalse(held)

    def test_context_releases_connection_while_callback_remains_referenced(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            closed = threading.Event()
            failures = []
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(str(state / "qmp.sock"))
                server.listen(2)
                server.settimeout(2)

                def serve():
                    try:
                        for _ in range(2):
                            connection, _ = server.accept()
                            with connection, connection.makefile("rwb", buffering=0) as stream:
                                connection.settimeout(2)
                                stream.write(b'{"QMP": {}}\n')
                                while raw := stream.readline():
                                    request = json.loads(raw)
                                    stream.write(json.dumps({"return": request["execute"]}).encode() + b"\n")
                            closed.set()
                    except Exception as error:
                        failures.append(error)
                        closed.set()

                worker = threading.Thread(target=serve, daemon=True)
                worker.start()
                with qmp(state) as first:
                    self.assertEqual(first("query-status"), "query-status")
                self.assertTrue(closed.wait(1), "The retained callback still owns the QMP stream")
                self.assertIsNotNone(first)  # Match the VM runner's local-variable lifetime.
                with qmp(state) as second:
                    self.assertEqual(second("query-status"), "query-status")
                worker.join(3)
                self.assertFalse(worker.is_alive())
                self.assertEqual(failures, [])


class BootTests(unittest.TestCase):
    def test_firmware_failure_does_not_wait_for_login_timeout(self):
        class Console:
            def __init__(self, result): self.result = result
            def expect(self, patterns):
                self.patterns = patterns
                return self.result
        console = Console(1)
        with self.assertRaisesRegex(RuntimeError, "could not find a bootable device"):
            expect_login_prompt(console)
        self.assertTrue(any("No bootable option" in pattern for pattern in console.patterns))
        with self.assertRaisesRegex(RuntimeError, "out of resources loading the initramfs"):
            expect_login_prompt(Console(2))
        expect_login_prompt(Console(0))

    def test_live_budget_does_not_change_installed_acceptance_budget(self):
        # Three quarters of this is the live root's tmpfs, and the desktop plus the
        # browser the media installs at boot have to fit in it with room left for
        # the installer to unpack the same browser into the target.
        self.assertEqual(memory_mib(), 8192)
        self.assertEqual(memory_mib(installed=True), 512)

    def test_shell_prompt_matches_the_shipped_prompt_and_plain_shells(self):
        # etc/profile.d/30-uflinux-prompt.sh paints the arrow in colour, so the
        # console really shows the escape sequences around it.
        self.assertRegex("\x1b[1;36mlive@uflinux \x1b[0m~ \x1b[36m❯ \x1b[0m", SHELL_PROMPT)
        for prompt in ("uflinux:~ # ", "[alice@uflinux ~]$ "):
            self.assertRegex(prompt, SHELL_PROMPT)
        # Waiting on the prompt must not be satisfied by the login banner.
        self.assertNotRegex("Welcome to UFLinux\r\n\r\nuflinux login: ", SHELL_PROMPT)

    def test_password_prompt_matches_doas_and_getty(self):
        # doas names the account and lowercases the word, getty does not. The
        # installer asks "Password for alice:", which the boot tests match in full.
        self.assertRegex("doas (alice@uflinux) password: ", PASSWORD_PROMPT)
        self.assertRegex("Password: ", PASSWORD_PROMPT)

    def test_doas_reprompt_is_matched_without_matching_the_shell(self):
        # An expired ticket re-prompts in the middle of a guest command, and the
        # diagnostics path must answer it instead of waiting for the exit marker.
        self.assertRegex("\r\ndoas (alice@uflinux) password: ", DOAS_PROMPT)
        # The echoed command line and the prompt must not look like a re-prompt.
        for text in ("doas sh -ec 'ps -o pid'\r\n",
                     "\x1b[1;36malice@uflinux \x1b[0m~ \x1b[36m❯ \x1b[0m"):
            self.assertNotRegex(text, DOAS_PROMPT)

    def test_root_filesystem_probe_needs_no_util_linux(self):
        # The installed system has no findmnt, so the probe may only use the
        # shell and mount table that alpine-base always provides.
        probe = root_filesystem("xfs")
        self.assertNotIn("findmnt", probe)
        with tempfile.TemporaryDirectory() as temporary:
            mounts = Path(temporary) / "mounts"
            command = probe.replace("/proc/mounts", str(mounts))
            for expected, table in ((0, "/dev/vda2 / xfs rw,relatime 0 0\n"
                                          "tmpfs /run tmpfs rw 0 0\n"),
                                    (1, "/dev/vda2 /home xfs rw 0 0\n"
                                          "tmpfs /run tmpfs rw 0 0\n"),
                                    (1, "/dev/vda2 / ext4 rw 0 0\n")):
                mounts.write_text(table)
                self.assertEqual(subprocess.run(["sh", "-c", command]).returncode, expected, table)

    def test_partial_apk_installation_fails_even_if_login_succeeds(self):
        for error in ("ERROR: System state may be inconsistent: failed to write database: No space left on device",
                      "ERROR: papirus-icon-theme: failed to extract icon.svg: No space left on device"):
            console = f"100%\r\n{error}\r\nuflinux login: "
            with self.assertRaisesRegex(RuntimeError, "Guest boot failed.*No space left on device"):
                check_boot_errors(console)

    def test_fatal_kernel_errors_fail_and_normal_boot_warnings_do_not(self):
        for message in ("Out of memory: Killed process 42 (apk)", "Kernel panic - not syncing"):
            with self.assertRaises(RuntimeError):
                check_boot_errors(message)
        check_boot_errors("WARNING: opening from cache https://example.org/APKINDEX.tar.gz: No such file or directory\nWelcome to Alpine Linux")
