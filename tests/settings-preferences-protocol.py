#!/usr/bin/env python3
"""Persist the wallpaper the shell draws and restore it across a service restart."""
import json
import os
from pathlib import Path
import signal
import subprocess
import time
import tomllib
from gi.repository import Gio,GLib
bus=Gio.bus_get_sync(Gio.BusType.SESSION)
results=Path(os.environ.get('UFLINUX_SMOKE_RESULTS','/tmp/uflinux-settings-smoke-results'))
def call(method,action=None):
    value=GLib.Variant('(s)',(json.dumps(action),)) if action else None
    # Image validation can take much longer under emulation or a loaded runner.
    timeout=120000 if method=='Execute' else 15000
    return json.loads(bus.call_sync('org.uflinux.Settings1','/org/uflinux/Settings','org.uflinux.Settings1',method,value,None,Gio.DBusCallFlags.NO_AUTO_START,timeout,None).unpack()[0])
def drawn():
    return json.loads(subprocess.check_output(['uflinux-desktop','--status'],text=True,timeout=5)).get('background')
def on_output(name='Meta-0'):
    background=drawn()
    if not background:return None
    return next((entry for entry in background['outputs'] if entry['output']==name),None)
def showing(expected):
    entry=on_output() or {}
    return entry.get('file')==expected['wallpapers'][0]['file'] and entry.get('fit')==expected['wallpapers'][0]['fit']
desktop=os.environ.get('UFLINUX_DESKTOP_PID','')
desktop_log=os.environ.get('UFLINUX_DESKTOP_LOG','')
def died():
    """Why the wait can never succeed, if the shell that draws it is gone.
    A dead desktop answers --status with the null fallback forever, so without
    this the harness burns its whole budget and reports an opaque null instead
    of the desktop's last lines."""
    if desktop:
        try:
            os.kill(int(desktop),0)
        except PermissionError:
            return None
        except (OSError,ValueError):
            tail=''
            try:
                tail=' | '.join(Path(desktop_log).read_text(errors='replace').splitlines()[-3:])
            except OSError:pass
            return 'uflinux-desktop exited while waiting for the wallpaper'+(': '+tail if tail else '')
    return None
def wait(predicate, check_alive=True):
    last=None
    for _ in range(80):
        try:
            if predicate():return
            last=drawn()
        except (GLib.Error,subprocess.SubprocessError,OSError):pass
        dead=died() if check_alive else None
        if dead:raise AssertionError(dead)
        time.sleep(.1)
    raise AssertionError('Preferences or drawn wallpaper did not converge: '+json.dumps(last))
previous=call('GetState')['appearance']
# The shared preference applies to native Alt+Tab immediately and persists.
for enabled in (False, True):
    changed = dict(previous, window_previews=enabled)
    call('Execute', {'action':'set-appearance', 'appearance':changed})
    wait(lambda: call('GetState')['appearance'] == changed)
    preferences = (Path(os.environ['XDG_CONFIG_HOME'])/'uflinux/appearance.json').read_text()
    assert json.loads(preferences)['window_previews'] == enabled
call('Execute', {'action':'set-appearance', 'appearance':previous})
wait(lambda: call('GetState')['appearance'] == previous)

# Derived from the state the service just reported, with the two fields under
# test replaced. Written out field by field here, the comparison quietly stops
# matching as soon as the appearance record grows a field, which libadwaita's
# colour scheme did: the wallpaper was drawn and stored, and only the equality
# failed.
wallpaper=dict(previous, wallpapers=[{'output':'*','file':'/usr/share/backgrounds/uflinux/Dark_Ivy.jpg','fit':'fit'}],
               color='#153658', desktop=dict(previous['desktop'], start_menu_search=True))
call('Execute',{'action':'set-appearance','appearance':wallpaper})
wait(lambda:call('GetState')['appearance']==wallpaper)
stored=Path(os.environ['XDG_CONFIG_HOME'])/'uflinux/appearance.json'
assert json.loads(stored.read_text())==dict(wallpaper, color_scheme='default') and stored.stat().st_mode&0o777==0o600
# The shell owns the pixels now, so a change is visible without a new client.
wait(lambda:showing(wallpaper))
assert not drawn()['failed'],drawn()['failed']
# An output-specific color hides its inherited wallpaper.
solid = dict(wallpaper, solid_backgrounds={'Meta-0': '#804020'})
call('Execute', {'action': 'set-appearance', 'appearance': solid})
wait(lambda: (entry := on_output()) and entry['file'] is None and entry['color'] == '#804020')
assert call('GetState')['appearance'] == solid
call('Execute', {'action': 'set-appearance', 'appearance': wallpaper})
wait(lambda: showing(wallpaper))
# An image the service cannot read never reaches the screen, and the appearance
# that was already drawn survives the rejected request.
try:
    call('Execute',{'action':'set-appearance','appearance':{'wallpapers':[{'output':'*','file':'/nonexistent/wallpaper.png','fit':'fill'}],'color':'#102c46'}})
    raise AssertionError('An unavailable wallpaper file was accepted')
