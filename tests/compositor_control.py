"""Drive a disposable UFlinux test session through Mutter and the shell bus."""
import atexit
import subprocess
import ctypes
import functools
import json
import platform
import re
import sys
import time

from gi.repository import Gio, GLib

SHELL = 'org.uflinux.Compositor1'
REMOTE = 'org.gnome.Mutter.RemoteDesktop'
CAST = 'org.gnome.Mutter.ScreenCast'

# What the compositor and the recorder are given to answer. A screencast stream appears
# once the compositor has wired the monitor to PipeWire, and a frame is written once a
# pipeline has converted and encoded the whole screen. Both are the same work everywhere,
# and the two architectures built through qemu-user TCG do it through an emulator as well,
# which is seconds of emulation rather than seconds of desktop. Nothing about the session
# being tested is slower to be correct, so the patience follows the architecture.
emulated = platform.machine() in ('riscv64', 'ppc64le')
STREAM_TIMEOUT_SECS = 60 if emulated else 5
ENCODE_TIMEOUT_SECS = 180 if emulated else 10

# What the session is given to answer a question about itself. Asking for the list of
# windows is one round trip through the compositor's own loop, and that loop is the same
# one that is mapping a terminal, animating a panel or drawing a wallpaper. An emulated
# machine is not slower to be correct, only slower to be asked, so a control call follows
# the architecture like every other wait here, instead of carrying a fixed five seconds
# that a busy translator spends before it reaches the reply.
CONTROL_TIMEOUT_SECS = 30 if emulated else 5

# How long one pointer step is given before the next one is sent. A motion and a press
# sent back to back reach the compositor as one burst, and a press handled in the same
# round of the input queue as the motion in front of it is routed by where the pointer
# was before that motion, not where the check aimed it: the press lands on whatever the
# last click left under the pointer and looks like a press that did nothing. A pointer
# moved by a hand is never pressed within one repaint of the screen it points at, and an
# emulated machine takes longer than a machine to finish one, so the gap follows the
# architecture like the rest of the patience in this suite.
POINTER_SETTLE_SECS = 3 if emulated else .05


@functools.cache
def _bus():
    return Gio.bus_get_sync(Gio.BusType.SESSION)


def _call(dest, path, interface, method, signature='', args=()):
    bus = _bus()
    return bus.call_sync(dest, path, interface, method,
                         GLib.Variant(signature, args) if signature else None,
                         None, Gio.DBusCallFlags.NO_AUTO_START,
                         1000 * CONTROL_TIMEOUT_SECS, None).unpack()


def control(method, signature='', args=()):
    return _call(SHELL, '/org/uflinux/Compositor1', SHELL, method, signature, args)


def windows():
    return [dict(zip(('id', 'app_id', 'title', 'focused', 'minimized', 'current', 'fullscreen'), row))
            for row in control('ListWindows')[0]]


def window(action, *, app_id=None, title=None):
    matches = [w for w in windows() if (title is None or w['title'] == title)
               and (app_id is None or w['app_id'] == app_id)]
    if not matches:
        raise AssertionError(f'No window matches {app_id=} {title=}')
    control('WindowAction', '(ts)', (matches[-1]['id'], action))


def _rect(values):
    return dict(zip(('x', 'y', 'w', 'h'), values))


def state():
    monitors, spaces, cells, selected, opened, dragging, moving, preview = control('TestState')
    outputs = [dict(name=name, focused=focused, x=x, y=y, width=w, height=h, usable=_rect(area))
               for name, focused, x, y, w, h, *area in monitors]
    geometry = {row[0]: row[1:] for row in control('TestGeometry')[0]}
    clients = windows()
    for client in clients:
        bounds = geometry.get(client['id'])
        if bounds:
            client['geometry'] = _rect(bounds)
            tile = tuple(bounds[4:])
            client['snapped'] = {(0, 0, 0, 0): None, (6000, 0, 12000, 12000): 'right',
                                 (0, 0, 6000, 12000): 'left'}.get(tile, 'custom')
    layouts = None
    if cells:
        layouts = dict(cells=[(*cell, True) for cell in cells], selected=selected,
                       keyboard=not dragging, geometry=cells[0])
    return dict(windows=clients, outputs=outputs, workspaces=[dict(windows=w) for w in spaces],
                overview=dict(open=opened and not cells), moving=moving, snap_layouts=layouts,
                snap_preview=_rect(preview) if preview[2] else None)


