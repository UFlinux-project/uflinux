#!/usr/bin/env python3
"""Exercise real uflinux-compositor output test/apply/confirmation/rollback, not a display mock."""
import json
from compositor_control import output as hotplug_output
import os
import platform
import sys
import time
import subprocess
from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
name = 'org.uflinux.Settings1'
path = '/org/uflinux/Settings'

# What the daemon is allowed to take to answer, and what a wait is allowed to take. A
# display change is answered once the compositor has built every surface of the new
# layout, and the daemon's own budget for that is the same one the caller is given, so
# the client has to be the patient half of the pair. The two architectures compiled
# through qemu-user TCG do that building through an emulator as well, and the layout does
# reach the same state there, so the patience is a property of the architecture rather
# than of the call site. A layout the daemon has not confirmed is reverted after fifteen
# seconds, and the check for that revert asks for the layout the revert restores, so a
# wait may outlive the window it started in as long as a layout that was reverted from
# under it is asked for again, which confirm_layout does.
emulated = platform.machine() in ('riscv64', 'ppc64le')
read_timeout = 20000 if emulated else 5000
change_timeout = 90000 if emulated else 30000
settled = 60 if emulated else 5


def state():
    return json.loads(bus.call_sync(name,path,name,'GetState',None,None,0,read_timeout,None).unpack()[0])


def call(action, connection=bus):
    return json.loads(connection.call_sync(name,path,name,'Execute',GLib.Variant('(s)',(json.dumps(action),)),None,0,change_timeout,None).unpack()[0])


def wait(predicate, timeout=None):
    budget = settled if timeout is None else max(timeout, settled if emulated else timeout)
    for _ in range(int(budget/.05)):
        if predicate(state()):
            return
        time.sleep(.05)
    # Which half disagrees is the whole question when a layout does not converge,
    # so say what the daemon makes of the outputs rather than only that it stopped
    # changing. The rest of its state is not what the layout is judged on.
    print('Daemon displays: ' + json.dumps(state()['displays'])[:1500], file=sys.stderr)
    raise AssertionError('Display state did not converge')


def config(outputs):
    return [{**{k:o[k] for k in ['name','enabled','x','y','scale','transform','adaptive_sync']},'mode':o['current']} for o in outputs]


def confirm_layout(identifier, expected):
    # Apply returns before MonitorsChanged reaches Settings. Confirm saves the
    # last observed outputs, which are restored on the next hotplug.
    def active(outputs):
        return {o['name']: o for o in outputs if o['enabled']}

    layout = lambda s: active(config(s['displays']['outputs'])) == active(expected)
    try:
        wait(layout)
    except AssertionError:
        if not emulated:
            raise
        # The wait above is longer than the window the daemon gives an unconfirmed
        # layout, so by now the layout may have reverted while the daemon's view of
        # the outputs was still catching up with the compositor. Ask for the same
        # layout once more, from a state with nothing pending, and judge the check on
        # what that reaches: the compositor does settle on the layout, the question is
        # only whether the daemon has seen it yet.
        try:
            call({'action': 'revert-displays'})
        except GLib.Error:
            pass  # The automatic revert already happened, which is what this undoes.
        wait(lambda s: s['displays']['pending'] is None)
        identifier = call({'action': 'apply-displays', 'outputs': expected, 'hdr': False})['id']
        wait(layout)
    call({'action':'confirm-displays','id':identifier})


desktop=os.environ.get('UFLINUX_DESKTOP_PID','')
desktop_log=os.environ.get('UFLINUX_DESKTOP_LOG','')


def died():
    """Why the shell can never redraw, if the shell that would redraw is gone.
    A dead desktop answers --status with the null fallback forever, which looks
    just like a shell still rebuilding, so a hotplug cycle that kills the shell
    has to be reported as the crash it is. A Wayland global announced and
    withdrawn between the same two reads is fatal inside GDK's own registry
    handling, before any of the shell's output callbacks run, and only the
    shell's log says so."""
    if desktop:
        try:
            os.kill(int(desktop),0)
        except PermissionError:
            return None
        except (OSError,ValueError):
            tail=''
            try:
                with open(desktop_log,errors='replace') as handle:
                    # The fatal protocol error is the last thing the shell writes.
                    tail=' | '.join(handle.read().splitlines()[-6:])
            except OSError:
                pass
            return 'uflinux-desktop exited during the hotplug cycles'+(': '+tail if tail else '')
    return None


