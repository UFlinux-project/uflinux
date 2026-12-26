"""Exercise the production lifecycle with fake devices/commands, never host DRM."""
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest
import time

ROOT = Path(__file__).resolve().parents[1]


class SplashTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.state = self.root / 'state'
        (self.root / 'dev/dri').mkdir(parents=True)
        self.cmdline = self.root / 'cmdline'
        self.cmdline.write_text('quiet console=ttyS0')
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        self.log = self.root / 'commands'
        self.log.touch()
        for name in ('plymouthd', 'plymouth', 'logger'):
            script = self.bin / name
            script.write_text('''#!/bin/sh
printf '%s %s\\n' "${0##*/}" "$*" >> "$SPLASH_TEST_LOG"
case "${0##*/}:$1" in
 plymouthd:*)
  [ "${FAIL_STAGE:-}" != daemon ] || exit 1
  for arg do case "$arg" in --pid-file=*) printf '%s\\n' "${SPLASH_TEST_PID:-99999999}" > "${arg#*=}";; esac; done ;;
 plymouth:show-splash)
  if [ -n "${EXPECT_CARD:-}" ]; then [ -c "$EXPECT_CARD" ] || exit 1; fi
  [ "${FAIL_STAGE:-}" != show ] || exit 1 ;;
 plymouth:quit) rm -f "$SPLASH_TEST_PIDFILE" ;;
esac
exit 0
''')
            script.chmod(0o755)
        original = (ROOT / 'aports/uflinux/uflinux-bootsplash').read_text()
        self.helper = self.root / 'helper'
        self.helper.write_text(original.replace('state=/run/uflinux-splash', 'state=' + str(self.state))
                               .replace('/run/uflinux-handoff', str(self.root / 'handoff'))
                               .replace('/run/uflinux-first-frame', str(self.root / 'frame'))
                               .replace('install -m 600 -o "$owner"', 'install -m 600')
                               .replace('/proc/cmdline', str(self.cmdline))
                               .replace('/dev/tty1', str(self.root / 'dev/tty1'))
                               .replace('/dev/dri/', str(self.root / 'dev/dri') + '/')
                               .replace('/dev/fb', str(self.root / 'dev/fb')))
        self.env = dict(os.environ, PATH=str(self.bin) + ':' + os.environ['PATH'],
                        SPLASH_TEST_LOG=str(self.log), SPLASH_TEST_PIDFILE=str(self.state / 'pid'),
                        FAIL_STAGE='')

    def devices(self):
        # Harmless character-device stand-ins. The renderer itself is mocked.
        (self.root / 'dev/tty1').symlink_to('/dev/null')
        (self.root / 'dev/dri/card0').symlink_to('/dev/null')

    def run_helper(self, action):
        subprocess.run(['sh', str(self.helper), action], env=self.env, check=True)

    def test_direct_rendering_before_udev(self):
        self.devices()
        self.state.mkdir(mode=0o700)
        (self.state / 'initramfs-ready').touch()
        self.helper.write_text(self.helper.read_text().replace('/run/udev/data', str(self.root / 'udev')))
        self.run_helper('start')
        self.assertIn('quiet console=ttyS0 plymouth.ignore-udev', self.log.read_text())

    def test_native_driver_replaced_card_zero_before_direct_rendering(self):
        self.devices()
        self.state.mkdir(mode=0o700)
        (self.state / 'initramfs-ready').touch()
        self.helper.write_text(self.helper.read_text().replace('/run/udev/data', str(self.root / 'udev')))
        card = self.root / 'dev/dri/card0'
        native = card.with_name('card1')
        card.rename(native)
        self.env['EXPECT_CARD'] = str(card)
        self.run_helper('start')
        self.assertTrue((self.state / 'shown').exists())
        self.assertFalse(card.is_symlink())
        self.assertTrue(native.is_char_device())
        # A daemon that acknowledged a request without holding a renderer
        # must be replaced once normal device discovery finishes.
        native.rename(card)
        self.run_helper('settled')
        self.assertEqual(self.log.read_text().count('plymouthd '), 2)
        self.assertTrue(card.is_char_device())

    def test_only_opted_in_graphical_boot_uses_private_theme_and_frame(self):
        self.devices()
        self.cmdline.write_text('quiet uflinux.smooth_boot=1 splash')
        self.helper.write_text(self.helper.read_text()
                               .replace('&& renderer_alive; then', '&& true; then')
                               .replace('install -d -m 750 -g greetd', 'install -d -m 750')
                               .replace('chgrp greetd "$frame" && ', ''))
        self.run_helper('start')
        self.assertIn('plymouth.splash=uflinux-boot', self.log.read_text())
        (self.state / 'frame-4x4').write_bytes(bytes(64))
        self.run_helper('release')
        frame = self.root / 'handoff/frame-4x4'
        self.assertEqual(frame.stat().st_mode & 0o777, 0o640)
        self.assertTrue((self.state / 'released').exists())
        self.assertFalse((self.state / 'export').exists())
        (self.root / 'frame').write_text('greeter crossfade')
        for _ in range(100):
            if not frame.exists():
                break
            time.sleep(.02)
        self.assertFalse(frame.exists())
        self.assertIn("Presented greeter crossfade", (self.state / "daemon.log").read_text())
        self.assertFalse((self.state / 'released').exists())

    def test_handoff_waits_for_paint(self):
        self.devices()
        self.run_helper('start')
        self.assertTrue((self.state / "shown").exists())
        self.run_helper('release')
        self.assertIn('plymouth deactivate', self.log.read_text())
        self.assertFalse((self.state / 'completed').exists())
        (self.root / 'frame').write_text('greeter')
        for _ in range(100):
            if (self.state / 'completed').exists():
                break
            time.sleep(.02)
        self.assertIn('plymouth quit --retain-splash', self.log.read_text())
        self.assertTrue((self.state / 'completed').exists())

    def test_stop_reaps_daemon_after_quit_removes_pidfile(self):
        self.devices()
        daemon = subprocess.Popen(['sleep', '30'])
        self.addCleanup(daemon.wait)
        self.addCleanup(daemon.kill)
        self.env['SPLASH_TEST_PID'] = str(daemon.pid)
        self.run_helper('start')
        # The test runner owns this child, so reap it as init would on boot.
        reaper = threading.Thread(target=daemon.wait)
        reaper.start()
        self.run_helper('stop')
        self.assertTrue((self.state / 'completed').exists())
        self.assertEqual(daemon.poll(), -15)
        reaper.join(timeout=1)

    def test_stop_leaves_reused_pid_alone(self):
        self.devices()
        with subprocess.Popen(['sleep', '30']) as unrelated:
            try:
                self.env['SPLASH_TEST_PID'] = str(unrelated.pid)
                self.run_helper('start')
                (self.state / 'process').write_text(f'{unrelated.pid} 0\n')
                self.run_helper('stop')
                self.assertTrue((self.state / 'completed').exists())
                self.assertIsNone(unrelated.poll())
            finally:
                unrelated.terminate()

    def test_openrc_output_is_private_only_during_opted_in_graphical_startup(self):
        self.devices()
        self.state.mkdir(mode=0o700)
        service = self.bin / "openrc"
        service.write_text('#!/bin/sh\necho "$1 service" >&2\n')
        service.chmod(0o755)
        script = (ROOT / 'aports/uflinux/uflinux-openrc').read_text()
        script = (script.replace('/proc/cmdline', str(self.cmdline))
                  .replace('/run/uflinux-splash', str(self.state))
                  .replace('/dev/tty1', str(self.root / 'dev/tty1'))
                  .replace('/sbin/openrc', str(service)))
        def boot(options):
            self.cmdline.write_text(options)
            return subprocess.run(['sh', '-c', script, 'test', 'boot'], check=True,
                                  capture_output=True, text=True).stderr
        flag = "quiet splash uflinux.smooth_boot=1"
        self.assertIn("boot service", boot(flag))
        (self.state / 'started').touch()
        self.assertIn("boot service", boot("quiet splash"))
        self.assertIn("boot service", boot(flag + " debug_init"))
        self.assertEqual(boot(flag), "")
        log = self.state / 'openrc.log'
        self.assertEqual(log.stat().st_mode & 0o777, 0o600)
        self.assertEqual(log.read_text(), "boot service\n")

    def test_explicit_opt_out_never_starts_renderer(self):
        self.devices()
        for option in ('splash=no', 'nosplash', 'plymouth.enable=0', 'single', 'debug_init', 'rc_runlevel=tty'):
            self.cmdline.write_text('quiet ' + option + ' console=ttyS0')
            self.run_helper('start')
        self.assertEqual(self.log.read_text(), '')
        self.assertFalse(self.state.exists())

    def test_serial_only_boot_never_starts_renderer(self):
        self.run_helper('start')
        self.assertEqual(self.log.read_text(), '')
        self.assertFalse(self.state.exists())

    def test_renderer_failures_are_nonfatal_and_cleaned_up(self):
        self.devices()
        for stage in ('daemon', 'show'):
            self.env['FAIL_STAGE'] = stage
            self.run_helper('start')
            self.assertTrue((self.state / 'completed').exists())
            self.assertFalse((self.state / "shown").exists())
            self.assertFalse((self.state / 'started').exists())
            self.assertFalse((self.state / 'pid').exists())

    def test_start_stop_are_idempotent_and_state_is_private(self):
        self.devices()
        self.run_helper('start')
        self.run_helper('start')
        self.assertTrue((self.state / 'started').exists())
        self.assertEqual(self.state.stat().st_mode & 0o777, 0o700)
        self.assertEqual(sum(line.startswith('plymouthd ') for line in self.log.read_text().splitlines()), 1)
        self.run_helper('stop')
        self.run_helper('stop')
        self.assertTrue((self.state / 'completed').exists())
        self.assertFalse((self.state / 'started').exists())
        self.assertFalse((self.state / 'pid').exists())
