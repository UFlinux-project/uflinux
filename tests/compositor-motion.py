#!/usr/bin/env python3
"""Check painted motion in private UFlinux test sessions. Supply uflinux-compositor on PATH."""
import argparse
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from compositor_control import control, local_key, scale, state, _request

ROOT = Path(__file__).resolve().parents[1]


def client(decorated):
    import gi
    gi.require_version('Gtk', '4.0')
    from gi.repository import GLib, Gtk
    Gtk.init()
    window = Gtk.Window(title='motion-probe')
    window.set_decorated(decorated)
    window.set_default_size(420, 300)
    window.set_child(Gtk.Label(label='Motion'))
    window.present()
    GLib.MainLoop().run()


def geometry():
    rect = state()["windows"][0]["geometry"]
    return tuple(rect[k] for k in ('x', 'y', 'w', 'h'))


def close(a, b):
    return all(abs(i-j) <= .6 for i, j in zip(a, b, strict=True))


def painted(log, start):
    for line in log.read_text().splitlines():
        if not line.startswith('PAINT '):
            continue
        _, t, *data = line.split()
        if int(t) < start:
            continue
        x, y, w, h, bx, by, bw, bh, ax, ay, aw, ah, opacity = map(float, data)
        # Reconstruct the client frame inside the transformed decoration bounds.
        yield ((int(t)-start)/1000, (ax+(x-bx)*aw/bw, ay+(y-by)*ah/bh, w*aw/bw, h*ah/bh))


def action(wid, name):
    control('WindowAction', '(ts)', (wid, name))


def key_return():
    for down in (True, False):
        control('TestKey', '(ub)', (0xff0d, down))


def move(log, proc, wid, name, target, delay=0, motion=True):
    before = geometry()
    if name == 'snap':
        action(0, 'snap')
        time.sleep(.15)
        if target[0]:
            local_key('Right')
    if delay:
        proc.send_signal(signal.SIGSTOP)
    start = time.monotonic_ns() // 1000
    try:
        if name == 'snap':
            key_return()
        else:
            action(wid, name)
        time.sleep(delay/1000)
    finally:
        if delay:
            proc.send_signal(signal.SIGCONT)
    time.sleep(.36)
    paints = list(painted(log, start))
    assert geometry() == target and paints and close(paints[-1][1], target), (name, geometry(), target, paints)
    last = before
    for _, rect in paints:
        for i, j, v in zip(last, target, rect):
            assert min(i,j)-.6 <= v <= max(i,j)+.6, (name, delay, before, target, paints)
        last = rect
    middle = [t for t, rect in paints if not close(rect, before) and not close(rect, target)]
    assert bool(middle) == motion, (name, delay, paints)
    if delay == 250 and motion:
        assert middle[0] < delay, ('no fallback during pause', paints)
        assert any(t < delay and close(rect, target) for t, rect in paints), paints
    print(name, delay, 'ms client pause,', len(middle), 'intermediate paints', flush=True)


