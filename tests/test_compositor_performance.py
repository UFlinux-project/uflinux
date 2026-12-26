import importlib.util
import tempfile
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('compositor_performance',
    Path(__file__).resolve().parents[1] / 'scripts/compositor-performance.py')
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class PerformanceTests(unittest.TestCase):
    def test_live_scheduler_overrides_launch_default(self):
        with tempfile.TemporaryDirectory() as directory:
            proc = Path(directory)
            (proc / 'environ').write_bytes(b'UFLINUX_FRAME_SCHEDULER=adaptive\0')
            with patch.object(probe.subprocess, 'check_output', return_value="('immediate',)\n"):
                self.assertEqual(probe.frame_scheduler(proc), 'immediate')
            with patch.object(probe.subprocess, 'check_output', side_effect=FileNotFoundError):
                self.assertEqual(probe.frame_scheduler(proc), 'adaptive')

    def test_per_output_diagnostics(self):
        lines = ['UF_TIMING DP-1 900 50 30 100',
                 'UF_TIMING DP-1 1000 4210 210 67000',
                 'UF_WAKE DP-1 1001 1000 210',
                 'irrelevant log message',
                 'UF_TIMING DP-1 1200 -20 0 0',
                 'UF_TIMING HDMI-1 1200 40 7 0',
                 'UF_WAKE DP-1 1201 1000 222']
        outputs = probe.frame_diagnostics(lines, 1000, 1200)
        self.assertEqual(outputs['DP-1']['dispatch_lateness_us']['median'], 105)
        self.assertEqual(outputs['DP-1']['advance_us']['maximum'], 210)
        self.assertEqual(outputs['DP-1']['presentation_error_us']['samples'], 2)
        self.assertEqual(outputs['HDMI-1']['dispatch_lateness_us']['p99'], 7)
        with self.assertRaises(ValueError):
            probe.frame_diagnostics(lines, 2000, 2100)

    def test_presentation_intervals(self):
        rows = ['0 10000000 1', 'discarded', '10000000 10000000 1', '30000000 10000000 1']
        metrics = probe.summarize(rows, 100)
        self.assertAlmostEqual(metrics['missed_percent'], 100 / 3)
        self.assertEqual(metrics['discarded'], 1)
        self.assertEqual(metrics['p99_periods'], 2)
        for invalid in [rows + ['40000000 0 0'], rows[::-1], rows[:1]]:
            with self.assertRaises(ValueError):
                probe.summarize(invalid, 100)

    def test_compare_requires_matched_runs_and_checks_limits(self):
        rows = [dict(variant=name, setup=['device', 60], idle_cpu=.1, idle_pss_kib=10000,
                     settled_pss_kib=12000, p99_periods=1, missed_percent=0)
                for name in ('labwc', 'mutter', 'optimized') for _ in range(3)]
        self.assertFalse(probe.compare(rows)['failures'])
        for row in rows[-2:]:
            row.update(p99_periods=1.3, missed_percent=.5, idle_cpu=.4, settled_pss_kib=20000)
        self.assertEqual(set(probe.compare(rows)['failures']),
                         {'p99_periods', 'missed_percent', 'idle_cpu', 'settled_pss_kib'})
        with self.assertRaises(ValueError):
            probe.compare(rows[:-1])
        rows[-1]['setup'] = ['device', 120]
        with self.assertRaises(ValueError):
            probe.compare(rows)

    def test_warmup_and_clustered_misses(self):
        rows = [f'{t * 10000000} 10000000 1 DP-1' for t in (0, 1, 2, 4, 7, 8, 10)]
        rows.insert(1, 'discarded')
        rows.insert(3, 'discarded')
        measured = probe.measured(rows, 5, warmup=2)
        result = probe.summarize(measured, 100)
        self.assertEqual(result['discarded'], 1)
        self.assertEqual(result['output'], 'DP-1')
        self.assertEqual(result['consecutive_misses'], 3)
        self.assertEqual(result['histogram_periods'], {1: 1, 2: 2, 3: 1})
        self.assertEqual(result['p999_periods'], 3)
        with self.assertRaises(ValueError):
            probe.measured(rows, 6, warmup=2)
        with self.assertRaises(ValueError):
            probe.summarize(measured + ['120000000 10000000 1 HDMI-1'], 100)

    def reports(self):
        return [dict(variant=side, pair=i, setup=['device', 'x86_64', 'kernel', 'hardware', 60, 3600, 60],
                     output='DP-1', presented=3600, session=['boot', i, side], workload=None,
                     renderer='Zink' if side == 'baseline' else 'native', binary='mutter',
                     timing='default', idle_cpu=.1, idle_pss_kib=10000, settled_pss_kib=12000,
                     p99_periods=1, p999_periods=2, max_periods=2, consecutive_misses=1,
                     missed_percent=.3 if side == 'baseline' else .1, discarded=0,
                     active_cpu_ms=500, energy_j=50, elapsed_s=61)
                for i in range(1, 4) for side in ('baseline', 'candidate')]

    def test_resource_regression_blocks_a_faster_candidate(self):
        rows = self.reports()
        self.assertEqual(probe.paired(rows, 'renderer', 'missed_percent')['failures'], [])
        for row in rows[1::2]:
            row.update(energy_j=54, idle_pss_kib=16000, active_cpu_ms=551)
        result = probe.paired(rows, 'renderer', 'missed_percent')
        self.assertEqual(set(result['failures']), {'energy_j', 'idle_pss_kib', 'active_cpu_ms'})
        self.assertIn('no repeatable improvement', probe.paired(rows, 'renderer', 'p99_periods')['failures'])

    def test_pss_allowance_is_shared_by_the_shell_and_compositor(self):
        rows = self.reports()
        for row in rows:
            row.update(shell_binary='panel', shell_idle_cpu=.1, shell_idle_pss_kib=10000,
                       shell_settled_pss_kib=12000, shell_active_cpu_ms=200)
        for row in rows[1::2]:
            row['idle_pss_kib'] += 3072
            row['shell_idle_pss_kib'] += 3072
        rows[1]['shell_active_cpu_ms'] += 100
        rows[3]['active_cpu_ms'] += 100
        result = probe.paired(rows, 'renderer', 'missed_percent')
        self.assertEqual(set(result['failures']), {'combined_idle_pss_kib', 'combined_active_cpu_ms'})
        for row in rows[1::2]:
            del row['shell_binary']
        with self.assertRaisesRegex(ValueError, 'same processes'):
            probe.paired(rows, 'combined', 'missed_percent')

    def test_missing_energy_in_all_reports(self):
        rows = self.reports()
        for row in rows:
            row['setup'].extend(['default', 'cairo', '/counter'])
            del row['energy_j']
        with self.assertRaisesRegex(ValueError, 'energy counter'):
            probe.paired(rows, 'renderer', 'missed_percent')

    def test_pairs_require_independent_matched_runs(self):
        for change in (dict(pair=0), dict(output='DP-2'), dict(binary='different'),
                       dict(session=['boot', 1, 'baseline']), dict(workload=['stress']), dict(frame_clocks={}),
                       dict(energy_j=None), dict(idle_cpu=float('nan')), dict(presented=600)):
            with self.subTest(change=change):
                rows = self.reports()
                rows[-1].update(change)
                with self.assertRaises(ValueError):
                    probe.paired(rows, 'renderer', 'missed_percent')
        for rows, primary in [(self.reports()[:-1], 'missed_percent'), (self.reports(), 'p999_periods')]:
            with self.assertRaises(ValueError):
                probe.paired(rows, 'renderer', primary)

    def test_optional_pressure_and_shared_drm_descriptors(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            self.assertEqual(probe.pressure(root), {})
            (root / 'pressure').mkdir()
            (root / 'pressure/memory').write_text('some avg10=0.0 total=21\nfull avg10=0.0 total=8\n')
            (root / 'vmstat').write_text('pswpin 2\npgmajfault 1\npgfree 900\n')
            self.assertEqual(probe.pressure(root), dict(memory_some_us=21, memory_full_us=8,
                                                        pswpin=2, pgmajfault=1))
            (root / 'fdinfo').mkdir()
            for fd in ('3', '4'):
                (root / 'fdinfo' / fd).write_text('drm-client-id: 12\ndrm-engine-gfx: 42 ns\n')
            self.assertEqual(sum(probe.gpu_engines(root).values()), 42)

    def test_headless_timings_cannot_qualify_the_drm_scheduler(self):
        rows = self.reports()
        for row in rows:
            row.update(output='HEADLESS-1', timing='all' if row['variant'] == 'candidate' else 'default',
                       renderer='same')
        for change in ('timing', 'combined'):
            with self.assertRaisesRegex(ValueError, 'DRM/KMS'):
                probe.paired(rows, change, 'missed_percent')
