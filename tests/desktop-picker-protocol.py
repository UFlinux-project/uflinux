#!/usr/bin/env python3
"""Exercise Files through the real xdg-desktop-portal frontend on headless labwc."""
import os
from pathlib import Path
import time
import tempfile
from uuid import uuid4

import gi

gi.require_version('Atspi', '2.0')
from gi.repository import Atspi, Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
FRONTEND = 'org.freedesktop.portal.Desktop'
PORTAL = '/org/freedesktop/portal/desktop'
PICKER = 'org.uflinux.Files.Picker1'
FILES = 'org.uflinux.Files'


def call(destination, path, interface, method, parameters=None, flags=Gio.DBusCallFlags.NONE):
    return bus.call_sync(destination, path, interface, method, parameters, None, flags, 8000, None)


def pid(name):
    return call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
                'GetConnectionUnixProcessID', GLib.Variant('(s)', (name,))).unpack()[0]


def response_for(method, options, interact):
    token = f'uflinux_{uuid4().hex}'
    options = dict(options, handle_token=GLib.Variant('s', token))
    sender = bus.get_unique_name()[1:].replace('.', '_')
    path = f'/org/freedesktop/portal/desktop/request/{sender}/{token}'
    result = []
    errors = []
    loop = GLib.MainLoop()

    def received(_connection, _sender, _path, _interface, _member, parameters):
        result.append(parameters.unpack())
        loop.quit()

    subscription = bus.signal_subscribe(
        FRONTEND, 'org.freedesktop.portal.Request', 'Response', path, None,
        Gio.DBusSignalFlags.NONE, received)
    try:
        actual = call(FRONTEND, PORTAL, 'org.freedesktop.portal.FileChooser', method,
                      GLib.Variant('(ssa{sv})', ('', 'UFLinux Files Test', options))).unpack()[0]
        assert actual == path, (actual, path)

        def activate():
            try:
                interact(path)
            except Exception as error:
                errors.append(error)
                loop.quit()
            return GLib.SOURCE_REMOVE

        interaction = GLib.timeout_add(1200, activate)
        timer = GLib.timeout_add(10000, lambda: (loop.quit(), GLib.SOURCE_REMOVE)[1])
        loop.run()
        context = GLib.MainContext.default()
        for source in (interaction, timer):
            if context.find_source_by_id(source):
                GLib.source_remove(source)
    finally:
        bus.signal_unsubscribe(subscription)
    if errors:
        raise errors[0]
    assert result, f'{method} did not return a response'
    return result[0]


check = []


def find(node, name, role, depth=0):
    if node.get_role() == role and node.get_name() == name:
        return node
    if depth < 16:
        for index in range(min(node.get_child_count(), 40)):
            child = node.get_child_at_index(index)
            if child:
                result = find(child, name, role, depth + 1)
                if result:
                    return result
    return None


def click(label):
    Atspi.init()
    root = Atspi.get_desktop(0)
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        dialog = find(root, 'UFLinux Files Test', Atspi.Role.FRAME)
        button = dialog and find(dialog, label, Atspi.Role.PUSH_BUTTON)
        if button and button.do_action(0):
            return
        time.sleep(0.1)
    raise AssertionError(f'Could not activate {label} in the Files picker')


def dismiss(_path):
    click('Cancel')


def accept(_path):
    assert pid(FILES) == check[0], 'A warm picker should reuse the Files process'
    click('Save')


def nul_path(path):
    return GLib.Variant('ay', list(os.fsencode(path)) + [0])


with tempfile.TemporaryDirectory(prefix='uflinux-picker-') as scratch:
    folder = Path(scratch)
    params = {'current_folder': nul_path(folder)}
    assert response_for('OpenFile', params, dismiss)[0] == 1
    assert pid('org.uflinux.Desktop') == pid('org.freedesktop.impl.portal.desktop.uflinux')
    for attempt in range(20):
        try:
            call(FILES, '/org/uflinux/Files', 'org.freedesktop.Application', 'Activate',
                 GLib.Variant('(a{sv})', ({},)))
            break
        except GLib.Error as error:
            if attempt == 19 or Gio.DBusError.get_remote_error(error) not in (
                'org.freedesktop.DBus.Error.UnknownMethod',
                'org.freedesktop.DBus.Error.NameHasNoOwner',
            ):
                raise
            time.sleep(0.1)
    check.append(pid(FILES))
    response, results = response_for('SaveFile', dict(params, current_name=GLib.Variant('s', 'report.txt')), accept)
    assert response == 0, (response, results)
    assert results['uris'] == [(folder / 'report.txt').as_uri()], results
    assert not (folder / 'report.txt').exists(), 'The picker leaves file creation to the caller'
print('Portal owner, Files activation and reuse, cancel and Save File passed')