def drag_checks(log, proc):
    # Exercise Mutter's coalesced grab events through the virtual input seat.
    def send(cmd, **args):
        _request(dict(cmd=cmd, **args))
    x, y, w, h = geometry()
    send('move', x=x+w//2, y=y+h//2)
    send('key', key='Super_L', state='press')
    send('button', button='left', state='press')
    send('move', x=640, y=135)
    for _ in range(3):
        send('move', x=640, y=0)
        for offset in [102, 107]*30:
            send('move', x=640+offset, y=0)
        assert state()['snap_layouts']
        send('move', x=755, y=0)
        assert not state()['snap_layouts']
    assert log.read_text().splitlines().count('DRAG_PICKER') == 3
    send('combo', keys='Escape')
    send('button', button='left', state='release')
    send('key', key='Super_L', state='release')
    assert geometry() == (x,y,w,h)

    # Super+middle resizes on the default Mutter seat. A stalled client
    # should follow the pointer using the last buffer, without easing.
    send('move', x=x+w-18, y=y+h-18)
    send('key', key='Super_L', state='press')
    send('button', button='middle', state='press')
    proc.send_signal(signal.SIGSTOP)
    start = time.monotonic_ns() // 1000
    try:
        for delta in (20, 40, 60, 80):
            send('move', x=x+w-18+delta, y=y+h-18+delta)
        time.sleep(.10)
        paints = list(painted(log, start))
        assert paints and close(paints[-1][1], (x, y, w+80, h+80)), paints
        send('button', button='middle', state='release')
        send('key', key='Super_L', state='release')
    finally:
        proc.send_signal(signal.SIGCONT)
    time.sleep(.25)
    assert close(geometry(), paints[-1][1])


def session(args):
    log = Path(os.environ['XDG_RUNTIME_DIR'])/'compositor.log'
    assert not state()['windows']
    if args.fractional:
        scale(1.25)
        time.sleep(.2)
    control('Configure', '(a{su})', ({'motion':1, 'speed':1, 'preview':1, 'shortcut':1},))
    control('Preferences', '(bbuuuaa(iiii))', (True,False,0,500,0,[[(0,0,6000,12000),(6000,0,12000,12000)]]))
    proc = subprocess.Popen([sys.executable, __file__, '--client'] + (['--decorated'] if args.decorated else []))
    helpers = []
    try:
        for _ in range(100):
            if state()['windows']:
                break
            time.sleep(.05)
        time.sleep(.4)
        wid = state()['windows'][0]['id']
        floating = geometry()
        for delay in args.delays:
            move(log, proc, wid, 'snap', (0,0,640,720), delay)
            if delay == 0:
                # A position-only move may have no new buffer to wait for.
                move(log, proc, wid, 'snap', (640,0,640,720))
            move(log, proc, wid, 'restore', floating)
        move(log, proc, wid, 'maximize', (0,0,1280,720))
        move(log, proc, wid, 'restore', floating)
        start = time.monotonic_ns() // 1000
        action(wid, 'maximize')
        time.sleep(.075)
        reversal = time.monotonic_ns() // 1000
        action(wid, 'restore')
        time.sleep(.35)
        path = list(painted(log, start))
        assert geometry() == floating and close(path[-1][1], floating)
        # A reversal must not briefly paint a fully maximized window.
        assert all(not close(rect, (0,0,1280,720)) for t, rect in path if t < 140), path
        # The client may answer an obsolete snap just before the restore.
        if not args.xwayland:
            action(0, 'snap')
            time.sleep(.15)
            proc.send_signal(signal.SIGSTOP)
            try:
                key_return()
                time.sleep(.065)
                action(wid, 'restore')
                time.sleep(.045)
            finally:
                proc.send_signal(signal.SIGCONT)
            time.sleep(.35)
            assert geometry() == floating and close(list(painted(log, reversal))[-1][1], floating)
        if args.drag:
            helpers.append(subprocess.Popen(['pipewire']))
            helpers.append(subprocess.Popen(['wireplumber']))
            time.sleep(.8)
            drag_checks(log, proc)
            floating = geometry()
        control('Configure', '(a{su})', ({'motion':0},))
        move(log, proc, wid, 'snap', (0,0,640,720), motion=False)
        move(log, proc, wid, 'restore', floating, motion=False)
        # Destroy a client during fallback, then let its timeline expire.
        control('Configure', '(a{su})', ({'motion':1, 'speed':1},))
        proc.send_signal(signal.SIGSTOP)
        action(wid, 'maximize')
        time.sleep(.06)
        proc.kill()
        proc.wait(timeout=5)
        time.sleep(.25)
        assert not state()['windows']
        assert 'CRITICAL' not in log.read_text()
    finally:
        if proc.poll() is None:
            proc.send_signal(signal.SIGCONT)
        for p in [proc, *reversed(helpers)]:
            p.terminate()
            p.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--hz', type=int, default=60)
    parser.add_argument('--delays', nargs='+', type=int, default=[0,5,16,50,75,250])
    parser.add_argument('--decorated', action='store_true')
    parser.add_argument('--fractional', action='store_true', help='use a 1.25x output')
    parser.add_argument('--xwayland', action='store_true', help='use a native X11 GTK client')
    parser.add_argument('--drag', action='store_true', help='also test the picker using PipeWire and GStreamer')
    parser.add_argument('--client', action='store_true', help=argparse.SUPPRESS)
    parser.add_argument('--session', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.client:
        return client(args.decorated)
    if args.session:
        return session(args)
    with tempfile.TemporaryDirectory() as runtime:
        env = dict(os.environ, HOME=runtime, XDG_RUNTIME_DIR=runtime, GTK_A11Y='none',
                   GSETTINGS_BACKEND='memory', G_DEBUG='fatal-criticals', LC_ALL='C',
                   UFLINUX_MOTION_TRACE='1', PYTHONDONTWRITEBYTECODE='1')
        spec = ('1600x900' if args.fractional else '1280x720') + f'@{args.hz}'
        child = [sys.executable, __file__, '--session', *sys.argv[1:]]
        if args.xwayland:
            env.update(LIBGL_ALWAYS_SOFTWARE='1', GSK_RENDERER='cairo', LP_NUM_THREADS='2')
            with (Path(runtime)/'compositor.log').open('w') as log:
                result = subprocess.run(['dbus-run-session', '--', 'uflinux-compositor', '--headless',
                    '--virtual-monitor', spec, '--role=test', '--', 'env', 'GDK_BACKEND=x11', *child],
                    env=env, stderr=log)
            if result.returncode:
                print((Path(runtime)/'compositor.log').read_text()[-2400:], file=sys.stderr)
                result.check_returncode()
            return
        subprocess.run(['dbus-run-session', '--', 'sh', '-ec', """
            . "$1"
            uflinux_headless_start "$2"
            trap 'kill "$compositor" 2>/dev/null || true; wait "$compositor" || true' EXIT
            shift 2
            "$@"
        """, 'motion', ROOT/'aports/uflinux-compositor/headless.sh', spec, *child], env=env, check=True)


if __name__ == '__main__':
    main()