def primary_size():
    primary = next(o for o in state()['outputs'] if o['name'] == 'Meta-0')
    return primary['width'], primary['height']


def output(connected):
    control('TestOutput', '(uu)', (1280, 720) if connected else (0, 0))


@functools.cache
def _input():
    # TestState is intentionally unavailable outside virtual test sessions.
    control('TestState')
    remote, = _call(REMOTE, '/org/gnome/Mutter/RemoteDesktop', REMOTE, 'CreateSession')
    sid, = _call(REMOTE, remote, 'org.freedesktop.DBus.Properties', 'Get',
                 '(ss)', (REMOTE + '.Session', 'SessionId'))
    cast, = _call(CAST, '/org/gnome/Mutter/ScreenCast', CAST, 'CreateSession',
                  '(a{sv})', ({'remote-desktop-session-id': GLib.Variant('s', sid)},))
    stream, = _call(CAST, cast, CAST + '.Session', 'RecordMonitor', '(sa{sv})', ('Meta-0', {}))
    node = _node(cast, stream, lambda: _call(REMOTE, remote, REMOTE+'.Session', 'Start'))
    def stop():
        try:
            _call(REMOTE, remote, REMOTE+'.Session', 'Stop')
        except GLib.Error:
            pass
    atexit.register(stop)
    return remote, stream, node


@functools.cache
def _activate_pointer(node):
    # Absolute motion is relative to an active capture stream.
    sink = subprocess.Popen(['gst-launch-1.0', '-q', 'pipewiresrc', f'path={node}',
                             '!', 'video/x-raw', '!', 'fakesink'])
    def close():
        sink.terminate()
        sink.wait(timeout=STREAM_TIMEOUT_SECS)
    atexit.register(close)
    # The compositor drops an absolute motion that arrives before the stream it is
    # measured against is recording, and the recorder here is a GStreamer consumer that
    # has to load its plugins and link the stream first. On an emulated machine that is
    # seconds of emulation, so a motion sent too early is the one thing a check cannot
    # retry its way out of: the pointer stays where it started and every later press is
    # aimed by a position the compositor never accepted.
    time.sleep(3 if emulated else .35)
    assert sink.poll() is None


def _notify(method, signature, *args):
    _call(REMOTE, _input()[0], REMOTE + '.Session', 'Notify' + method, signature, args)


def headless_key(name):
    _request(dict(cmd='combo', keys=name))


def headless_keycode(code):
    _notify('KeyboardKeycode', '(ub)', code, True)
    _notify('KeyboardKeycode', '(ub)', code, False)
    time.sleep(.05)


def local_key(name):
    symbol = _keysym(name)
    control('TestKey', '(ub)', (symbol, True))
    control('TestKey', '(ub)', (symbol, False))
    time.sleep(.05)


def reset_input():
    _input.cache_clear()
    _activate_pointer.cache_clear()


def pointer_move(x, y):
    _request(dict(cmd='move', x=x, y=y))


def pointer_click(x, y):
    pointer_move(x, y)
    _request(dict(cmd='button', button='left'))


def _keysym(name):
    name = {'Super': 'Super_L', 'logo': 'Super_L', 'Shift': 'Shift_L', 'shift': 'Shift_L',
            'ctrl': 'Control_L', 'Control': 'Control_L', 'alt': 'Alt_L'}.get(name, name)
    symbol = ctypes.CDLL('libxkbcommon.so.0').xkb_keysym_from_name(name.encode(), 0)
    if not symbol:
        raise ValueError(name)
    return symbol


def _key(name, down):
    _notify('KeyboardKeysym', '(ub)', _keysym(name), down)