except GLib.Error as error:
    assert Gio.DBusError.get_remote_error(error)=='org.uflinux.Settings.Error.Failed',error
assert call('GetState')['appearance']==wallpaper
assert showing(wallpaper)
# The managed layer is written independently of other desktop preferences.
pointing = Path(os.environ['XDG_CONFIG_HOME'])/'uflinux/pointing.toml'
call('Execute', {'action': 'set-pointing', 'kind': 'mouse',
                 'setting': {'control': 'accel-profile', 'value': 'adaptive'}})
call('Execute', {'action': 'set-pointing', 'kind': 'trackball',
                 'setting': {'control': 'scroll-factor', 'value': 2.0}})
profiles = {'mouse': {'accel-profile': 'adaptive'}, 'trackball': {'scroll-factor': 2.0}}
assert tomllib.loads(pointing.read_text()) == {'input': profiles}
try:
    call('Execute', {'action': 'set-pointing', 'kind': 'mouse',
                     'setting': {'control': 'accel-speed', 'value': 2.0}})
    raise AssertionError('Out-of-range pointer speed was accepted')
except GLib.Error as error:
    assert Gio.DBusError.get_remote_error(error) == 'org.uflinux.Settings.Error.Failed', error
assert tomllib.loads(pointing.read_text()) == {'input': profiles}

# Leave a real display change unconfirmed before crashing the shell. Mutter
# keeps the candidate layout until the replacement Settings service reverts it.
layout = call('GetState')['displays']
original = next(output for output in layout['outputs'] if output['enabled'])
candidate = []
for output in layout['outputs']:
    config = {key: output[key] for key in ('name', 'enabled', 'x', 'y', 'scale', 'transform', 'adaptive_sync')}
    config['mode'] = output['current']
    if output['name'] == original['name']:
        config['scale'] = original['scale'] + 0.25
    candidate.append(config)
call('Execute', {'action': 'apply-displays', 'outputs': candidate, 'hdr': layout['hdr_requested']})

# Settings and wallpaper recover together after the supervisor restarts the shell.
daemon=int((results/'service.pid').read_text())
os.kill(daemon, signal.SIGKILL)
bus=Gio.bus_get_sync(Gio.BusType.SESSION, None)

def restarted_pid():
    try:
        value=bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
                            'org.freedesktop.DBus', 'GetConnectionUnixProcessID',
                            GLib.Variant('(s)', ('org.uflinux.Settings1',)),
                            GLib.VariantType.new('(u)'), Gio.DBusCallFlags.NO_AUTO_START,
                            1000, None)
        pid=value.unpack()[0]
        return pid if pid!=daemon else None
    except GLib.Error:
        return None

wait(lambda: restarted_pid() is not None, check_alive=False)
desktop=str(restarted_pid())
(results/'service.pid').write_text(desktop)
try:
    wait(lambda: call('GetState')['appearance']==wallpaper and showing(wallpaper))
    wait(lambda: any(output['name'] == original['name'] and output['scale'] == original['scale']
                     for output in call('GetState')['displays']['outputs']))
    # The watcher starts with no inventory. The headless compositor reports
    # an empty device list once the restarted service reconnects.
    wait(lambda: call('GetState')['pointing']['devices'] == [])
    current = call('GetState')['pointing']
    assert {kind: {k: v for k, v in values.items() if v is not None}
            for kind, values in current['profiles'].items()} == profiles
    call('Execute', {'action': 'reset-pointing', 'kind': 'mouse'})
    assert tomllib.loads(pointing.read_text()) == {'input': {'trackball': profiles['trackball']}}
    call('Execute', {'action': 'reset-pointing', 'kind': 'trackball'})
    assert not call('GetState')['pointing']['profiles']
    print('Wallpaper persistence and unconfirmed display rollback after shell recovery passed')
finally:
    call('Execute', {'action':'set-appearance','appearance':previous})
