#!/usr/bin/env python3
"""Bound input-to-accessible, painted popup latency in a prepared desktop session.

The result includes CLI, AT-SPI or headless pointer dispatch and observation overhead.
It is a diagnostic upper bound, not a substitute for measuring physical panel
input or for the release latency gate. The resident must be started with
UFLINUX_SETTINGS_BENCH=1 and its stderr written to --log.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess
import time

import pyatspi
from gi.repository import GLib


MENUS = ('start', 'network', 'sound', 'power')
TITLES = {'start': 'Start menu', 'network': 'Network', 'sound': 'Sound', 'power': 'Power', 'bluetooth': 'Bluetooth'}
BUTTONS = {'start': 'Start', 'network': 'Network unavailable', 'sound': 'Audio unavailable', 'power': 'External power'}


def panel_button(menu):
    for app in pyatspi.Registry.getDesktop(0):
        if app.name != 'uflinux-desktop':
            continue
        for window in app:
            if window.name != 'UFlinux panel':
                continue
            for panel in window:
                offset = 0
                for node in panel:
                    bounds = node.queryComponent().getExtents(pyatspi.DESKTOP_COORDS)
                    if node.name == BUTTONS[menu] and node.getRoleName() in ('button', 'push button'):
                        return node, offset
                    offset += bounds.width
    raise AssertionError(f'Panel button not found for {menu}')


def usable(menu):
    for app in pyatspi.Registry.getDesktop(0):
        if app.name != 'uflinux-desktop':
            continue
        for window in app:
            if window.name != TITLES[menu] or not window.getState().contains(pyatspi.STATE_SHOWING):
                continue
            queue = [window]
            while queue:
                node = queue.pop(0)
                state = node.getState()
                if state.contains(pyatspi.STATE_SHOWING) and state.contains(pyatspi.STATE_SENSITIVE):
                    if menu == 'start' and node.name == 'All Applications':
                        return True
                    if menu != 'start' and node.getRoleName() in ('button', 'push button', 'slider', 'check box', 'switch'):
                        return True
                try:
                    queue.extend([child for child in node if child])
                except Exception:
                    pass
    return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--log', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--desktop-pid', type=int)
    parser.add_argument('--rounds', type=int, default=100)
    parser.add_argument('--input', choices=('cli', 'panel', 'pointer'), default='cli')
    parser.add_argument('--include-bluetooth', action='store_true',
                        help='Also exercise Bluetooth via CLI, even without an adapter')
    args = parser.parse_args()
    if args.include_bluetooth and args.input != 'cli':
        parser.error('Bluetooth can only be opened reliably via CLI without an adapter')
    menus = (*MENUS, 'bluetooth') if args.include_bluetooth else MENUS
    if args.rounds < 1:
        parser.error('rounds must be positive')
    binary = os.environ['UFLINUX_DESKTOP_BIN']

    if args.input == 'pointer':
        from compositor_control import _request, local_key, primary_size
        width, height = primary_size()
        # Establish the virtual seat and activate the screencast away from
        # the panel. The first absolute motion can be lost during negotiation.
        local_key("Shift_L")
        _request(dict(cmd="move", x=width // 2, y=height // 2))
        time.sleep(.3)

    def command(*arguments):
        return subprocess.run([binary, *arguments], capture_output=True, text=True, check=True, timeout=5).stdout

    def measure(menu):
        offset = args.log.stat().st_size
        arguments = ['--start-menu'] if menu == 'start' else ['--panel', menu]
        button, _ = panel_button(menu) if args.input != 'cli' else (None, None)
        if args.input == 'pointer':
            bounds = button.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
            _request(dict(cmd='move', x=bounds.x + bounds.width // 2, y=height - bounds.height // 2))
        began_us = time.monotonic_ns() // 1000
        if args.input == 'pointer':
            _request(dict(cmd='button', button='left', state='press'))
            _request(dict(cmd='button', button='left', state='release'))
        elif button is not None:
            assert button.queryAction().doAction(0), f'Panel action failed for {menu}'
        else:
            command(*arguments, '--output', 'Meta-0')
        pattern = (r'UFLINUX_START_PAINT_US=(\d+)' if menu == 'start' else
                   r'UFLINUX_QUICK_PAINT_US=(\d+) panel=' + menu + r'\b')
        deadline = time.monotonic() + 10
        painted = None
        while time.monotonic() < deadline:
            while GLib.MainContext.default().pending():
                GLib.MainContext.default().iteration(False)
            with args.log.open() as stream:
                stream.seek(offset)
                candidates = (int(value) for value in re.findall(pattern, stream.read()))
                painted = next((value for value in candidates if value >= began_us), None)
            if painted is not None:
                if usable(menu):
                    break
            time.sleep(.002)
        else:
            status = command('--status')
            with args.log.open() as stream:
                stream.seek(offset)
                tail = stream.read()[-2000:]
            raise AssertionError(f'{menu} did not become accessible after painting; status={status.strip()}, accessible={usable(menu)}, began={began_us}, painted={painted}, input={args.input}, log={tail!r}')
        observed_us = time.monotonic_ns() // 1000
        command('--hide')
        # Let the compositor finish unmapping before the next independent input.
        time.sleep(.1)
        return {'paint_ms': (painted - began_us) / 1000,
                'accessible_upper_bound_ms': (observed_us - began_us) / 1000}

    def resources():
        proc = Path('/proc') / str(args.desktop_pid)
        if (proc / 'comm').read_text().strip() != 'uflinux-desktop':
            raise ValueError('Expected the desktop process')
        # Other clients opening or closing the same libraries can change
        # shared PSS. Keep the breakdown alongside the original total gate.
        fields = {'Pss:': 'pss_kib', 'Pss_Anon:': 'anon_kib',
                  'Pss_File:': 'file_kib', 'Pss_Shmem:': 'shmem_kib',
                  'SwapPss:': 'swap_pss_kib'}
        memory = {}
        for line in (proc / 'smaps_rollup').read_text().splitlines():
            key, *values = line.split()
            if key in fields:
                memory[fields[key]] = int(values[0])
        if 'pss_kib' not in memory:
            raise ValueError('Missing desktop PSS')
        return dict(memory, threads=len(list((proc / 'task').iterdir())),
                    descriptors=len(list((proc / 'fd').iterdir())))

    results = {}
    memory = {}
    try:
        # Exercise all selected controls before measuring retained resources.
        for menu in menus:
            results[menu] = {'initial': measure(menu), 'samples': []}
        if args.desktop_pid:
            time.sleep(1)
            memory['warm'] = resources()
        for _ in range(args.rounds):
            for menu in menus:
                results[menu]['samples'].append(measure(menu))
        for result in results.values():
            for field, summary in [('paint_ms', 'paint_p95_ms'),
                                   ('accessible_upper_bound_ms', 'upper_bound_p95_ms')]:
                values = sorted(sample[field] for sample in result['samples'])
                result[summary] = values[math.ceil(.95 * len(values)) - 1]
        if args.desktop_pid:
            time.sleep(1)
            memory['cycled'] = resources()
            memory['delta'] = {key: value - memory['warm'][key]
                               for key, value in memory['cycled'].items()}
    finally:
        command('--hide')
    source = {'cli': 'CLI startup', 'panel': 'AT-SPI action', 'pointer': 'Mutter virtual pointer dispatch'}
    output = {'measurement': args.input + '-to-accessibility-after-paint-upper-bound', 'menus': results,
              'limitations': [f'Includes {source[args.input]} and accessibility observation overhead',
                              'Physical input latency and release readiness require separate tests']}
    if memory:
        output['resources'] = memory
    args.output.write_text(json.dumps(output, indent=2) + '\n')
    if memory and args.rounds >= 100:
        delta = memory['delta']
        if delta['pss_kib'] > 5 * 1024 or delta['threads'] > 0 or delta['descriptors'] > 0:
            raise AssertionError(f'Desktop retained resources after {args.rounds} cycles: {delta}')
    print('Painted and accessible menu probe passed')


if __name__ == '__main__':
    main()
