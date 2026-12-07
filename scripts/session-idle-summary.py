#!/usr/bin/env python3
"""Compare whole-session idle baselines and detect a regression. No release approval.

The first published baseline has no absolute budget to fail against, so every rule
here is a comparison between two sets of sessions: a set built from the previous
release and a set built from the one being tested. Absolute MiB and wake-per-second
budgets belong in this file once three clean sessions of one release exist and the
spread between them is known.
"""
import argparse
import json
from pathlib import Path
import statistics
import sys

# Environment inputs a set of sessions has to agree on. The command line is one of
# them: a boot into the tty or debug_init runlevel changes the process set entirely.
COMPARATORS = ('kernel', 'machine', 'cmdline', 'packages_sha256', 'runlevels_sha256',
               'outputs_sha256', 'wallpapers_sha256')
MIB = 1024 * 1024
# A whole-system figure has to move by this much, in percent or absolute, to count.
COST_TOLERANCE = (.02, 8 * MIB)
PROCESS_TOLERANCE = (.05, 4 * MIB)
# One executable is only worth naming when it grew both proportionally and usefully.
GROUP_TOLERANCE = (.25, 2 * MIB)
WAKE_TOLERANCE = (.5, .25)


def median(sessions, key):
    return statistics.median(session[key] for session in sessions)


def figure(session, key):
    """A figure that lives under memory for some keys and at the top level for others."""
    return session['memory'][key] if key in session['memory'] else session[key]


def spread_of(sessions, key):
    values = [figure(session, key) for session in sessions]
    return max(values) - min(values)


def check_set(name, sessions, failures, notes):
    """Reject a set that cannot be compared, before any figure is read from it."""
    if len(sessions) < 3:
        raise ValueError(f'{name}: at least three sessions are required')
    environment = sessions[0]['environment']
    for index, session in enumerate(sessions, 1):
        if session.get('accounting_version') != 1:
            raise ValueError(f'{name} session {index}: incompatible session accounting')
        if session['idle_seconds'] < 60:
            raise ValueError(f'{name} session {index}: the idle window is under 60 seconds')
        observed = {key: session['environment'].get(key) for key in COMPARATORS}
        if observed != {key: environment.get(key) for key in COMPARATORS}:
            raise ValueError(f'{name}: sessions must use the same kernel, command line, '
                             'package set, runlevels, outputs and wallpapers')
        if session['process_churn']:
            failures.append(
                f'{name} session {index}: {session["process_churn"]} processes started during the '
                'idle window, which was not idle: '
                + ', '.join(session.get('churned_processes') or ['unknown']))
        if session['pending_timers'] is None:
            notes.append(f'{name} session {index}: the kernel does not expose pending timers, '
                         'so a periodic timer can show only in the wake rate')


def totals(sessions):
    """Per-executable figures, averaged over the set so a one-off session cannot fail."""
    groups = {}
    for session in sessions:
        for row in session['processes']:
            group = groups.setdefault(row['identity'], {'pss_bytes': [], 'wakes_per_second': [],
                                                        'file_descriptors': [], 'threads': []})
            group['pss_bytes'].append(row['pss_bytes'])
            group['wakes_per_second'].append(row['voluntary_switches_per_second']
                                             + row['involuntary_switches_per_second'])
            group['file_descriptors'].append(row['file_descriptors'])
            group['threads'].append(row['threads'])
    # A rate takes the median of a set; a memory or descriptor count takes the worst
    # session, so one unlucky run cannot hide a leak in the middle of the spread.
    return {identity: {key: (statistics.median(values) if key.endswith('_per_second')
                             else max(values))
                      for key, values in fields.items()}
            for identity, fields in groups.items()}



DESKTOP_EXECUTABLES = {'uflinux-desktop', 'uflinux-settingsd', 'xdg-desktop-portal-gtk4', 'mako'}


def desktop_process(identity):
    return Path(identity).name in DESKTOP_EXECUTABLES


def desktop_totals(sessions):
    fields = ('pss_bytes', 'pss_anon_bytes', 'pss_file_bytes', 'pss_shmem_bytes')
    values = {key: [] for key in (*fields, 'wakes_per_second')}
    for session in sessions:
        rows = [row for row in session['processes'] if desktop_process(row['identity'])]
        for key in fields:
            values[key].append(sum(row.get(key, 0) for row in rows))
        values['wakes_per_second'].append(sum(row['voluntary_switches_per_second']
                                              + row['involuntary_switches_per_second'] for row in rows))
    return {key: statistics.median(samples) for key, samples in values.items()}

def over(amount, old, tolerance):
    """Whether new exceeds old by more than both a proportion and an absolute floor."""
    fraction, floor = tolerance
    return amount > old * (1 + fraction) and amount - old > floor


