#!/usr/bin/env python3
"""Use the real ScreenCast frontend, GTK consent dialog and Mutter PipeWire stream."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from uuid import uuid4

import gi

gi.require_version('Atspi', '2.0')
from gi.repository import Atspi, Gio, GLib

FRONTEND = 'org.freedesktop.portal.Desktop'
BACKEND = 'org.freedesktop.impl.portal.desktop.uflinux'
PATH = '/org/freedesktop/portal/desktop'
CAST = 'org.freedesktop.portal.ScreenCast'
SESSION = 'org.freedesktop.portal.Session'
REQUEST = 'org.freedesktop.portal.Request'
VARIANT = GLib.Variant
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
context = GLib.MainContext.default()
Atspi.init()


def wait_for(predicate, description):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        while context.pending():
            context.iteration(False)
        if result := predicate():
            return result
        time.sleep(0.05)
    raise AssertionError(f'Timed out waiting for {description}')


def call(method, signature=None, values=(), *, service=FRONTEND, path=PATH, interface=CAST,
         connection=bus):
    return connection.call_sync(service, path, interface, method,
                                VARIANT(signature, values) if signature else None, None,
                                Gio.DBusCallFlags.NONE, 15000, None).unpack()


def request(method, prefix=(), options=None, interact=None, connection=bus):
    token = f'uflinux_{uuid4().hex}'
    sender = connection.get_unique_name()[1:].replace('.', '_')
    path = f'{PATH}/request/{sender}/{token}'
    reply = []

    def received(_bus, _name, _path, _interface, _member, parameters):
        reply.append(parameters.unpack())

    subscription = connection.signal_subscribe(
        FRONTEND, REQUEST, 'Response', path, None, Gio.DBusSignalFlags.NONE, received)
    try:
        types = {'CreateSession': '', 'SelectSources': 'o', 'Start': 'os'}
        options = dict(options or {}, handle_token=VARIANT('s', token))
        assert call(method, f'({types[method]}a{{sv}})', (*prefix, options), connection=connection) == (path,)
        if interact:
            interact()
        return wait_for(lambda: reply, f'{method} response')[0]
    finally:
        connection.signal_unsubscribe(subscription)


def find(node, match, depth=0):
    if match(node):
        return node
    if depth < 16:
        for index in range(node.get_child_count()):
            child = node.get_child_at_index(index)
            if child and (found := find(child, match, depth + 1)):
                return found
    return None


def dialog():
    return find(Atspi.get_desktop(0), lambda node: node.get_name() == 'Share Your Screen'
                and node.get_role() == Atspi.Role.FRAME)


def click(frame, match, roles):
    widget = find(frame, lambda node: node.get_role() in roles and match(node.get_name()))
    assert widget, 'ScreenCast control was missing'
    wait_for(lambda: widget.get_state_set().contains(Atspi.StateType.SENSITIVE), 'enabled ScreenCast control')
    assert widget.do_action(0), 'ScreenCast control could not be activated'
    return widget


def toggle(frame, match, roles):
    widget = click(frame, match, roles)
    wait_for(lambda: (widget.get_state_set().contains(Atspi.StateType.CHECKED)
                     or widget.get_state_set().contains(Atspi.StateType.PRESSED)), 'selected sharing option')


def choose(*sources, remember=False):
    frame = wait_for(dialog, 'native sharing dialog')
    roles = (Atspi.Role.TOGGLE_BUTTON, Atspi.Role.PUSH_BUTTON)
    for source in sources:
        toggle(frame, lambda name: source in name, roles)
    if remember:
        toggle(frame, lambda name: name == 'Remember this selection', roles)
    click(frame, lambda name: name == 'Share', (Atspi.Role.PUSH_BUTTON,))


def cancel():
    click(wait_for(dialog, 'native sharing dialog'),
          lambda name: name == 'Cancel', (Atspi.Role.PUSH_BUTTON,))


def select(types, persist=0, restore=None, connection=bus):
    code, results = request('CreateSession', options={
        'session_handle_token': VARIANT('s', f'session_{uuid4().hex}'),
    }, connection=connection)
    assert code == 0, results
    path = results['session_handle']
    options = {
        'types': VARIANT('u', types), 'multiple': VARIANT('b', types == 3),
        'cursor_mode': VARIANT('u', 4), 'persist_mode': VARIANT('u', persist),
    }
    if restore:
        options['restore_token'] = VARIANT('s', restore)
    assert request('SelectSources', (path,), options, connection=connection)[0] == 0
    return path


def read_frame(session, node):
    handles, descriptors = bus.call_with_unix_fd_list_sync(
        FRONTEND, PATH, CAST, 'OpenPipeWireRemote', VARIANT('(oa{sv})', (session, {})),
        GLib.VariantType.new('(h)'), Gio.DBusCallFlags.NONE, 15000, None, None)
    fd = descriptors.get(handles.unpack()[0])
    try:
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'frame.raw'
            subprocess.run(
                ['gst-launch-1.0', '-q', 'pipewiresrc', f'fd={fd}', f'path={node}', 'num-buffers=1',
                 '!', 'video/x-raw', '!', 'filesink', f'location={output}'],
                timeout=20, check=True, pass_fds=(fd,))
            assert output.stat().st_size > 0, 'PipeWire returned no frame'
    finally:
        os.close(fd)


def node_gone(node):
    result = subprocess.run(['pw-dump'], timeout=5, capture_output=True, text=True, check=True)
    return not any(obj.get('id') == node for obj in json.loads(result.stdout))


def close(path, nodes):
    call('Close', path=path, interface=SESSION)
    for node in nodes:
        wait_for(lambda: node_gone(node), f'PipeWire node {node} removal')


for name, expected in [('version', 5), ('AvailableSourceTypes', 7), ('AvailableCursorModes', 7)]:
    assert call('Get', '(ss)', (CAST, name), interface='org.freedesktop.DBus.Properties') == (expected,)

# A same-user session bus client still has to go through the public frontend.
try:
    call('CreateSession', '(oosa{sv})', (PATH, PATH, 'org.uflinux.Test', {}), service=BACKEND,
         interface='org.freedesktop.impl.portal.ScreenCast')
except GLib.Error as error:
    assert Gio.DBusError.get_remote_error(error) == 'org.freedesktop.DBus.Error.AccessDenied', error
else:
    raise AssertionError('The backend accepted a session directly from an app')

path = select(1)
assert request('Start', (path, ''), interact=cancel)[0] == 1
wait_for(lambda: not dialog(), 'denied sharing dialog to close')

path = select(3, persist=1)
code, result = request('Start', (path, ''), interact=lambda: choose('Meta-0', 'UFLinux-Smoke', remember=True))
assert code == 0, result
streams = result['streams']
assert {props['source_type'] for _, props in streams} == {1, 2}, streams
for node, _ in streams:
    read_frame(path, node)
close(path, [node for node, _ in streams])
token = result['restore_token']

path = select(3, persist=1, restore=token)
code, result = request('Start', (path, ''))
assert code == 0 and {props['source_type'] for _, props in result['streams']} == {1, 2}, result
close(path, [node for node, _ in result['streams']])

path = select(4)
code, result = request('Start', (path, ''), interact=lambda: choose('New Virtual Display'))
assert code == 0 and len(result['streams']) == 1, result
node, properties = result['streams'][0]
assert properties['source_type'] == 4, properties
read_frame(path, node)
close(path, [node])

connection = Gio.DBusConnection.new_for_address_sync(
    os.environ['DBUS_SESSION_BUS_ADDRESS'],
    Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
    None, None)
try:
    path = select(1, connection=connection)
    code, result = request('Start', (path, ''), interact=lambda: choose('Meta-0'), connection=connection)
    assert code == 0, result
finally:
    connection.close_sync(None)
node = result['streams'][0][0]
wait_for(lambda: node_gone(node), 'PipeWire node removal after client disconnect')

path = select(1)
code, result = request('Start', (path, ''), interact=lambda: choose('Meta-0'))
assert code == 0 and len(result['streams']) == 1 and 'restore_token' not in result, result
node = result['streams'][0][0]
closed = []
subscription = bus.signal_subscribe(
    FRONTEND, SESSION, 'Closed', path, None, Gio.DBusSignalFlags.NONE, lambda *_: closed.append(True))
try:
    locker = subprocess.Popen(['uflinux-lockscreen', '--lock'])
    try:
        wait_for(lambda: closed, 'portal session closure when the compositor locks')
        wait_for(lambda: node_gone(node), 'locked session PipeWire node removal')
    finally:
        locker.terminate()
        locker.wait(timeout=5)
finally:
    bus.signal_unsubscribe(subscription)

print('Native ScreenCast capabilities, consent, monitor, window and virtual frames, restore, Close, disconnect and lock passed')