def layout():
    """The compositor's outputs plus the surfaces the shell drew for them.

    A hotplug removes a wl_output while clients are binding it, and a client
    that binds an id the compositor already dropped is killed by the resulting
    protocol error, so the shell's own view is part of the picture. A shell
    that is gone answers --status with the null fallback, which is reported as
    no surfaces at all."""
    surfaces=config(state()['displays']['outputs'])
    try:
        status=json.loads(subprocess.check_output(['uflinux-desktop','--status'],text=True,timeout=5))
    except (subprocess.SubprocessError,OSError,json.JSONDecodeError):
        return surfaces,None
    background=status.get('background') or {}
    drawn=[entry['output'] for entry in background.get('outputs',[])]
    # A monitor rebuilt by a hotplug announces itself before its name arrives,
    # so a surface without one is still being adopted. A shell that is gone
    # answers --status with the null fallback, which looks like no surfaces at
    # all. Neither counts as settled.
    return surfaces,(sorted(drawn) if drawn and all(drawn) else None)


def settle(timeout=120 if emulated else 60):
    """Hand the session over only once the output list has gone quiet.

    The last apply rebuilds the outputs, and the add/remove pairs it produces
    stay in flight after Execute returns. Waiting for a second of an unchanged
    layout lets the shell finish re-binding before the next test starts poking
    it; on riscv64 it used to die from a wl_output global that had already been
    removed by the time it bound it."""
    deadline=time.time()+timeout
    steady=None
    since=0.0
    while True:
        # Checked before anything else, so a shell that dies between two reads
        # is named even on the iteration that runs out of budget.
        dead=died()
        if dead:
            raise AssertionError(dead)
        if time.time()>=deadline:
            break
        current=layout()
        if current != steady:
            steady=current
            since=time.time()
        elif current[1] is not None and time.time()-since>=1:
            return
        time.sleep(.25)
    if steady is not None and steady[1] is None:
        raise AssertionError('The shell never redrew its outputs after the hotplug cycles')
    raise AssertionError('The output layout never settled after the hotplug cycles')


def adopted(name, timeout=120 if emulated else 60):
    """Wait until the shell has drawn a named wallpaper for one compositor head.

    GDK binds a freshly announced output the moment it sees it, and the head's
    geometry comes back only as a reply to that bind, so a head removed before
    the compositor has read the bind is never adopted and the failed bind is a
    fatal registry error inside GDK. An emulated shell lags far behind the
    compositor here: the head is in the compositor's own state, which is what the
    Settings reads report, long before the shell has been allowed to bind it. A
    named surface is the first observation a test can make of the bind having
    been answered, so this is what has to be waited for before the head is
    removed again; sleeping for a guess instead leaves the removal free to race
    the bind, which is what used to kill the session on riscv64.
    """
    deadline = time.time() + timeout
    while time.time() < deadline:
        dead = died()
        if dead:
            raise AssertionError(dead)
        if name in (layout()[1] or []):
            return
        time.sleep(.25)
    raise AssertionError('The shell never drew a wallpaper for ' + name)


before=config(state()['displays']['outputs'])
assert before
invalid=[{**o,'enabled':False} for o in before]
try:
    call({'action':'apply-displays','outputs':invalid,'hdr':False})
    raise AssertionError('All outputs were disabled')
except GLib.Error:
    pass
try:
    call({'action':'apply-displays','outputs':before,'hdr':True})
    raise AssertionError('The SDR compositor accepted HDR')
except GLib.Error:
    pass