def _request(request):
    cmd = request['cmd']
    if cmd == 'state':
        return state()
    if cmd == 'output_add':
        width, height = re.search(r':(\d+)x(\d+)@', request['spec']).groups()
        control('TestOutput', '(uu)', (int(width), int(height)))
    elif cmd == 'output_remove':
        output(False)
    elif cmd == 'move':
        _activate_pointer(_input()[2])
        x, y = request['x'], request['y']
        _notify('PointerMotionAbsolute', '(sdd)', _input()[1], float(x), float(y))
    elif cmd == 'combo':
        keys = request['keys'].split('+')
        for name in keys:
            _key(name, True)
        for name in reversed(keys):
            _key(name, False)
    elif cmd in ('button', 'key'):
        action = request.get('state', 'click')
        for down in {'click': (True, False), 'tap': (True, False),
                     'press': (True,), 'release': (False,)}[action]:
            if cmd == 'key':
                _key(request['key'], down)
            else:
                _notify('PointerButton', '(ib)', {'left': 272, 'right': 273, 'middle': 274}[request['button']], down)
    else:
        raise ValueError(request)
    time.sleep(POINTER_SETTLE_SECS if cmd in ('move', 'button') else .05)


def _node(session, stream, start):
    loop = GLib.MainLoop()
    nodes = []
    def added(*args):
        nodes.extend(args[5].unpack())
        loop.quit()
    bus = _bus()
    subscription = bus.signal_subscribe(CAST, CAST+'.Stream', 'PipeWireStreamAdded',
                                        stream, None, 0, added)
    timer = GLib.timeout_add_seconds(STREAM_TIMEOUT_SECS, loop.quit)
    try:
        start()
        loop.run()
        if not nodes:
            raise TimeoutError(f'No PipeWire stream for {session}')
        GLib.source_remove(timer)
        return nodes[0]
    finally:
        bus.signal_unsubscribe(subscription)


def screenshot(path):
    session, = _call(CAST, '/org/gnome/Mutter/ScreenCast', CAST, 'CreateSession', '(a{sv})', ({},))
    try:
        stream, = _call(CAST, session, CAST+'.Session', 'RecordMonitor', '(sa{sv})', ('Meta-0', {}))
        node = _node(session, stream, lambda: _call(CAST, session, CAST+'.Session', 'Start'))
        subprocess.run(['gst-launch-1.0', '-q', 'pipewiresrc', f'path={node}', 'num-buffers=1',
                        '!', 'videoconvert', '!', 'pngenc', '!', 'filesink', f'location={path}'],
                       check=True, timeout=ENCODE_TIMEOUT_SECS)
    finally:
        _call(CAST, session, CAST+'.Session', 'Stop')


def mode(size):
    w, h = map(int, size.split('x'))
    _input.cache_clear()
    control('ResizeVirtual', '(uu)', (w, h))


def scale(value):
    control('TestState')
    service = 'org.gnome.Mutter.DisplayConfig'
    path = '/org/gnome/Mutter/DisplayConfig'
    serial, monitors, logical, _ = _call(service, path, service, 'GetCurrentState')
    assert len(monitors) == len(logical) == 1
    spec, modes, _ = monitors[0]
    current = next(m for m in modes if m[-1].get('is-current'))
    assert value in current[5]
    layout = [(0, 0, value, logical[0][3], True, [(spec[0], current[0], {})])]
    _call(service, path, service, 'ApplyMonitorsConfig',
          '(uua(iiduba(ssa{sv}))a{sv})', (serial, 1, layout, {}))


def driver(args):
    command, *args = args
    if command == 'keyboard':
        control('TestState')
        print('ready', flush=True)
        for line in sys.stdin:
            op, key, *pressed = line.split()
            if op == 'mod':
                _key(key, pressed == ['1'])
            elif op == 'key':
                headless_key(key)
            else:
                raise ValueError(op)
            print('ok', flush=True)
    elif command == 'pointer':
        x, y, end_x, end_y, width, height = map(int, args[:6])
        action = args[6] if len(args) > 6 else 'left'
        def move(x, y):
            _request(dict(cmd='move', x=x, y=y))
        move(x, y)
        if action == 'hover':
            time.sleep(30)
            return
        _request(dict(cmd='button', button=action))
        if (x, y) != (end_x, end_y):
            _request(dict(cmd='button', button='left', state='press'))
            for step in range(1, 11):
                move(x+(end_x-x)*step/10, y+(end_y-y)*step/10)
                time.sleep(.04)
            _request(dict(cmd='button', button='left', state='release'))
    elif command == 'screenshot':
        screenshot(args[0])
    elif command == 'windows':
        print(json.dumps({'windows': windows()}))
    else:
        window(command, app_id=args[0])


if __name__ == '__main__':
    driver(sys.argv[1:])
