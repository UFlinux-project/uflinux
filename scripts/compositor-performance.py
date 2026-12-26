#!/usr/bin/env python3
"""Measure a fixed-refresh desktop or compare matched recordings."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import signal
import statistics
import subprocess
import tempfile
import time


def build(path):
    protocols = Path(subprocess.check_output(
        ['pkg-config', '--variable=pkgdatadir', 'wayland-protocols'], text=True).strip())
    sources = [Path(__file__).resolve().parents[1] / 'tests/presentation-probe.c']
    for name in ('xdg-shell', 'presentation-time'):
        xml = protocols / 'stable' / name / (name + '.xml')
        for mode, suffix in [('client-header', '.h'), ('private-code', '.c')]:
            subprocess.run(['wayland-scanner', mode, xml, path / (name + suffix)], check=True)
        sources.append(path / (name + '.c'))
    exe = path / 'probe'
    subprocess.run(['cc', '-std=c11', '-O2', '-I', path, *sources, '-lwayland-client', '-o', exe], check=True)
    return exe


def measured(lines, count, warmup=60):
    """Discard warm-up by presentation count, including intervening discards."""
    start = 0
    for index, line in enumerate(lines):
        if not warmup:
            break
        if line != 'discarded':
            warmup -= 1
        start = index + 1
    rows = lines[start:]
    if warmup or len(rows) - rows.count('discarded') != count:
        raise ValueError('Incomplete presentation sample')
    return rows


def summarize(lines, hz):
    frames, outputs = [], set()
    for line in lines:
        if line == 'discarded':
            continue
        fields = line.split()
        if len(fields) not in (3, 4):
            raise ValueError('Malformed presentation feedback')
        frames.append(tuple(map(int, fields[:3])))
        outputs.add(fields[3] if len(fields) == 4 else '-')
    if len(outputs) != 1 or 'multiple' in outputs:
        raise ValueError('Measure one output at a time')
    period = 1e9 / hz
    if len(frames) < 2 or any(not flags & 1 or abs(refresh - period) > period * .01
                              for _, refresh, flags in frames):
        raise ValueError('Requires synchronized fixed-rate feedback at the specified refresh')
    intervals = [(b[0] - a[0]) / period for a, b in zip(frames, frames[1:])]
    if min(intervals) <= 0:
        raise ValueError('Non-monotonic presentation timestamps')
    misses = longest = streak = 0
    histogram = {}
    for interval in intervals:
        gap = max(1, round(interval))
        histogram[gap] = histogram.get(gap, 0) + 1
        misses += gap - 1
        streak = streak + gap - 1 if gap > 1 else 0
        longest = max(longest, streak)
    intervals.sort()
    return dict(p99_periods=intervals[math.ceil(.99 * len(intervals)) - 1],
                p999_periods=intervals[math.ceil(.999 * len(intervals)) - 1],
                max_periods=intervals[-1], consecutive_misses=longest,
                histogram_periods=histogram, output=outputs.pop(),
                missed_percent=100 * misses / (len(intervals) + misses),
                discarded=len(lines) - len(frames), presented=len(frames))


def digest(path):
    with path.open('rb') as binary:
        return hashlib.file_digest(binary, 'sha256').hexdigest()


def gpu_engines(proc):
    """Cumulative engine nanoseconds. Deduplicate duplicated DRM descriptors."""
    engines = {}
    for entry in (proc / 'fdinfo').iterdir():
        try:
            values = dict(line.split(':', 1) for line in entry.read_text().splitlines() if ':' in line)
        except (FileNotFoundError, PermissionError):
            continue
        for key, value in values.items():
            if key.startswith('drm-engine-') and value.endswith(' ns') and 'drm-client-id' in values:
                engines[(values.get('drm-pdev'), values['drm-client-id'], key)] = int(value.split()[0])
    return engines


def sample(proc):
    fields = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
    pss = next(int(line.split()[1]) for line in (proc / 'smaps_rollup').read_text().splitlines()
               if line.startswith('Pss:'))
    switches = 0
    for thread in (proc / 'task').iterdir():
        try:
            switches += sum(int(line.split()[1]) for line in (thread / 'status').read_text().splitlines()
                            if '_ctxt_switches:' in line)
        except FileNotFoundError:
            pass
    return dict(time=time.monotonic(), cpu=(int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK'),
                pss=pss, switches=switches, engines=gpu_engines(proc), start=fields[19])


def pressure(root=Path('/proc')):
    """System-wide stall and swap counters. Unavailable counters stay absent."""
    result = {}
    for kind in ('cpu', 'io', 'memory'):
        try:
            rows = (root / 'pressure' / kind).read_text().splitlines()
        except OSError:
            continue
        for line in rows:
            scope, *values = line.split()
            total = dict(field.split('=', 1) for field in values).get('total')
            if total is not None:
                result[f'{kind}_{scope}_us'] = int(total)
    try:
        for line in (root / 'vmstat').read_text().splitlines():
            key, value = line.split()
            if key in ('pswpin', 'pswpout', 'pgmajfault'):
                result[key] = int(value)
    except OSError:
        pass
    return result


def frame_diagnostics(lines, begin_us, end_us):
    """Keep clock decisions separate from actual presentation samples."""
    outputs = {}
    labels = {'UF_TIMING': ('presentation_error_us', 'dispatch_lateness_us', 'recovery_left_us'),
              'UF_WAKE': ('margin_us', 'advance_us')}
    for line in lines:
        fields = line.split()
        if not fields or fields[0] not in labels:
            continue
        kind, output, timestamp, *values = fields
        if begin_us <= int(timestamp) <= end_us:
            metrics = outputs.setdefault(output, {})
            for key, value in zip(labels[kind], values, strict=True):
                metrics.setdefault(key, []).append(int(value))
    for metrics in outputs.values():
        for key, values in metrics.items():
            values.sort()
            metrics[key] = dict(samples=len(values), median=statistics.median(values),
                                p99=values[math.ceil(.99*len(values))-1], maximum=values[-1])
    if not outputs:
        raise ValueError('No frame diagnostics in measurement interval. Enable UFLINUX_FRAME_TRACE=1')
    return outputs


def frame_scheduler(proc):
    # Settings can change the active policy after the process starts.
    try:
        reply = subprocess.check_output([
            'gdbus', 'call', '--session', '--dest', 'org.uflinux.Compositor1',
            '--object-path', '/org/uflinux/Compositor1',
            '--method', 'org.uflinux.Compositor1.GetFrameScheduler',
        ], text=True, stderr=subprocess.DEVNULL, timeout=3).strip()
    except (FileNotFoundError, subprocess.CalledProcessError):
        # Older compositors only support launch-time selection.
        entry = next((v for v in (proc / 'environ').read_bytes().split(b'\0')
                      if v.startswith(b'UFLINUX_FRAME_SCHEDULER=')), b'')
        mode = entry.partition(b'=')[2].decode(errors='replace')
        return mode if mode in ('adaptive', 'immediate') else ('mutter' if entry else 'adaptive')
    for mode in ('adaptive', 'mutter', 'immediate'):
        if reply == f"('{mode}',)":
            return mode
    raise ValueError('Unrecognized compositor frame scheduler')


def record(args):
    processes = {'': Path('/proc') / str(args.pid)}
    if args.desktop_pid:
        processes['shell_'] = Path('/proc') / str(args.desktop_pid)
    identities = {}
    for prefix, proc in processes.items():
        name = (proc / 'comm').read_text().strip()
        expected = 'uflinux-desktop' if prefix else ('labwc' if args.variant == 'labwc' else 'uflinux-composi')
        if name != expected:
            raise ValueError(f'Unexpected process {name}, expected {expected}')
        identities[prefix + 'binary'] = digest(proc / 'exe')
    renderer = os.environ.get('UFLINUX_RENDERER', '')
    timing = 'adaptive'
    if args.variant in ('baseline', 'candidate'):
        timing = frame_scheduler(processes[''])

    setup = [platform.node(), platform.machine(), platform.release(), args.setup, args.hz,
             args.frames, args.idle, args.scene, os.environ.get('GSK_RENDERER', 'auto'),
             str(args.energy_uj or ''), json.dumps(args.workload)]
    if args.workload:
        setup.append(digest(Path(args.workload[0]).resolve()))

    def snapshot():
        return {key: sample(proc) for key, proc in processes.items()}

    with tempfile.TemporaryDirectory() as tmp:
        probe = build(Path(tmp))
        setup.append(digest(Path(__file__).resolve().parents[1] / 'tests/presentation-probe.c'))
        time.sleep(2)
        start = snapshot()
        time.sleep(args.idle)
        end = snapshot()
        timeout = 20 + 3 * (args.frames + 60) / args.hz
        before = pressure()
        energy = int(args.energy_uj.read_text()) if args.energy_uj else None
        job = None
        began = time.monotonic()
        try:
            if args.workload:
                job = subprocess.Popen([str(Path(args.workload[0]).resolve()), *args.workload[1:]],
                                       stdout=subprocess.DEVNULL, start_new_session=True)
            rows = subprocess.check_output([probe, str(args.frames + 60), args.scene],
                                           text=True, timeout=timeout).splitlines()
            elapsed = time.monotonic() - began
            energy_end = int(args.energy_uj.read_text()) if args.energy_uj else None
            active = snapshot()
            after = pressure()
            if job and job.poll() is not None:
                raise ValueError('Workload ended before probe completion')
        finally:
            if job:
                try:
                    os.killpg(job.pid, signal.SIGTERM)
                    job.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    os.killpg(job.pid, signal.SIGKILL)
                    job.wait()
                except ProcessLookupError:
                    job.wait()
        if args.variant in ('baseline', 'candidate') and frame_scheduler(processes['']) != timing:
            raise ValueError('Frame scheduler changed during measurement')
        samples = measured(rows, args.frames)
        metric = summarize(samples, args.hz)
        if args.timing_log:
            stamps = [int(line.split()[0]) // 1000 for line in samples if line != 'discarded']
            with args.timing_log.open(errors='replace') as lines:
                metric['frame_clocks'] = frame_diagnostics(lines, stamps[0], stamps[-1])
        if args.energy_uj:
            delta = energy_end - energy
            if delta <= 0:
                raise ValueError('Invalid or wrapped energy counter, repeat with a shorter run')
            metric['energy_j'] = delta / 1e6
        metric['system_pressure'] = {k: after[k] - v for k, v in before.items()
                                     if k in after and after[k] >= v}
        time.sleep(2)
        settled = snapshot()
        for key in processes:
            a, b, c, d = (values[key] for values in (start, end, active, settled))
            if a['start'] != d['start']:
                raise ValueError('Process restarted during measurement')
            metric[key + 'idle_cpu'] = 100 * (b['cpu'] - a['cpu']) / (b['time'] - a['time'])
            metric[key + 'idle_pss_kib'] = b['pss']
            metric[key + 'active_pss_kib'] = c['pss']
            metric[key + 'settled_pss_kib'] = d['pss']
            metric[key + 'active_cpu_ms'] = 1000 * (c['cpu'] - b['cpu'])
            if b['switches'] >= a['switches']:
                metric[key + 'idle_switches_s'] = (b['switches'] - a['switches']) / (b['time'] - a['time'])
            if b['engines'] and b['engines'].keys() == c['engines'].keys():
                differences = [c['engines'][k] - v for k, v in b['engines'].items()]
                if min(differences) >= 0:
                    metric[key + 'gpu_engine_ms'] = sum(differences) / 1e6
        session = [Path('/proc/sys/kernel/random/boot_id').read_text().strip(),
                   args.pid, start['']['start']]
        return dict(variant=args.variant, setup=setup, workload=args.workload, pair=args.pair, session=session,
                    renderer=renderer, timing=timing, elapsed_s=elapsed, **identities, **metric)


def compare(reports):
    if any(row['variant'] not in ('labwc', 'mutter', 'optimized') for row in reports):
        raise ValueError('Use paired for baseline/candidate reports')
    if len({tuple(row['setup']) for row in reports}) != 1:
        raise ValueError('Record the same system, monitor, refresh and workload')
    groups = {name: [r for r in reports if r['variant'] == name]
              for name in ('labwc', 'mutter', 'optimized')}
    if any(len(group) < 3 for group in groups.values()):
        raise ValueError('Need at least three runs per variant')
    metrics = {name: {key: statistics.median(r[key] for r in rows) for key in
               ('idle_cpu', 'idle_pss_kib', 'settled_pss_kib', 'p99_periods', 'missed_percent')}
               for name, rows in groups.items()}
    new, old = metrics['optimized'], metrics['labwc']
    failures = []
    for key in ('idle_pss_kib', 'settled_pss_kib'):
        if new[key] > old[key] + 5 * 1024:
            failures.append(key)
    if new['idle_cpu'] > min(1, old['idle_cpu'] + .2):
        failures.append('idle_cpu')
    if new['p99_periods'] > 1.25:
        failures.append('p99_periods')
    if new['missed_percent'] >= .5:
        failures.append('missed_percent')
    return dict(medians=metrics, failures=failures)


def paired(reports, change, primary):
    """Compare matched fresh logins without changing the historical three-way gate."""
    fields = ('binary', 'shell_binary', 'renderer', 'timing')
    varying = {'compositor': {'binary'}, 'shell': {'shell_binary'}, 'renderer': {'renderer'},
               'timing': {'timing'}, 'combined': set(fields)}[change]
    pairs, identities, sessions = {}, {}, set()
    if not reports:
        raise ValueError('Missing reports')
    first = reports[0]
    metrics = ['p99_periods', 'p999_periods', 'max_periods', 'missed_percent',
               'consecutive_misses', 'discarded', 'idle_cpu', 'idle_pss_kib',
               'settled_pss_kib', 'active_cpu_ms', 'elapsed_s']
    for key in ('shell_idle_cpu', 'shell_idle_pss_kib', 'shell_settled_pss_kib',
                'shell_active_cpu_ms', 'energy_j', 'gpu_engine_ms', 'shell_gpu_engine_ms'):
        if any(key in r for r in reports):
            metrics.append(key)
    for row in reports:
        side, number = row['variant'], row['pair']
        if side not in ('baseline', 'candidate') or not isinstance(number, int) or number < 1:
            raise ValueError('Need baseline/candidate and a positive pair number')
        if (row['setup'] != first['setup'] or row['output'] != first['output']
                or row['workload'] != first['workload']
                or row['output'] in ('-', 'multiple') or row['presented'] != row['setup'][5]
                or row['presented'] < 3600 or row['setup'][6] < 60):
            raise ValueError('Require matching named output, setup, 3600 frames and 60 idle seconds')
        if bool(row.get('shell_binary')) != bool(first.get('shell_binary')):
            raise ValueError('Measure the same processes in both variants')
        if ('frame_clocks' in row) != ('frame_clocks' in first):
            raise ValueError('Use the same timing diagnostics in both variants')
        if row.get('shell_binary') and not all('shell_' + key in row for key in
                                              ('active_cpu_ms', 'settled_pss_kib', 'idle_cpu', 'idle_pss_kib')):
            raise ValueError('Missing shell counters')
        if len(row['setup']) > 9 and row['setup'][9] and 'energy_j' not in row:
            raise ValueError('Missing requested energy counter')
        if not all(row.get(k) for k in ('renderer', 'binary', 'timing')):
            raise ValueError('Missing actual renderer or binary identity')
        identity = {k: row.get(k) for k in fields}
        if identities.setdefault(side, identity) != identity:
            raise ValueError('Different configurations on the same side')
        if any(k not in row or isinstance(row[k], bool) or not isinstance(row[k], (float, int))
               or not math.isfinite(row[k]) or row[k] < 0 for k in metrics):
            raise ValueError('Invalid performance measure')
        session = tuple(row['session'])
        if len(session) != 3 or session in sessions or side in pairs.setdefault(number, {}):
            raise ValueError('Duplicate session or pair member')
        sessions.add(session)
        pairs[number][side] = row
    if len(pairs) < 3 or any(len(p) != 2 for p in pairs.values()):
        raise ValueError('At least three complete pairs are required')
    different = {k for k in fields if identities['candidate'][k] != identities['baseline'][k]}
    if 'timing' in different and first['output'].startswith(('HEADLESS-', 'Meta-')):
        raise ValueError('Timing comparisons require a DRM/KMS output')
    if not different or not different <= varying:
        raise ValueError('Missing or undeclared configuration change')
    if primary not in metrics or (primary == 'p999_periods' and first['presented'] < 10000):
        raise ValueError('Unavailable primary metric or fewer than 10000 frames for p99.9')
    medians = {side: {k: statistics.median(p[side][k] for p in pairs.values()) for k in metrics}
               for side in identities}
    old, new = medians['baseline'], medians['candidate']
    limits = {'idle_pss_kib': old['idle_pss_kib'] + 5120,
              'settled_pss_kib': old['settled_pss_kib'] + 5120,
              'idle_cpu': min(1, old['idle_cpu'] + .2),
              'active_cpu_ms': old['active_cpu_ms'] * 1.05}
    if 'shell_idle_pss_kib' in metrics:
        for key in ('shell_idle_pss_kib', 'shell_settled_pss_kib'):
            limits[key] = old[key] + 5120
    if 'energy_j' in metrics:
        limits['energy_j'] = old['energy_j'] * 1.05
    if 'shell_active_cpu_ms' in metrics:
        # Sum within each run before taking the median. Independent process
        # medians can hide a regression when the peaks occur in different runs.
        for side, data in medians.items():
            for key in ('active_cpu_ms', 'idle_pss_kib', 'settled_pss_kib'):
                data['combined_' + key] = statistics.median(
                    p[side][key] + p[side]['shell_' + key] for p in pairs.values())
        for key in ('combined_idle_pss_kib', 'combined_settled_pss_kib'):
            limits[key] = old[key] + 5120
        limits['combined_active_cpu_ms'] = old['combined_active_cpu_ms'] * 1.05
        limits['shell_idle_cpu'] = min(1, old['shell_idle_cpu'] + .2)
    if not first['workload']:
        limits['p99_periods'] = 1.25
        if first['presented'] >= 10000:
            limits['p999_periods'] = 2
    failures = [k for k, ceiling in limits.items() if new[k] > ceiling]
    if not first['workload'] and new['missed_percent'] >= .5:
        failures.append('missed_percent')
    for key in ('p99_periods', 'missed_percent', 'discarded', 'consecutive_misses'):
        if new[key] > max(p['baseline'][key] for p in pairs.values()) and key not in failures:
            failures.append(key)
    control = [p['baseline'][primary] for p in pairs.values()]
    wins = sum(p['candidate'][primary] < p['baseline'][primary] for p in pairs.values())
    if wins * 3 < 2 * len(pairs) or old[primary] - new[primary] <= max(control) - min(control):
        failures.append('no repeatable improvement')
    return dict(medians=medians, primary=primary, wins=wins, pairs=len(pairs), failures=failures)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    run = commands.add_parser('record')
    run.add_argument('variant', choices=['labwc', 'mutter', 'optimized', 'baseline', 'candidate'])
    run.add_argument('--pid', type=int, default=os.environ.get('UFLINUX_COMPOSITOR_PID'))
    run.add_argument('--hz', type=float, required=True)
    run.add_argument('--setup', required=True, help='GPU, driver, output, mode and scale')
    run.add_argument('--frames', type=int, default=3600)
    run.add_argument('--timing-log', type=Path, help='Compositor stderr with UFLINUX_FRAME_TRACE=1')
    run.add_argument('--idle', type=int, help='Default 60 s paired, 30 s legacy')
    run.add_argument('--pair', type=int)
    run.add_argument('--desktop-pid', type=int)
    run.add_argument('--energy-uj', type=Path, help='Cumulative energy counter in microjoules')
    run.add_argument('--scene', choices=['default', 'scroll', 'overlap'], default='default')
    run.add_argument('--workload', nargs=argparse.REMAINDER, help='Last argument, foreground executable and arguments')
    trial = commands.add_parser('paired')
    trial.add_argument('--change', choices=['compositor', 'shell', 'renderer', 'timing', 'combined'], required=True)
    trial.add_argument('--primary', default='missed_percent')
    trial.add_argument('reports', type=Path, nargs='+')
    gate = commands.add_parser('compare')
    gate.add_argument('reports', type=Path, nargs='+')
    args = parser.parse_args()
    if args.command == 'record':
        if args.idle is None:
            args.idle = 60 if args.variant in ('baseline', 'candidate') else 30
        if not args.pid or args.pid < 1 or not 1 <= args.hz <= 1000 or args.frames < 100 or args.idle < 1:
            parser.error('Specify --pid, valid Hz, at least 100 frames and one idle second')
        if args.variant in ('baseline', 'candidate') and (not args.pair or args.pair < 1):
            parser.error('Paired recordings require --pair N')
        if args.workload == []:
            parser.error('Missing workload command')
        print(json.dumps(record(args), indent=2))
    else:
        reports = [json.loads(f.read_text()) for f in args.reports]
        result = (compare(reports) if args.command == 'compare'
                  else paired(reports, args.change, args.primary))
        print(json.dumps(result, indent=2))
        return int(bool(result['failures']))


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except (ValueError, KeyError, TypeError, IndexError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f'Cannot measure or compare: {error}') from error
