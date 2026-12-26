#!/usr/bin/env python3
"""Whole-session idle memory and context-switch baseline; root, inside the installed VM.

Every earlier figure in this repository comes from a fixture that excludes the
compositor and replaces the system services with mocks. This collector draws no
such line: it accounts for every process that has an executable, splits the
result between the graphical session and the rest of the system, and reports what
the kernel and the filesystem together cost as the difference between installed
and available memory. Context switches include worker threads. Measuring scheduler
wakeups separately requires a trace.

Emits one `UFLINUX_SESSION_METRICS:{json}` line in the report file, the same shape
the installed Settings harness uses, so the host can scrape it off the console.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time

# Everything the comparator has to agree on across a set of sessions.
MEMINFO = ('MemTotal', 'MemAvailable', 'MemFree', 'Buffers', 'Cached', 'Slab', 'SReclaimable',
           'SUnreclaim', 'KernelStack', 'PageTables', 'VmallocUsed', 'SwapTotal', 'Committed_AS')
VMSTAT = ('pgscan_kswapd', 'pgscan_direct', 'pgsteal_kswapd', 'allocstall_normal',
          'allocstall_movable', 'pgfault', 'pswpin', 'pswpout', 'compact_stall',
          'compact_fail', 'pgmajfault')
PRESSURE = ('memory', 'io', 'cpu')
# The shipped kernel does not set CONFIG_PSI, so stall figures are absent rather
# than zero on a reference VM; the collector says which, instead of reporting none.
PSI_ABSENT = 'CONFIG_PSI'
# smaps_rollup reports proportional fields, not the per-VMA RssAnon and RssFile.
# Pss divides a shared page between its sharers, so these sum without double
# counting, which is what makes a whole-session total mean anything.
ROLLUP = {'Pss': 'pss_bytes', 'Pss_Anon': 'pss_anon_bytes', 'Pss_File': 'pss_file_bytes',
          'Pss_Shmem': 'pss_shmem_bytes', 'SwapPss': 'swap_pss_bytes'}
FIELDS = tuple(ROLLUP.values())
TICKS = os.sysconf('SC_CLK_TCK')


def meminfo():
    values = {}
    for line in Path('/proc/meminfo').read_text().splitlines():
        key, _, rest = line.partition(':')
        if key in MEMINFO:
            values[key] = int(rest.split()[0]) * 1024
    return values


def counters():
    """Kernel counters that only ever grow, from /proc/stat and /proc/vmstat."""
    values = {}
    for path in ('/proc/stat', '/proc/vmstat'):
        for line in Path(path).read_text().splitlines():
            name, _, rest = line.partition(' ')
            if name in VMSTAT or name in ('ctxt', 'processes'):
                values[name] = int(rest.split()[0])
    return values


def pressure():
    """Milliseconds each resource has spent fully stalled, from PSI."""
    result = {}
    for resource in PRESSURE:
        try:
            text = Path(f'/proc/pressure/{resource}').read_text()
        except OSError:
            continue
        for line in text.splitlines():
            if line.startswith('full'):
                result[resource] = int(next(field.split('=', 1)[1] for field in line.split()
                                           if field.startswith('total='))) // 1000
    return result or {PSI_ABSENT: 'unavailable'}


def pending_timers(path=Path('/proc/timer_list')):
    """Armed kernel timers, or None where the list says nothing usable.

    The marker is the entry line every timer gets, in either of the forms the
    kernel prints them: a classic timer and an hrtimer each start one with the
    entry number, indented by one space, and only the text after it differs.
    Matching the wording of one form reported zero on the reference VM, where an
    idle dyntick-idle kernel holds its armed timers as hrtimers.
    """
    try:
        text = path.read_text()
    except OSError:
        return None
    armed = len(re.findall(r'(?m)^[ \t]*#[ \t]*\d+:', text))
    # Nothing listed at all means this reader stopped recognising the file, not
    # that no timer is armed: a live kernel always has some, so an honest zero
    # and a failed parse would otherwise be the same number.
    return armed or None


def account(pid):
    """One process: memory, context switches, CPU time, threads and descriptors."""
    try:
        stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
        status = Path(f'/proc/{pid}/status').read_text()
        rollup = Path(f'/proc/{pid}/smaps_rollup').read_text()
        uid = os.stat(f'/proc/{pid}').st_uid
    except (OSError, ValueError, IndexError):
        # A process that exits mid-read is not worth losing the whole window over.
        return None
    try:
        name = os.readlink(f'/proc/{pid}/exe')
    except OSError:
        # Kernel threads have no executable and no memory of their own, but their
        # context switches are the signature of a timer going off. They share one
        # bucket, because a kworker's name carries a volatile workqueue suffix.
        name = '[kthread]'
    entry = {'identity': name, 'uid': uid,
             # Field n of stat is index n-3 once the parenthesised name is removed.
             'ticks': int(stat[11]) + int(stat[12]),
             'voluntary': 0, 'involuntary': 0, 'threads': 0, 'file_descriptors': 0}
    entry.update(dict.fromkeys(FIELDS, 0))
    for line in status.splitlines():
        name, _, value = line.partition(':')
        if name == 'voluntary_ctxt_switches':
            entry['voluntary'] = int(value)
        elif name == 'involuntary_ctxt_switches':
            entry['involuntary'] = int(value)
        elif name == 'Threads':
            entry['threads'] = int(value)
    # /proc/PID/status covers only the leader. Compare surviving TIDs
    # individually so worker exits cannot subtract switches from other threads.
    entry['tasks'] = {}
    for task in Path(f'/proc/{pid}/task').glob('[0-9]*'):
        try:
            values = dict(line.split(':', 1) for line in (task / 'status').read_text().splitlines() if ':' in line)
            entry['tasks'][task.name] = (int(values['voluntary_ctxt_switches']),
                                         int(values['nonvoluntary_ctxt_switches']))
        except (KeyError, OSError, ValueError):
            continue
    for line in rollup.splitlines():
        name, _, value = line.partition(':')
        if name in ROLLUP:
            entry[ROLLUP[name]] = int(value.split()[0]) * 1024
    try:
        entry['file_descriptors'] = len(os.listdir(f'/proc/{pid}/fd'))
    except OSError:
        pass
    return entry


def visible():
    """This collector and everything above it, so it never measures itself."""
    excluded, pid = set(), os.getpid()
    while pid > 1:
        excluded.add(pid)
        try:
            pid = int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            break
    return excluded


def snapshot():
    skip = visible()
    processes = {}
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit() and int(entry.name) not in skip:
            record = account(int(entry.name))
            if record:
                processes[int(entry.name)] = record
    return {'memory': meminfo(), 'counters': counters(), 'pressure': pressure(),
            'timers': pending_timers(), 'processes': processes}


def difference(first, second):
    """Deltas of counters that only ever grow; a marker string passes through."""
    result = {}
    for name, value in second.items():
        result[name] = value if isinstance(value, str) else value - first.get(name, value)
    return result


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def display_configuration():
    # Probe after the second snapshot so Settings activation cannot affect idle.
    for path in Path('/proc').glob('[0-9]*/comm'):
        try:
            if path.read_text().strip() != 'uflinux-desktop':
                continue
            env = dict(item.split('=', 1) for item in (path.parent / 'environ').read_text().split('\0')
                       if '=' in item)
            if 'WAYLAND_DISPLAY' not in env:
                continue
            owner = path.stat()
        except (OSError, UnicodeError):
            continue
        # The display worker publishes the monitor inventory asynchronously.
        # Keep probing the cache so the measurement never opens Settings.
        deadline = time.monotonic() + 15
        command = ['/usr/bin/uflinux-settingsctl', 'status', '--cached']
        while True:
            raw = subprocess.check_output(command, env=env, user=owner.st_uid,
                                          group=owner.st_gid, extra_groups=[],
                                          text=True, timeout=30)
            state = json.loads(raw)['displays']
            outputs = sorted((o['name'], o['scale'], o['transform'], o['current'])
                             for o in state['outputs'] if o['enabled'])
            if outputs:
                return {'renderer': state['renderer'], 'outputs': outputs}
            if time.monotonic() >= deadline:
                break
            time.sleep(.25)
    raise RuntimeError('No active UFLinux display configuration')


def environment():
    """The inputs a set of sessions has to agree on before their figures compare."""
    packages = subprocess.run(['apk', '--no-network', 'info', '-v'], text=True, stdout=subprocess.PIPE, check=True)
    runlevels = sorted(str(path.relative_to('/etc/runlevels'))
                       for path in Path('/etc/runlevels').glob('*/*'))
    modes = sorted(f'{path.parent.name}={mode}'
                   for path in Path('/sys/class/drm').glob('*/modes')
                   # A disconnected connector exists with an empty modes file.
                   for mode in (path.read_text(errors='replace').split('\n', 1)[0],) if mode)
    artwork = sorted(f'{path.name}:{path.stat().st_size}'
                     for path in Path('/usr/share/backgrounds/uflinux').glob('*'))
    swaps = [row.split() for row in Path('/proc/swaps').read_text().splitlines()[1:]]
    return {'display': display_configuration(),
            'package_versions': sorted(p for p in packages.stdout.split()
                                       if p.startswith(('uflinux-', 'mesa-', 'gtk4.0-'))),
            'swap_config': [[s[0], s[2], s[4]] for s in swaps],
            'kernel': os.uname().release, 'machine': os.uname().machine,
            'cmdline': re.sub(r'\broot=(PART)?UUID=[a-fA-F0-9-]+', r'root=\1UUID=<disk>',
                              Path('/proc/cmdline').read_text().strip()),
            'packages_sha256': digest('\n'.join(sorted(packages.stdout.split()))),
            'runlevels_sha256': digest('\n'.join(runlevels)),
            'outputs_sha256': digest('\n'.join(modes)),
            'wallpapers_sha256': digest('\n'.join(artwork))}


def session_uid(processes):
    """The account that owns the compositor, or None with no graphical session."""
    for record in processes.values():
        if record['identity'].endswith('/uflinux-compositor'):
            return record['uid']
    return None


def summarize(first, second, seconds):
    """Group the second snapshot by executable and owner, with the first as base."""
    session = session_uid(second['processes'])
    groups, churned = {}, []
    for pid, now in sorted(second['processes'].items()):
        before = first['processes'].get(pid)
        if before is None or before['identity'] != now['identity']:
            # Born inside the window: its counters start at their present value.
            # Anything appearing during a window meant to be idle is worth naming.
            churned.append(now['identity'])
            before = {name: now[name] for name in ('voluntary', 'involuntary', 'ticks')}
        owner = 'session' if session is not None and now['uid'] == session else 'system'
        group = groups.get((now['identity'], owner))
        if group is None:
            group = groups[(now['identity'], owner)] = {
                'identity': now['identity'], 'owner': owner, 'instances': 0, 'threads': 0,
                'file_descriptors': 0, 'voluntary': 0, 'involuntary': 0, 'ticks': 0,
                **dict.fromkeys(FIELDS, 0)}
        group['instances'] += 1
        for field in FIELDS + ('threads', 'file_descriptors'):
            group[field] += now[field]
        group['ticks'] += max(0, now['ticks'] - before['ticks'])
        for tid, pair in now['tasks'].items():
            old = before.get('tasks', {}).get(tid, pair)
            for field, a, b in zip(('voluntary', 'involuntary'), pair, old):
                group[field] += max(0, a - b)
    rows = []
    for group in groups.values():
        row = dict(group)
        row.update({
            'voluntary_switches_per_second': round(group['voluntary'] / seconds, 3),
            'involuntary_switches_per_second': round(group['involuntary'] / seconds, 3),
            'cpu_percent': round(group['ticks'] * 100 / TICKS / seconds, 3)})
        rows.append(row)
    rows.sort(key=lambda row: -row['pss_bytes'])
    return rows, sorted(set(churned))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--idle-seconds', type=float, default=120)
    parser.add_argument('--settle-seconds', type=float, default=10)
    parser.add_argument('--report', type=Path, default=Path('/run/uflinux-session-idle.json'))
    args = parser.parse_args()
    assert os.geteuid() == 0, 'The session baseline has to read every process'
    assert args.idle_seconds >= 30, 'An idle window under 30 s cannot separate timers'
    time.sleep(args.settle_seconds)
    first = snapshot()
    began = time.monotonic()
    time.sleep(args.idle_seconds)
    elapsed = time.monotonic() - began
    second = snapshot()
    processes, churned = summarize(first, second, elapsed)
    memory = second['memory']
    cost = memory['MemTotal'] - memory['MemAvailable']
    owned = sum(row['pss_anon_bytes'] + row['pss_shmem_bytes'] for row in processes)
    result = {
        'accounting_version': 2,
        'scope': 'whole installed session, idle with no input',
        'environment': environment(),
        'idle_seconds': round(elapsed, 3),
        'memory': {'mem_total_bytes': memory['MemTotal'],
                   'mem_available_bytes': memory['MemAvailable'], 'cost_bytes': cost,
                   'slab_bytes': memory['Slab'], 's_unreclaim_bytes': memory['SUnreclaim'],
                   'kernel_stack_bytes': memory['KernelStack'],
                   'page_tables_bytes': memory['PageTables'],
                   'vmalloc_used_bytes': memory['VmallocUsed'],
                   'swap_total_bytes': memory['SwapTotal']},
        'processes': processes,
        'process_count': sum(row['instances'] for row in processes),
        'process_pss_total_bytes': sum(row['pss_bytes'] for row in processes),
        'session_pss_bytes': sum(row['pss_bytes'] for row in processes if row['owner'] == 'session'),
        'system_pss_bytes': sum(row['pss_bytes'] for row in processes if row['owner'] == 'system'),
        # What no process owns: kernel text and data, slab, page tables, and files in
        # tmpfs that nothing has mapped. The whole-system cost, minus double counting.
        'unattributed_bytes': max(0, cost - owned),
        'switches_per_second': round(sum(row['voluntary_switches_per_second']
                                      + row['involuntary_switches_per_second']
                                      for row in processes), 3),
        'swap': [{'device': s[0], 'used_kib': int(s[3]), 'priority': int(s[4])}
                 for s in (row.split() for row in Path('/proc/swaps').read_text().splitlines()[1:])],
        'zram_memory_bytes': {p.parent.name: int(p.read_text().split()[2])
                              for p in Path('/sys/block').glob('zram*/mm_stat')},
        'pressure_stalled_ms': difference(first['pressure'], second['pressure']),
        'counters': difference(first['counters'], second['counters']),
        'pending_timers': second['timers'],
        'process_churn': len(churned),
        'churned_processes': churned,
        'limitations': ['A process is charged to the graphical session when it shares the '
                        'compositor account, which includes a shell an operator left open',
                        'unattributed_bytes covers kernel text, slab, page tables and unmapped '
                        'tmpfs contents together, not the kernel alone',
                        'One output on the reference VM, so per-output duplication is invisible',
                        'Measured after the desktop settled, not during login or first paint',
                        'Stall figures stay absent until the kernel sets CONFIG_PSI',
                        'Pending timers are absent where the kernel lists no timer entries, so a '
                        'stray periodic timer can then show only in the context switch rate']}
    # The marker lives in the file rather than only on the console, the way the
    # installed Settings harness does it: one long line through the serial console
    # is the easiest thing to lose.
    Path(args.report).write_text('UFLINUX_SESSION_METRICS:' + json.dumps(result, separators=(',', ':')) + '\n')
    print('session idle: %d MiB of %d MiB installed, %d MiB in %d processes, %.2f switches/s'
          % (cost // 1048576, memory['MemTotal'] // 1048576,
             result['process_pss_total_bytes'] // 1048576, result['process_count'],
             result['switches_per_second']))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
