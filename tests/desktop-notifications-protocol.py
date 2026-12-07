#!/usr/bin/env python3
"""Exercise a single real native notification client and the integrated owner."""
from gi.repository import Gio, GLib

dbus = Gio.bus_get_sync(Gio.BusType.SESSION, None)


def owner(name):
    return dbus.call_sync(
        'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
        'GetConnectionUnixProcessID', GLib.Variant('(s)', (name,)), None,
        Gio.DBusCallFlags.NO_AUTO_START, 3000, None).unpack()[0]


def call(method, params=None):
    return dbus.call_sync(
        'org.freedesktop.Notifications', '/org/freedesktop/Notifications',
        'org.freedesktop.Notifications', method, params, None,
        Gio.DBusCallFlags.NO_AUTO_START, 3000, None).unpack()


assert owner('org.uflinux.Desktop') == owner('org.uflinux.Settings1') == owner('org.freedesktop.Notifications')
assert call('GetServerInformation')[0] == 'UFLinux Desktop'
assert {'actions', 'body'} <= set(call('GetCapabilities')[0])
closed = []
dbus.signal_subscribe(
    'org.freedesktop.Notifications', 'org.freedesktop.Notifications', 'NotificationClosed',
    '/org/freedesktop/Notifications', None, Gio.DBusSignalFlags.NONE,
    lambda _c, _s, _p, _i, _n, value: closed.append(value.unpack()))


def notify(replacement, title, duration):
    return call('Notify', GLib.Variant(
        '(susssasa{sv}i)', ('UFLinux Tests', replacement, '', title, 'Body',
                            ['default', 'Open'], {'value': GLib.Variant('i', 50)}, duration)))[0]


def wait_for_closed(event):
    loop = GLib.MainLoop()
    def check():
        if event in closed:
            loop.quit()
            return GLib.SOURCE_REMOVE
        return GLib.SOURCE_CONTINUE
    polling = GLib.timeout_add(10, check)
    deadline = GLib.timeout_add(3000, lambda: (loop.quit(), GLib.SOURCE_REMOVE)[1])
    loop.run()
    if event not in closed:
        GLib.source_remove(polling)
        raise AssertionError(f'Expected {event}, got {closed}')
    GLib.source_remove(deadline)


first = notify(0, 'First', 0)
assert first and notify(first, 'Replacement', 0) == first
call('CloseNotification', GLib.Variant('(u)', (first,)))
wait_for_closed((first, 3))
expiring = notify(0, 'Automatically expires', 50)
assert expiring != first
wait_for_closed((expiring, 1))
print('Combined process ownership, replacement, close and expiry passed')
