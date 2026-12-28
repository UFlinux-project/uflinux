#!/usr/bin/env python3
"""Drive the Screen Capture page over AT-SPI and confirm the daemon records it."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import pyatspi
from gi.repository import GLib
from compositor_control import _request, emulated, window as compositor_window

# See compositor_control: the patience a step gets belongs to the architecture. A recording
# overlay that has to be brought up, drawn and torn down again is the same program
# everywhere, and an emulator is in the way of it on two of the architectures.
step_timeout = 120 if emulated else 15
budget_after_start = 400 if emulated else 80

SWITCH_ROLES = ('switch', 'toggle button', 'check box')
CHECKED = (pyatspi.STATE_CHECKED, pyatspi.STATE_PRESSED)


def state():
    return json.loads(subprocess.check_output(['uflinux-settingsctl', 'status'],
                                              text=True, timeout=step_timeout))


def tree():
    root = pyatspi.Registry.getDesktop(0)
    queue = [a for a in root if a.name == 'uflinux-settings']
    result = []
    while queue:
        a = queue.pop()
        result.append(a)
        try:
            queue.extend([c for c in a if c])
        except Exception:
            pass
        assert len(result) < 2000, 'Unbounded accessible tree'
    return result


def find(name, roles=()):
    """A control by its visible label. Plain GTK4 puts a label beside the
    control and names the control with it; a libadwaita row carries the title
    itself and holds the control inside. Accept either shape."""
    nodes = tree()
    exact = next((a for a in nodes
                  if a.name == name and (not roles or a.getRoleName() in roles)), None)
    if exact is not None or not roles:
        return exact
    for row in (a for a in nodes if a.name == name):
        queue = [row]
        while queue:
            child = queue.pop()
            if child.getRoleName() in roles:
                return child
            queue.extend(c for c in child if c)
    return None


def click(a):
    action = a.queryAction()
    if action.nActions:
        assert action.doAction(0)
    else:
        # GTK exposes the switch state on the row without an AT-SPI action.
        # Send both button events through the headless compositor's own seat.
        rect = a.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
        assert rect.width > 0 and rect.height > 0, f'Unallocated control: {a.name}'
        _request({'cmd': 'move', 'x': rect.x + rect.width // 2, 'y': rect.y + rect.height // 2})
        _request({'cmd': 'button', 'button': 'left', 'state': 'click'})


# A tool that has not drawn yet is the slowest thing this test waits for: it has
# to reach the compositor, map a window and register its tree on the accessibility
# bus before a single control can be read, and on an architecture the harness
# emulates that is not four seconds of work. A RISC-V run of one release build
# failed on exactly the first of those reads and nothing after it.
STARTUP = 600


def wait(predicate, description, rounds=80):
    for _ in range(rounds):
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        try:
            value = predicate()
            if value:
                return value
        # A resident client can destroy an accessible between reading a child
        # list and querying it; treat a session-bus failure as a node that is
        # simply not there yet, the way the settings protocol does.
        except (RuntimeError, LookupError, AttributeError, StopIteration, GLib.GError):
            pass
        time.sleep(.05)
    raise AssertionError(description)


def active(a):
    states = a.getState()
    return any(states.contains(state) for state in CHECKED)


def set_switch(name, field, enabled):
    def control():
        switch = find(name, SWITCH_ROLES)
        if switch is not None:
            flags = switch.getState()
            if flags.contains(pyatspi.STATE_SHOWING) and flags.contains(pyatspi.STATE_SENSITIVE):
                return switch

    def changed():
        capture = state()['screen_capture']
        if capture[field] == enabled:
            return capture

    # Under emulation a click can miss while GTK is still updating the page.
    # Only retry while both the daemon and the switch still have the old value.
    for attempt in range(3):
        compositor_window('focus', app_id='org.uflinux.Settings')
        if not changed():
            switch = wait(control, f'Missing interactive switch: {name}')
            if active(switch) != enabled:
                click(switch)
        try:
            capture = wait(changed, f'{name} did not reach the daemon')
            break
        except AssertionError:
            if attempt == 2:
                raise
    wait(lambda: active(control()) == enabled, f'{name} differs from published state')
    return capture


# The page is already showing, and the whole section is written back on each change.
compositor_window('maximize', app_id='org.uflinux.Settings')
time.sleep(.3)
before = state()['screen_capture']
# Rows are looked up by their visible label, whichever widget set drew them:
# GTK4 exposes a DropDown's accessible name differently across versions, and a
# libadwaita row names itself rather than its parts, so only the label is fixed.
wait(lambda: find('Image format'), 'Screenshot controls are missing')
wait(lambda: find('Video quality'), 'Recording controls are missing')
wait(lambda: find('GPU screen recorder'), 'Backend status is missing')
set_switch('Copy to clipboard', 'copy_to_clipboard', not before['copy_to_clipboard'])
restored = set_switch('Copy to clipboard', 'copy_to_clipboard', before['copy_to_clipboard'])
assert restored == before, f'Restoring the clipboard switch changed other capture options: {restored}'
print('Screen Capture page controls, switch round-trip and state echo passed')

# A reset must replace the draft as well as the visible switch values.
def write_capture(value):
    subprocess.run(['uflinux-settingsctl', 'request'], input=json.dumps({
        'action': 'set-screen-capture', 'screen_capture': value
    }), text=True, check=True, timeout=step_timeout)
    wait(lambda: state()['screen_capture'] == value, 'Cannot set capture fixture')

try:
    write_capture(dict(before, delay_seconds=5, flash=False, fps=30, screenshot_dir='/tmp/fixture'))
    wait(lambda: not active(find('Flash screen when capturing', SWITCH_ROLES)), 'External update missed')
    reset = wait(lambda: find('Restore defaults', ('push button', 'button')), 'Missing reset')
    click(reset)

    def reset_applied():
        current = state()['screen_capture']
        if (current['flash'] and current['delay_seconds'] == 0
                and current['fps'] == 60 and not current['screenshot_dir']):
            return current

    defaults = wait(reset_applied, 'Restore defaults did not reach the daemon')
    wait(lambda: active(find('Flash screen when capturing', SWITCH_ROLES)), 'Reset did not reach the flash switch')
    current = set_switch('Flash screen when capturing', 'flash', False)
    assert current == dict(defaults, flash=False), f'An edit after reset changed other capture options: {current}'
finally:
    write_capture(before)
print('Screen Capture defaults survived a subsequent edit')


def capture_control(process, name):
    todo = [a for a in pyatspi.Registry.getDesktop(0) if a.get_process_id() == process.pid]
    while todo:
        node = todo.pop()
        if node.name == name and node.getState().contains(pyatspi.STATE_SHOWING):
            return node
        todo.extend(c for c in node if c)

with tempfile.TemporaryDirectory() as testdir:
    backend = Path(testdir, 'gpu-screen-recorder')
    # A regression must never start a real recording during this test.
    backend.symlink_to('/bin/false')
    env = dict(os.environ, PATH=testdir + os.pathsep + os.environ['PATH'])
    tool = ['uflinux-screencapture', '--silent']
    try:
        write_capture(dict(before, target='window'))
        for args in ([], ['--record'], ['--record', '--target', 'window']):
            process = subprocess.Popen(tool + args, env=env)
            try:
                # Only the first read of each process gets the cold-start budget;
                # every control after it is in a window that is already drawn.
                budget = STARTUP
                wait(lambda: active(capture_control(process, 'Window')), 'Saved Window target was not selected', budget)
                if not args:
                    budget = budget_after_start
                    record = wait(lambda: capture_control(process, 'Record'), 'Missing Record toggle')
                    click(record)
                wait(lambda: active(capture_control(process, 'Window')), 'Recording changed the target', budget)
                click(wait(lambda: capture_control(process, 'Area'), 'Missing area button'))
                wait(lambda: capture_control(process, 'Drag to select an area'), 'Missing area selection', budget)
                start = wait(lambda: capture_control(process, 'Start Recording'), 'Missing recording action')
                assert not start.getState().contains(pyatspi.STATE_SENSITIVE)
                click(wait(lambda: capture_control(process, 'Cancel'), 'Missing Cancel button'))
                assert process.wait(timeout=step_timeout) == 0
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=step_timeout)
    finally:
        write_capture(before)
print('Overlay, recording shortcut and explicit Window recording target passed')