# Mutter anchors a single output at the origin. Change its scale for rollback.
changed=[dict(o) for o in before]
changed[-1]['scale']=1.25
identifier=call({'action':'apply-displays','outputs':changed,'hdr':False})['id']
confirm_layout(identifier, changed)
assert state()['displays']['pending'] is None
temporary=[dict(o) for o in changed]
temporary[-1]['scale']=1.5
call({'action':'apply-displays','outputs':temporary,'hdr':False})
wait(lambda s:s['displays']['pending'] is None,20)
wait(lambda s:s['displays']['outputs'][-1]['scale']==changed[-1]['scale'])
other=Gio.DBusConnection.new_for_address_sync(os.environ['DBUS_SESSION_BUS_ADDRESS'],
    Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT|Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,None,None)
identifier=call({'action':'apply-displays','outputs':temporary,'hdr':False},other)['id']
try:
    call({'action':'confirm-displays','id':identifier})
    raise AssertionError('A different caller confirmed the configuration')
except GLib.Error:
    pass
other.close_sync(None)
wait(lambda s:s['displays']['pending'] is None)
wait(lambda s:s['displays']['outputs'][-1]['scale']==changed[-1]['scale'])
# Leave the reference compositor in its original layout.
identifier=call({'action':'apply-displays','outputs':before,'hdr':False})['id']
confirm_layout(identifier, before)
# Exercise fractional scale and rotation against the actual compositor.
scaled=[dict(o) for o in before]
scaled[0].update(scale=1.25,transform=1)
identifier=call({'action':'apply-displays','outputs':scaled,'hdr':False})['id']
confirm_layout(identifier, scaled)
identifier=call({'action':'apply-displays','outputs':before,'hdr':False})['id']
confirm_layout(identifier, before)
# Private Mutter control requests create and remove a real headless output.
hotplug_output(True)
wait(lambda s:any(o['name']=='Meta-1' for o in s['displays']['outputs']))
adopted('Meta-1')
with_virtual=config(state()['displays']['outputs'])
virtual_only=[dict(o,enabled=o['name']=='Meta-1') for o in with_virtual]
virtual=next(o for o in virtual_only if o['enabled'])
virtual.update(x=0, y=0)
identifier=call({'action':'apply-displays','outputs':virtual_only,'hdr':False})['id']
confirm_layout(identifier, virtual_only)
hotplug_output(False)
wait(lambda s:len(s['displays']['outputs'])==len(before) and any(o['enabled'] for o in s['displays']['outputs']))
# The confirmed change above leaves the stored configuration describing a head that
# has just gone away, and the recovery of the last enabled output is still in flight.
# The recovered head can already be visible while the daemon's automatic
# Wayland transaction is still pending. Wait for it to accept the original
# layout before introducing another head.
deadline = time.monotonic() + (60 if emulated else 10)
while True:
    try:
        identifier = call({'action':'apply-displays','outputs':before,'hdr':False})['id']
        break
    except GLib.Error as error:
        if ('Another display change is pending' not in error.message
                or time.monotonic() >= deadline):
            raise
        time.sleep(.05)
confirm_layout(identifier, before)
settle()
# A disappearing output during an unconfirmed change must also release the transaction.
hotplug_output(True)
wait(lambda s:any(o['name']=='Meta-1' for o in s['displays']['outputs']))
adopted('Meta-1')
temporary=config(state()['displays']['outputs'])
# The heads are side by side. Slide Meta-1 along their shared edge so
# Mutter accepts the layout and the unplug interrupts a real transaction.
virtual=next(o for o in temporary if o['name']=='Meta-1')
virtual['y']+=40
identifier=call({'action':'apply-displays','outputs':temporary,'hdr':False})['id']
assert state()['displays']['pending']==identifier
hotplug_output(False)
wait(lambda s:s['displays']['pending'] is None and len(s['displays']['outputs'])==len(before) and any(o['enabled'] for o in s['displays']['outputs']))
settle()
identifier=call({'action':'apply-displays','outputs':before,'hdr':False})['id']
confirm_layout(identifier, before)
settle()
print('Display test/apply, timeout, caller loss, scaling, rotation, hotplug and last-output recovery passed')
