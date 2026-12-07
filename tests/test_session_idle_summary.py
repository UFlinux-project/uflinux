import copy
import importlib.util
from pathlib import Path
import unittest


spec = importlib.util.spec_from_file_location('session_idle_summary',
    Path(__file__).resolve().parents[1] / 'scripts/session-idle-summary.py')
summary = importlib.util.module_from_spec(spec)
spec.loader.exec_module(summary)

MIB = 1024 * 1024


def row(identity, pss, wakes=0.0):
    return {'identity': identity, 'pss_bytes': pss, 'voluntary_switches_per_second': wakes,
            'involuntary_switches_per_second': 0, 'file_descriptors': 12, 'threads': 2}


def session(cost, processes=None, **overrides):
    """A session as tests/session-idle-baseline.py emits it, at a chosen whole-system cost."""
    result = {'accounting_version': 1, 'idle_seconds': 120, 'process_churn': 0,
              'pending_timers': 40,
              'environment': {'kernel': '6.12.0-uflinux', 'machine': 'x86_64',
                              'cmdline': 'BOOT_IMAGE=/vmlinuz-lts quiet splash',
                              'packages_sha256': 'same', 'runlevels_sha256': 'same',
                              'outputs_sha256': 'same', 'wallpapers_sha256': 'same'},
              'memory': {'cost_bytes': cost, 'unattributed_bytes': cost // 4},
              'process_pss_total_bytes': 90 * MIB, 'session_pss_bytes': 60 * MIB,
              'wakes_per_second': 4.0, 'counters': {'pgscan_kswapd': 0, 'pgscan_direct': 0,
                                                    'allocstall_normal': 0},
              'processes': processes or [row('/usr/bin/labwc', 30 * MIB),
                                         row('/usr/bin/uflinux-desktop', 25 * MIB),
                                         row('/usr/bin/connmand', 4 * MIB)]}
    result.update(overrides)
    return result


class SessionIdleSummaryTests(unittest.TestCase):
    def setUp(self):
        self.baseline = [session(380 * MIB) for _ in range(3)]
        self.replacement = [session(375 * MIB) for _ in range(3)]

    def test_summarizes_idle_without_claiming_release_approval(self):
        result = summary.summarize(self.baseline, self.replacement)
        self.assertTrue(result['session_idle_checks_passed'], result['failures'])
        self.assertIn('not a desktop release gate', result['scope'])
        self.assertIn('memory_cost_bytes', result['metrics'])
        self.assertEqual(result['metrics']['memory_cost_bytes']['baseline'], 380 * MIB)

    def test_detects_a_whole_system_regression(self):
        heavier = [session(420 * MIB) for _ in range(3)]
        result = summary.summarize(self.baseline, heavier)
        self.assertFalse(result['session_idle_checks_passed'])
        self.assertTrue(any('memory_cost_bytes' in failure for failure in result['failures']))

    def test_names_the_executable_that_grew(self):
        grown = [session(378 * MIB, [row('/usr/bin/labwc', 30 * MIB),
                                     row('/usr/bin/uflinux-desktop', 45 * MIB),
                                     row('/usr/bin/connmand', 4 * MIB)]) for _ in range(3)]
        result = summary.summarize(self.baseline, grown)
        self.assertIn('/usr/bin/uflinux-desktop: PSS rose from 26214400 to 47185920 bytes',
                      result['failures'])

    def test_accounts_for_consolidated_desktop_processes(self):
        for record in self.baseline:
            record['processes'].extend([row('/usr/libexec/uflinux-settingsd', 8 * MIB),
                                        row('/usr/bin/mako', 4 * MIB),
                                        row('/usr/libexec/xdg-desktop-portal-gtk4', 9 * MIB)])
        for record in self.replacement:
            record['processes'][1]['pss_bytes'] = 35 * MIB
        result = summary.summarize(self.baseline, self.replacement)
        self.assertTrue(result['session_idle_checks_passed'], result['failures'])
        self.assertEqual(result['metrics']['desktop_processes']['baseline']['pss_bytes'], 46 * MIB)
        self.assertEqual(result['metrics']['desktop_processes']['replacement']['pss_bytes'], 35 * MIB)

    def test_detects_a_new_timer_and_a_new_resident_service(self):
        noisier = [session(378 * MIB, [row('/usr/bin/labwc', 30 * MIB),
                                       row('/usr/bin/uflinux-desktop', 25 * MIB, 3.0),
                                       row('/usr/bin/connmand', 4 * MIB),
                                       row('/usr/bin/upowerd', 6 * MIB)]) for _ in range(3)]
        result = summary.summarize(self.baseline, noisier)
        self.assertIn('/usr/bin/upowerd: new resident process, 6291456 bytes', result['failures'])
        self.assertIn('/usr/bin/uflinux-desktop: wake rate rose from 0.0 to 3.0 per second',
                      result['failures'])

    def test_a_removed_service_is_reported_rather_than_failed(self):
        lighter = [session(360 * MIB, [row('/usr/bin/labwc', 30 * MIB),
                                       row('/usr/bin/uflinux-desktop', 25 * MIB)])
                   for _ in range(3)]
        result = summary.summarize(self.baseline, lighter)
        self.assertTrue(result['session_idle_checks_passed'], result['failures'])
        self.assertEqual(result['metrics']['removed_processes'], ['/usr/bin/connmand'])

    def test_a_window_that_was_not_idle_fails(self):
        moving = copy.deepcopy(self.replacement)
        moving[0]['process_churn'] = 3
        moving[0]['churned_processes'] = ['/usr/bin/busybox', '/usr/bin/grep']
        result = summary.summarize(self.baseline, moving)
        self.assertTrue(any('was not idle: /usr/bin/busybox, /usr/bin/grep' in failure
                            for failure in result['failures']))

    def test_direct_reclaim_growth_fails_as_a_watermark_symptom(self):
        scanning = copy.deepcopy(self.replacement)
        for record in scanning:
            record['counters'] = {'pgscan_kswapd': 40000, 'pgscan_direct': 900,
                                  'allocstall_normal': 40}
        result = summary.summarize(self.baseline, scanning)
        self.assertTrue(any('reclaim_scans_per_second' in failure for failure in result['failures']))

    def test_an_absent_timer_list_is_a_note_not_a_failure(self):
        blind = copy.deepcopy(self.replacement)
        blind[0]['pending_timers'] = None
        result = summary.summarize(self.baseline, blind)
        self.assertTrue(result['session_idle_checks_passed'], result['failures'])
        self.assertEqual(len(result['notes']), 1)

    def test_rejects_inconsistent_or_incomplete_sessions(self):
        for mutate, message in (
                (lambda s: s[0]['environment'].__setitem__('cmdline', 'debug_init'), 'command line'),
                (lambda s: s[0]['environment'].__setitem__('outputs_sha256', 'other'), 'outputs'),
                (lambda s: s[0].__setitem__('idle_seconds', 45), 'idle window'),
                (lambda s: s[0].__setitem__('accounting_version', 2), 'accounting')):
            changed = copy.deepcopy(self.replacement)
            mutate(changed)
            with self.subTest(message):
                with self.assertRaises(ValueError):
                    summary.summarize(self.baseline, changed)
        with self.assertRaises(ValueError):
            summary.summarize(self.baseline, self.replacement[:2])


if __name__ == '__main__':
    unittest.main()
