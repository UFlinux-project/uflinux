#!/usr/bin/env python3
"""Exercise smart dock membership in a disposable, otherwise empty desktop session."""
import json
import subprocess
import time

import gi
gi.require_version('Gtk', '4.0')
from gi.repository import Gio, GLib, Gtk
from compositor_control import SHELL, _bus, _request, control, primary_size, state


def wait(check):
    end = time.monotonic() + 10
    context = GLib.MainContext.default()
    while time.monotonic() < end:
        while context.pending():
            context.iteration(False)
        if check():
            return
        time.sleep(.025)
    raise AssertionError((signals, len(state()['windows'])))


def apply(appearance):
    request = {'action': 'set-appearance', 'appearance': appearance}
    subprocess.run(['uflinux-settingsctl', 'request'], input=json.dumps(request),
                   text=True, check=True, timeout=10)


def hit(bus, sender, path, interface, name, params):
    monitor, overlap = params.unpack()
    if monitor == 'Meta-0':
        signals.append(overlap)


def show_desktop():
    control('WindowAction', '(ts)', (0, 'show-desktop'))


def drag_across_dock():
    def send(cmd, **args):
        _request(dict(cmd=cmd, **args))

    width, height = primary_size()
    frame = next(w['geometry'] for w in state()['windows'] if not w['minimized'])
    x, y = frame['x'] + frame['w']//2, frame['y'] + frame['h']//2
    send('move', x=x, y=y)
    send('key', key='Super_L', state='press')
    send('button', button='left', state='press')
    try:
        send('move', x=width//2, y=height-45)
        wait(lambda: signals == [True])
        for offset in range(10, 90, 10):
            send('move', x=width//2+offset, y=height-45)
        for dy in (40, 20, 0):
            send('move', x=x, y=y+dy)
        wait(lambda: signals == [True, False])
    finally:
        send('button', button='left', state='release')
        send('key', key='Super_L', state='release')


if __name__ == '__main__':
    Gtk.init()
    assert not state()['windows'] and len(state()['outputs']) == 1
    original = json.loads(subprocess.check_output(
        ['uflinux-settingsctl', 'status', '--cached'], text=True))['appearance']
    signals, clients = [], []
    sub = _bus().signal_subscribe(SHELL, SHELL, 'DockOverlap', '/org/uflinux/Compositor1',
                                  None, Gio.DBusSignalFlags.NONE, hit)
    try:
        # Force a new dock so the initial overlap notification is observable.
        apply(dict(original, desktop=dict(original['desktop'], layout='uflinux')))
        time.sleep(.5)
        apply(dict(original, desktop=dict(original['desktop'], layout='gate',
              positions=dict(original['desktop']['positions'], gate='bottom', gate_hide=True))))
        wait(lambda: signals and not signals[-1])
        for count in (1, 20, 100):
            while len(clients) < count:
                win = Gtk.Window(title=f'Dock probe {len(clients)}')
                win.set_default_size(120, 80)
                win.set_decorated(False)
                win.present()
                clients.append(win)
            wait(lambda: len(state()['windows']) == count)
            for win in clients[1:]:
                win.minimize()
            wait(lambda: sum(w['minimized'] for w in state()['windows']) == count-1 and not signals[-1])
            signals.clear()
            drag_across_dock()
            signals.clear()
            clients[0].maximize()
            wait(lambda: signals == [True])
            show_desktop()
            wait(lambda: signals == [True, False])
            show_desktop()
            wait(lambda: signals == [True, False, True])
            clients[0].unmaximize()
            wait(lambda: signals == [True, False, True, False])
            print(count, 'windows passed', flush=True)
    finally:
        _bus().signal_unsubscribe(sub)
        for win in clients:
            win.destroy()
        apply(original)
