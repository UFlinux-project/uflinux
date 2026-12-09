#!/usr/bin/env python3
"""Measure the existing resident desktop without replacing its supervised process."""
import json
import os
from pathlib import Path
import re
import subprocess
import time

results = Path('/tmp/uflinux-settings-smoke-results')
results.mkdir(parents=True, exist_ok=True)
# The preferences test crashes the shell on purpose to prove the supervisor
# restarts it, and the replacement owns the bus name under a new process id. The
# id the session exported is therefore the one that is certainly gone, so follow
# the file the suite keeps current and fall back to the exported one.
desktop = int((results / 'service.pid').read_text()
              if (results / 'service.pid').is_file() else os.environ['UFLINUX_DESKTOP_PID'])
log_path = Path(os.environ['UFLINUX_DESKTOP_LOG'])
def command(*args):
    return subprocess.run(['uflinux-desktop', *args], stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, text=True, check=True, timeout=10).stdout
def status():
    return json.loads(command('--status'))
def wait(predicate, message):
    # The shell whose menus this measures has just been restarted by the
    # supervisor, and under emulation rebuilding a window tree takes seconds, so
    # the budget is wall-clock rather than a fixed number of polls.
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        try:
            os.kill(desktop, 0)
        except ProcessLookupError:
            raise AssertionError(f'Desktop {desktop} exited; ' + log_path.read_text(errors='replace')[-4000:]) from None
        if predicate(): return
        time.sleep(.05)
    raise AssertionError(message)
def pss(pid):
    return int(next(line.split()[1] for line in Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines() if line.startswith('Pss:'))) * 1024
def ticks(pid):
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    return int(fields[11]) + int(fields[12])

command('--hide')
wait(lambda: status()['ready'] and status()['popup'] is None, 'Desktop did not prepare its hidden menus')
maps = Path(f'/proc/{desktop}/maps').read_text()
# The session Settings service, and with it the audio backend, runs inside the
# shell, so libpulse belongs in this address space; what has to stay out is the
# window toolkit. The shell lives for the whole session and draws its own plain
# GTK4 panels, while libadwaita belongs to the Settings window, a separate process.
assert 'libadwaita' not in maps, 'Desktop shell links libadwaita'
baseline = pss(desktop)
# The log holds GTK warnings with multi-byte characters, so the byte offset
# must slice bytes, not the decoded text, or the marker loses its prefix.
start_offset = log_path.stat().st_size
def tail():
    return log_path.read_bytes()[start_offset:].decode('utf-8', 'replace')
command('--start-menu', '--output', 'HEADLESS-1')
wait(lambda: status()['popup'] == 'start', 'Start did not open')
# An empty log means this is not the process the suite started: a desktop that
# D-Bus-activated itself writes to the session bus instead of the run's log.
wait(lambda: 'UFLINUX_START_MENU_FIRST_FRAME_MS=' in tail(),
     f'No painted Start frame; the desktop log holds {log_path.stat().st_size} bytes')
command('--hide')
samples = []
for _ in range(10):
    command('--start-menu'); wait(lambda: status()['popup'] == 'start', 'Start did not open')
    samples.append(pss(desktop))
    command('--start-menu'); wait(lambda: status()['popup'] is None, 'Start did not close')
closed = pss(desktop)
before = ticks(desktop); began = time.monotonic(); time.sleep(2)
idle = (ticks(desktop) - before) / os.sysconf('SC_CLK_TCK') / (time.monotonic() - began) * 100
frames = [float(v) for v in re.findall(r'UFLINUX_START_MENU_FIRST_FRAME_MS=([\d.]+)', tail())]
# This smoke run is diagnostic; native release gates use the dedicated multi-session harness.
metrics = {'start_frame_ms': frames, 'desktop_initial_pss_bytes': baseline,
           'desktop_closed_pss_bytes': closed, 'desktop_peak_pss_bytes': max(samples),
           'idle_cpu_percent': round(idle, 3), 'open_close_cycles': 10,
           'scope': 'resident desktop; headless smoke, not the native latency acceptance test'}
assert closed - baseline <= 12 * 1024**2, metrics
assert not re.search(r'panicked at|CRITICAL|assertion.*failed', log_path.read_text()), log_path.read_text()
(results / 'launcher-metrics.json').write_text(json.dumps(metrics, indent=2) + '\n')
print('Resident desktop Start readiness, painted frame, repeated toggles and memory passed')