def summarize(baselines, replacements):
    failures, notes = [], []
    check_set('baseline', baselines, failures, notes)
    check_set('replacement', replacements, failures, notes)
    environment = baselines[0]['environment']
    result = {'scope': 'whole installed session, idle only; this is not a desktop release gate',
              'environment': environment, 'sessions': {'baseline': len(baselines),
                                                       'replacement': len(replacements)},
              'metrics': {}, 'notes': sorted(set(notes)), 'failures': failures}
    for key, label, tolerance in (
            ('cost_bytes', 'memory_cost_bytes', COST_TOLERANCE),
            ('unattributed_bytes', 'unattributed_bytes', COST_TOLERANCE),
            ('process_pss_total_bytes', 'process_pss_bytes', PROCESS_TOLERANCE),
            ('session_pss_bytes', 'graphical_session_pss_bytes', PROCESS_TOLERANCE)):
        old = statistics.median([figure(session, key) for session in baselines])
        new = statistics.median([figure(session, key) for session in replacements])
        entry = {'baseline': old, 'replacement': new}
        if label == 'memory_cost_bytes':
            # The spread across a set says how much of any later delta is only noise.
            entry['baseline_spread'] = spread_of(baselines, key)
        result['metrics'][label] = entry
        if over(new, old, tolerance):
            failures.append(f'{label}: rose from {old} to {new} bytes')
    old_wakes = median(baselines, 'wakes_per_second')
    new_wakes = median(replacements, 'wakes_per_second')
    result['metrics']['idle_wakes_per_second'] = {'baseline': old_wakes, 'replacement': new_wakes,
                                                 'replacement_worst': max(
                                                     s['wakes_per_second'] for s in replacements)}
    if over(new_wakes, old_wakes, WAKE_TOLERANCE):
        failures.append(f'idle_wakes_per_second: rose from {old_wakes} to {new_wakes}')
    before, after = totals(baselines), totals(replacements)
    consolidated = (
        any(desktop_process(identity) and Path(identity).name != 'uflinux-desktop' for identity in before)
        and any(Path(identity).name == 'uflinux-desktop' for identity in after)
        and all(Path(identity).name == 'uflinux-desktop' for identity in after if desktop_process(identity))
    )
    if consolidated:
        old, new = desktop_totals(baselines), desktop_totals(replacements)
        result['metrics']['desktop_processes'] = {'baseline': old, 'replacement': new}
        for key, tolerance in (('pss_bytes', GROUP_TOLERANCE), ('wakes_per_second', WAKE_TOLERANCE)):
            if over(new[key], old[key], tolerance):
                failures.append(f'desktop processes: {key} rose from {old[key]} to {new[key]}')
    for identity, group in sorted(after.items()):
        if consolidated and desktop_process(identity):
            continue
        if identity not in before:
            failures.append(f'{identity}: new resident process, {group["pss_bytes"]} bytes')
            continue
        old, new = before[identity]['pss_bytes'], group['pss_bytes']
        if over(new, old, GROUP_TOLERANCE):
            failures.append(f'{identity}: PSS rose from {old} to {new} bytes')
        old, new = before[identity]['wakes_per_second'], group['wakes_per_second']
        if over(new, old, WAKE_TOLERANCE):
            failures.append(f'{identity}: wake rate rose from {old} to {new} per second')
    result['metrics']['removed_processes'] = sorted(set(before) - set(after))
    for key in ('file_descriptors', 'threads'):
        old = sum(row[key] for session in baselines for row in session['processes']) / len(baselines)
        new = sum(row[key] for session in replacements for row in session['processes']) \
            / len(replacements)
        result['metrics'][key + '_total'] = {'baseline': round(old, 1), 'replacement': round(new, 1)}
        if new > old + 8:
            failures.append(f'{key}: total rose from {round(old, 1)} to {round(new, 1)}')
    reclaim = lambda sessions: statistics.median(
        sum(session['counters'].get(name, 0) for name in
            ('pgscan_kswapd', 'pgscan_direct', 'allocstall_normal', 'allocstall_movable'))
        / session['idle_seconds'] for session in sessions)
    old, new = reclaim(baselines), reclaim(replacements)
    result['metrics']['reclaim_scans_per_second'] = {'baseline': round(old, 4),
                                                    'replacement': round(new, 4)}
    if new > old + .05:
        failures.append(f'reclaim_scans_per_second: rose from {round(old, 4)} to {round(new, 4)}, '
                        'which means the low-memory watermarks are being reached more often')
    result['metrics']['largest_processes'] = [
        {'identity': identity, 'pss_bytes': group['pss_bytes'],
         'wakes_per_second': group['wakes_per_second']}
        for identity, group in sorted(after.items(), key=lambda item: -item[1]['pss_bytes'])[:12]]
    result['session_idle_checks_passed'] = not failures
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, action='append', required=True)
    parser.add_argument('--replacement', type=Path, action='append', required=True)
    parser.add_argument('--output', type=Path)
    args = parser.parse_args()
    try:
        result = summarize([json.loads(path.read_text()) for path in args.baseline],
                           [json.loads(path.read_text()) for path in args.replacement])
    except (OSError, ValueError, TypeError, KeyError) as error:
        print(f'Cannot summarize session idle measurements: {error}', file=sys.stderr)
        return 2
    rendered = json.dumps(result, indent=2) + '\n'
    if args.output:
        args.output.write_text(rendered)
    print(rendered, end='')
    return 0 if result['session_idle_checks_passed'] else 1


if __name__ == '__main__':
    sys.exit(main())
