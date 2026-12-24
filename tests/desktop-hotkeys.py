#!/usr/bin/env python3
"""Send real key events to Mutter and observe the desktop and audio effects."""
from contextlib import ExitStack
import json
from compositor_control import (
    _request, headless_key, headless_keycode, local_key, output as hotplug_output,
    primary_size, reset_input, window as compositor_window,
)
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time

import gi
import pyatspi
gi.require_version('Gdk', '4.0')
gi.require_version('Gtk', '4.0')
from gi.repository import Gdk, Gio, GLib, Gtk


def command(*args, **kwargs):
    return subprocess.check_output(args, text=True, timeout=30, **kwargs).strip()


def key(name, *modifiers):
    headless_key('+'.join((*modifiers, name)))


def wait(predicate, message, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        if result := predicate():
            return result
        time.sleep(.025)
    raise AssertionError(message)


def mute_state():
    return (
        command('pactl', 'get-sink-mute', sink).endswith('yes'),
        command('pactl', 'get-source-mute', source).endswith('yes'),
    )


def osd_windows():
    return [window for app in pyatspi.Registry.getDesktop(0) if app.name == 'uflinux-desktop'
            for window in app if window and window.name == 'On-screen display']


def osd_with(*labels):
    windows = osd_windows()
    assert len(windows) <= 1, 'Multiple OSD windows are open'
    if not windows:
        return None
    names = set()
    queue = list(windows)
    while queue:
        node = queue.pop()
        try:
            if node.getState().contains(pyatspi.STATE_SHOWING):
                names.add(node.name)
                queue.extend(child for child in node if child)
        except (GLib.Error, RuntimeError):
            return None
    return windows[0] if names.issuperset(labels) else None


def volume_osd():
    # Mutter's headless seat gains each device on its first input event.
    # Give GTK time to bind both devices before measuring focus and clicks.
    key('Shift_L')
    _request({'cmd': 'move', 'x': 100, 'y': 100})
    reference = Gtk.Window(title='OSD focus and pointer probe')
    button = Gtk.Button(label='Pointer probe')
    clicks = []
    button.connect('clicked', lambda *_: clicks.append(True))
    reference.set_child(button)
    reference.maximize()
    reference.present()
    try:
        wait(reference.is_active, 'OSD reference window did not take focus')
        wait(reference.is_maximized, 'OSD reference window did not maximize')
        command('pactl', 'set-sink-volume', sink, '50%')
        assert not osd_windows(), 'An external volume change opened the OSD'

        key('XF86AudioRaiseVolume')
        window = wait(lambda: osd_with('Volume', '55%'), 'Missing applied 55% volume')
        width, height = primary_size()
        _request({'cmd': 'move', 'x': width // 2, 'y': height - 65})
        _request({'cmd': 'button', 'button': 'left'})
        wait(lambda: clicks, 'The OSD intercepted a click on the window behind it')

        key('XF86AudioRaiseVolume')
        key('XF86AudioRaiseVolume')
        updated = wait(lambda: osd_with('Volume', '65%'), 'OSD lost rapid volume steps')
        assert updated == window, 'Rapid volume steps replaced the OSD window'
        assert reference.is_active(), 'The OSD took keyboard focus'
        wait(lambda: not osd_windows(), 'Volume OSD did not dismiss')

        command('uflinux-settingsctl', 'volume', '-5')
        assert not osd_windows(), 'A quiet CLI adjustment opened the OSD'
        rejected = subprocess.run(['uflinux-settingsctl', 'volume', '101', '--osd'],
                                  capture_output=True, timeout=10)
        assert rejected.returncode and not osd_windows(), 'A failed change opened the OSD'
    finally:
        reference.destroy()


def osd_output_removal():
    hotplug_output(True)
    connected = True
    try:
        def find_output():
            return next((output for output in _request({'cmd':'state'})['outputs']
                if output['name'] == 'Meta-1'), None)

        output = wait(find_output, 'OSD test output was not added')
        _request({'cmd': 'move', 'x': output['x'] + 100, 'y': output['y'] + 100})
        wait(lambda: find_output()['focused'], 'Pointer did not reach the OSD test output')
        key('XF86AudioRaiseVolume')
        wait(lambda: osd_with('Volume', '65%'), 'OSD did not open on the test output')
        hotplug_output(False)
        connected = False
        wait(lambda: not osd_windows(), 'Output removal left an OSD open', timeout=1)
        key('XF86AudioLowerVolume')
        wait(lambda: osd_with('Volume', '60%'), 'OSD did not recover after output removal')
        wait(lambda: not osd_windows(), 'Recovered OSD did not dismiss')
    finally:
        if connected:
            hotplug_output(False)


def audio_hotkeys(cleanup):
    # Separate virtual devices make it possible to spot a toggle on the wrong side.
    server_before = json.loads(command('pactl', '-f', 'json', 'info'))
    output_module = command('pactl', 'load-module', 'module-null-sink', f'sink_name={sink}')
    cleanup.callback(command, 'pactl', 'unload-module', output_module)
    # The smoke session supplies a microphone backed by a separate sink.
    for kind, name in (('sink', sink), ('source', source)):
        previous = server_before.get(f'default_{kind}_name')
        devices = command('pactl', 'list', 'short', kind + 's').splitlines()
        if previous != name and any(line.split('\t')[1] == previous for line in devices):
            cleanup.callback(command, 'pactl', f'set-default-{kind}', previous)
        command('pactl', f'set-default-{kind}', name)
        wait(lambda: command('pactl', f'get-default-{kind}') == name,
             f'Test {kind} did not become the default')
        command('pactl', f'set-{kind}-mute', name, '0')

    # pactl uses a fresh connection for each request. Wait for the resident
    # Settings client to see both new defaults and their device records too.
    def defaults_ready():
        audio = json.loads(command('uflinux-settingsctl', 'status'))['audio']
        return all(audio['default_' + kind] == name and
                   any(d['name'] == name and not d['muted'] for d in audio[kind + 's'])
                   for kind, name in (('output', sink), ('input', source)))

    wait(defaults_ready, 'Settings did not observe the test speaker and microphone')
    volume_osd()
    osd_output_removal()
    for symbol, muted, muted_text, restored_text in (
        ('XF86AudioMute', (True, False), ('Sound muted', '60%'), ('Volume', '60%')),
        ('XF86AudioMicMute', (False, True), ('Microphone', 'Off'), ('Microphone', 'On')),
    ):
        wait(lambda: not osd_windows(), 'Previous OSD did not dismiss')
        _request(dict(cmd='key', key=symbol, state='press'))
        try:
            time.sleep(.9)
            assert mute_state() == (False, False), f'{symbol} fired while held'
            assert not osd_windows(), f'{symbol} showed the OSD while held'
        finally:
            _request(dict(cmd='key', key=symbol, state='release'))
        wait(lambda: mute_state() == muted, f'{symbol} did not toggle its device once')
        wait(lambda: osd_with(*muted_text), f'{symbol} did not show the muted state')
        key(symbol)
        wait(lambda: mute_state() == (False, False), f'{symbol} did not toggle back')
        wait(lambda: osd_with(*restored_text), f'{symbol} did not show the restored state')

    # The old request payload still targets the speaker. Overlapping requests
    # must each read the state left behind by the previous request.
    def overlapping(*args):
        with ExitStack() as children:
            processes = [children.enter_context(subprocess.Popen(
                ['uflinux-settingsctl', *args], stdin=subprocess.PIPE)) for _ in range(2)]
            for process in processes:
                if args == ('request',):
                    process.stdin.write(b'{"action":"toggle-mute"}')
                process.stdin.close()
            for process in processes:
                assert process.wait(timeout=25) == 0

    overlapping('request')
    assert mute_state() == (False, False), 'Two rapid speaker toggles collapsed into one'
    overlapping('mic-mute')
    assert mute_state() == (False, False), 'Two rapid microphone toggles collapsed into one'
    command('pactl', 'set-sink-volume', sink, '50%')
    overlapping('volume', '5')
    assert '60%' in command('pactl', 'get-sink-volume', sink), 'Rapid volume steps were lost'

    # Match the UFLinux lock wrapper's marker while using swaylock's test handshake.
    key('XF86AudioRaiseVolume')
    wait(lambda: osd_with('Volume', '65%'), 'Volume OSD did not open before locking')
    marker = Path(os.environ['XDG_RUNTIME_DIR']) / 'uflinux-locked'
    marker.mkdir()
    cleanup.callback(marker.rmdir)
    wait(lambda: not osd_windows(), 'The OSD did not close when locking', timeout=1)
    read_fd, write_fd = os.pipe()
    with os.fdopen(read_fd, 'rb', buffering=0) as ready:
        try:
            locker = subprocess.Popen(['swaylock', '--ready-fd', str(write_fd)],
                                      pass_fds=(write_fd,))
        finally:
            os.close(write_fd)
        try:
            assert select.select([ready], [], [], 15)[0] and ready.read(1) == b'\n', 'Lock failed'
            # Locking revokes remote input. Feed these keys through the
            # headless compositor's local test keyboard.
            local_key('XF86AudioMicMute')
            local_key('XF86Search')
            local_key('XF86AudioMute')
            wait(lambda: mute_state() == (True, False), 'Locked speaker mute or mic policy failed')
            local_key('XF86AudioLowerVolume')
            wait(lambda: '60%' in command('pactl', 'get-sink-volume', sink),
                 'Speaker volume did not change under the lock')
            assert desktop_popup() is None, 'Start opened while locked'
            assert not osd_windows(), 'An OSD opened while locked'
            assert mute_state() == (True, False), 'Microphone toggled while locked'
        finally:
            if locker.poll() is None:
                locker.send_signal(signal.SIGUSR1)
                assert locker.wait(timeout=10) == 0
            # The next hotkey needs a new remote session after unlocking.
            reset_input()


def media_hotkeys():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    name = 'org.mpris.MediaPlayer2.UFLinuxHotkeyTest'
    interface = 'org.mpris.MediaPlayer2.Player'
    keys = {'XF86AudioPlay': 'PlayPause', 'XF86AudioPause': 'Pause',
            'XF86AudioPrev': 'Previous', 'XF86AudioNext': 'Next', 'XF86AudioStop': 'Stop'}
    properties = ('CanControl', 'CanPlay', 'CanPause', 'CanGoNext', 'CanGoPrevious', 'CanSeek')
    methods = ''.join(f'<method name="{method}"/>' for method in keys.values())
    declarations = ''.join(f'<property name="{prop}" type="b" access="read"/>' for prop in properties)
    node = Gio.DBusNodeInfo.new_for_xml(
        f'<node><interface name="{interface}">{methods}{declarations}'
        '<property name="PlaybackStatus" type="s" access="read"/></interface></node>'
    )
    received = []

    def invoke(_connection, _sender, _path, _interface, method, _args, reply):
        received.append(method)
        reply.return_value(None)

    def read_property(_connection, _sender, _path, _interface, prop):
        return GLib.Variant('s', 'Playing') if prop == 'PlaybackStatus' else GLib.Variant('b', True)

    handler = bus.register_object('/org/mpris/MediaPlayer2', node.interfaces[0], invoke,
                                  read_property, None)
    owner = Gio.bus_own_name_on_connection(bus, name, Gio.BusNameOwnerFlags.NONE, None, None)
    try:
        wait(lambda: name.removeprefix('org.mpris.MediaPlayer2.') in
             command('playerctl', '--list-all').splitlines(), 'MPRIS fixture did not register')
        for symbol, method in keys.items():
            if symbol == 'XF86AudioPause':
                # XKB also puts Pause on Shift+Play. Exercise the dedicated key.
                headless_keycode(201)  # KEY_PAUSECD
            else:
                key(symbol)
            wait(lambda: received, f'Media key {symbol} did not reach the player')
            assert received == [method], received
            received.clear()
    finally:
        Gio.bus_unown_name(owner)
        bus.unregister_object(handler)


def desktop_popup():
    return json.loads(command('uflinux-desktop', '--status'))['popup']


def unavailable_brightness_osd():
    state = json.loads(command('uflinux-settingsctl', 'status', '--cached'))
    if state['displays']['brightness']:
        return
    request = subprocess.run(['uflinux-settingsctl', 'brightness', '5', '--osd'],
                             capture_output=True, timeout=10)
    assert request.returncode and not osd_windows(), 'Unavailable brightness opened the OSD'


def search_text(expected):
    queue = [app for app in pyatspi.Registry.getDesktop(0) if app.name == 'uflinux-desktop']
    while queue:
        item = queue.pop()
        try:
            if (item.getRoleName() in ('text', 'entry')
                    and item.getState().contains(pyatspi.STATE_FOCUSED)
                    and item.queryText().getText(0, -1) == expected
                    and item.getState().contains(pyatspi.STATE_SHOWING)):
                return True
        except (GLib.Error, NotImplementedError, RuntimeError):
            continue
        try:
            queue.extend(child for child in item if child)
        except (GLib.Error, RuntimeError):
            pass
    return False


def move_between_outputs(window):
    display = Gdk.Display.get_default()
    monitors = display.get_monitors()

    def output():
        return display.get_monitor_at_surface(window.get_surface()).get_connector()

    first = output()
    hotplug_output(True)
    try:
        wait(lambda: monitors.get_n_items() == 2, 'The second monitor was not added')
        key('Right', 'logo', 'shift')
        wait(lambda: output() == 'Meta-1', 'Super+Shift+Right did not move the window')
        key('Left', 'logo', 'shift')
        wait(lambda: output() == first, 'Super+Shift+Left did not move the window back')
    finally:
        hotplug_output(False)
        wait(lambda: monitors.get_n_items() == 1, 'The second monitor was not removed')


def desktop_hotkeys():
    primary = Gtk.Window(title='UFLinux hotkey window')
    secondary = Gtk.Window(title='UFLinux reference window')
    for window in (primary, secondary):
        window.set_default_size(360, 240)
    secondary.present()
    wait(secondary.is_active, 'Reference window did not take focus')
    primary.present()
    wait(primary.is_active, 'Hotkey window did not take focus')
    width = primary.get_width()
    try:
        key('Left', 'logo')
        wait(lambda: primary.get_width() != width and primary.get_height() > 240,
             'Super+Left did not snap the window')
        key('Down', 'logo')
        wait(lambda: primary.get_width() == width, 'Super+Down did not restore the snapped window')
        key('Up', 'logo')
        wait(primary.is_maximized, 'Super+Up did not maximize')
        key('Down', 'logo')
        wait(lambda: not primary.is_maximized() and primary.get_width() == width,
             'Super+Down did not restore the maximized window')
        move_between_outputs(primary)
        def desktops():
            return _request({'cmd':'state'})['workspaces']

        def overview():
            return _request({'cmd': 'state'})['overview']['open']

        wait(lambda: len(desktops()) == 1, 'Expected one desktop by default')
        key('Tab', 'logo')
        wait(overview, 'Super+Tab did not open Overview')
        key('Escape')
        wait(lambda: not overview(), 'Overview did not close')
        key('d', 'logo')
        wait(lambda: not primary.is_active() and not secondary.is_active(),
             'Show desktop did not minimize both windows')
        key('d', 'logo')
        wait(primary.is_active, 'Show desktop did not restore focus')
        appearance = json.loads(command('uflinux-settingsctl', 'status', '--cached'))['appearance']
        assert not appearance['desktop']['dynamic']

        def set_dynamic(enabled):
            appearance['desktop']['dynamic'] = enabled
            subprocess.run(['uflinux-settingsctl', 'request'], text=True, timeout=10,
                           input=json.dumps({'action': 'set-appearance', 'appearance': appearance}),
                           check=True)

        try:
            set_dynamic(True)
            wait(lambda: len(desktops()) == 2 and not desktops()[-1]['windows'],
                 'Dynamic mode did not create an empty desktop')
            key('Right', 'logo', 'ctrl', 'shift')
            wait(lambda: len(desktops()) == 3 and not desktops()[-1]['windows'],
                 'Moving a window did not append an empty desktop')
            key('Left', 'logo', 'ctrl')
            wait(secondary.is_active, 'Switching left did not return to the first workspace')
            # Target the window on the other workspace by its stable Mutter ID.
            compositor_window('focus', title=primary.get_title())
            wait(primary.is_active, 'Activation did not follow the window to workspace two')
            key('Left', 'logo', 'ctrl', 'shift')
            wait(lambda: len(desktops()) == 2, 'The vacated desktop was not retired')
        finally:
            set_dynamic(False)
        wait(lambda: len(desktops()) == 1, 'Single desktop mode did not return')
        key('m', 'logo')
        wait(secondary.is_active, 'Moving the window back and minimizing it did not restore focus')
        for symbol, modifiers in (('s', ('logo',)), ('XF86Search', ())):
            key(symbol, *modifiers)
            wait(lambda: desktop_popup() == 'search', f'{symbol} did not open Search')
            wait(lambda: search_text(''), f'{symbol} did not focus the empty search field')
            for letter in 'hotkey-focus-test':
                headless_key('minus' if letter == '-' else letter)
            wait(lambda: search_text('hotkey-focus-test'), f'{symbol} did not focus the search field')
            command('uflinux-desktop', '--hide')
            wait(lambda: desktop_popup() is None, 'Search did not close')
        personal_override()
    finally:
        primary.destroy()
        secondary.destroy()


def personal_override():
    from compositor_control import control
    previous = json.loads(command('uflinux-settingsctl', 'status', '--cached'))['appearance']
    try:
        control('Bindings', '(a{ss})', ({'overview': '<Control><Alt>o'},))
        key('o', 'ctrl', 'alt')
        wait(lambda: _request({'cmd':'state'})['overview']['open'], 'Remapped overview did not open')
        key('Escape')
    finally:
        control('Bindings', '(a{ss})', (previous['desktop'].get('shortcuts', {}),))


sink = 'uflinux_hotkey_output'
source = 'uflinux_hotkey_input'
with ExitStack() as cleanup:
    try:
        audio_hotkeys(cleanup)
    except Exception:
        # Capture state before ExitStack unloads the virtual devices.
        for args in (('info',), ('list', 'short', 'sinks'), ('list', 'short', 'sources')):
            subprocess.run(['pactl', *args], timeout=5)
        raise
media_hotkeys()
unavailable_brightness_osd()
desktop_hotkeys()
print('Audio hotkeys and OSD, lock policy, media playback, window shortcuts, Start and personal overrides passed')
