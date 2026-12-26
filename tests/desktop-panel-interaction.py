#!/usr/bin/env python3
"""AT-SPI regression for the taskbar clock popover and quick-launch buttons.

Runs inside desktop-prototype-smoke.sh (UFLINUX_TEST_PANEL_INTERACTION=1).
Every step checks that the desktop process is alive and still answers
--status, so a crash in the popover lifecycle fails right at the step
that caused it instead of at the end of the smoke run.
"""
import atexit
import json
import os
from pathlib import Path
import subprocess
import sys
import time

import pyatspi
from compositor_control import pointer_move, primary_size, windows


def pump():
    from gi.repository import GLib
    while GLib.MainContext.default().pending():
        GLib.MainContext.default().iteration(False)


def nodes():
    queue = [a for a in pyatspi.Registry.getDesktop(0) if a.name == 'uflinux-desktop']
    while queue:
        node = queue.pop(0)
        yield node
        try:
            queue.extend(child for child in node if child)
        except Exception:
            pass


def find(match, roles=('button', 'push button', 'menu item', 'toggle button')):
    pump()
    fallback = None
    for node in nodes():
        if not match(node) or node.getRoleName() not in roles:
            continue
        try:
            if not node.getState().contains(pyatspi.STATE_SHOWING):
                continue
            if node.queryAction().nActions > 0:
                return node
            if fallback is None:
                fallback = node
        except Exception:
            continue
    return fallback


def click(node):
    node.queryAction().doAction(0)


width, height = primary_size()


def motion(x, y, settle=.2):
    # Reuse the virtual seat. Creating a screencast per move consumes the
    # entire hover deadline and loses short movements during negotiation.
    pointer_move(x, y)
    time.sleep(settle)


def hover(node, settle=.2):
    rect = node.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
    # GTK Wayland accessibility coordinates are relative to the layer
    # surface; this fixture anchors its panel to the bottom of the test output.
    motion(rect.x + rect.width // 2, height - rect.height // 2, settle=settle)


def leave():
    motion(600, 100)


def status():
    binary = os.environ['UFLINUX_DESKTOP_BIN']
    out = subprocess.run([binary, '--status'], capture_output=True, text=True, timeout=10)
    return json.loads(out.stdout)


def alive():
    pid = int(os.environ['UFLINUX_DESKTOP_PID'])
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def dump_tree():
    for node in nodes():
        try:
            print('  %-14s %r showing=%s' % (
                node.getRoleName(), node.name,
                node.getState().contains(pyatspi.STATE_SHOWING)), flush=True)
        except Exception:
            pass


def wait_node(match, timeout=10):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        node = find(match)
        if node is not None:
            return node
        if not alive():
            return None
        time.sleep(.1)
    return None


def step(label):
    print(f'--- {label}: alive={alive()} status={status()}', flush=True)


def check_preview_switches(failures):
    """Use unique app IDs so a handoff has to move the existing popup."""
    fixtures = [('preview-a', 'Snapshot A'), ('preview-b', 'Snapshot B'),
                ('preview-c', 'Duplicate'), ('preview-c', 'Duplicate')]
    children = []
    try:
        for app_id, title in fixtures:
            children.append(subprocess.Popen(['foot', '--app-id=' + app_id,
                                              '--title=' + title, 'sleep', '30']))
        tasks = {key: wait_node(lambda n: n.name == key)
                 for key in ('preview-a', 'preview-b', 'preview-c')}
        if any(node is None for node in tasks.values()):
            failures.append('preview test windows did not open')
            return
        time.sleep(.3)
        # A sweep shorter than the intent delay must not replace the card.
        hover(tasks['preview-a'], settle=.05)
        leave()
        time.sleep(.35)
        if status()['popup'] is not None:
            failures.append('a cancelled hover displayed a preview')

        for index, (app_id, title) in enumerate([fixtures[0], fixtures[1], fixtures[0], fixtures[2]]):
            start = time.monotonic()
            hover(tasks[app_id], settle=0)
            missing_since = None
            while time.monotonic() - start < 1:
                pump()
                try:
                    showing = [n.name for n in nodes()
                               if n.name in ('Snapshot A', 'Snapshot B', 'Duplicate', 'Preview of ' + title)
                               and n.getState().contains(pyatspi.STATE_SHOWING)]
                except Exception:
                    # An accessible can disappear between enumeration and getState.
                    continue
                if title in showing:
                    break
                if showing:
                    missing_since = None
                elif index:
                    missing_since = missing_since or time.monotonic()
                    if time.monotonic() - missing_since > .06:
                        failures.append('blank interval between hover previews')
                        return
                time.sleep(.01)
            else:
                failures.append('preview did not switch to ' + title)
                return
            elapsed = time.monotonic() - start
            print(f'--- {title} appeared after {elapsed:.3f}s', flush=True)
            if elapsed > (.45 if index == 0 else .35):
                failures.append('slow preview of ' + title)
            # Mutter identities are stable even for two identically titled
            # windows. Require both distinct targets and both preview images.
            expected = 2 if title == 'Duplicate' else 1
            targets = {w['id'] for w in windows() if w['app_id'] == app_id and w['title'] == title}
            if len(targets) != expected:
                failures.append('ambiguous preview targets for ' + title)
                return
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                pump()
                if sum(n.name == 'Preview of ' + title and n.getState().contains(pyatspi.STATE_SHOWING)
                       for n in nodes()) == expected:
                    break
                time.sleep(.025)
            else:
                failures.append('missing asynchronous snapshot for ' + title)
            if index == 0:
                # The worker must exit while the card is still open.
                time.sleep(.7)
                threads = Path('/proc', os.environ['UFLINUX_DESKTOP_PID'], 'task')
                for name in threads.glob('*/comm'):
                    try:
                        if name.read_text().strip() == 'window-previews':
                            failures.append('capture worker running on a stationary hover')
                    except FileNotFoundError:
                        pass
                # Pause longer than the leave grace in the 3px top margin
                # of the task button, then cross the card's child widgets.
                rect = tasks[app_id].queryComponent().getExtents(pyatspi.WINDOW_COORDS)
                x = rect.x + rect.width // 2
                for target, px, py in [('panel edge', x, height - 39), ('image', x, height - 120),
                                       ('title', x - 30, height - 222), ('close button', x + 114, height - 222)]:
                    motion(px, py, settle=.4)
                    if status()['popup'] != 'windows' or find(lambda n: n.name == title) is None:
                        failures.append('preview closed over the ' + target)
                        break
        leave()
        time.sleep(.3)

        # With five windows one is outside the viewport on the test output.
        # The arrows should expose its image without dismissing the popover.
        for index in range(5):
            children.append(subprocess.Popen(['foot', '--app-id=preview-group',
                                              f'--title=Grouped {index}', 'sleep', '30']))
        group = wait_node(lambda n: n.name == 'preview-group')
        if group is None:
            failures.append('preview group did not open')
            return
        time.sleep(.8)
        hover(group)
        forward = wait_node(lambda n: n.name == 'Next window', timeout=2)
        back = find(lambda n: n.name == 'Previous window')
        if forward is None or back is None:
            failures.append('missing controls for overflow windows')
            return
        def snapshots():
            pump()
            return {n.name for n in nodes() if n.name.startswith('Preview of Grouped ')
                    and n.getState().contains(pyatspi.STATE_SHOWING)}
        deadline = time.monotonic() + 2
        while len(snapshots()) < 4 and time.monotonic() < deadline:
            time.sleep(.025)
        if len(snapshots()) != 4:
            failures.append('expected four initial window snapshots')
        click(forward)
        deadline = time.monotonic() + 2
        while len(snapshots()) < 5 and time.monotonic() < deadline:
            time.sleep(.05)
        if len(snapshots()) != 5:
            failures.append('navigation did not load the fifth snapshot')
        click(back)
        time.sleep(.3)
        if status()['popup'] != 'windows':
            failures.append('navigation dismissed the preview')
        close = find(lambda n: n.name == 'Close Grouped 0')
        if close is None:
            failures.append('missing window-specific close control')
        else:
            click(close)
            try:
                children[-5].wait(timeout=2)
            except subprocess.TimeoutExpired:
                failures.append('close did not target the selected window')
        leave()
    finally:
        for child in children:
            child.terminate()
            child.wait(timeout=5)


def main():
    failures = []

    def is_clock(node):
        first = node.name.split('\n')[0]
        return len(first) == 5 and first[2] == ':' and first[:2].isdigit() and first[3:].isdigit()

    clock = wait_node(is_clock)
    if clock is None:
        print('FAIL: clock button not found; tree:')
        dump_tree()
        return 1
    step('clock button found')
    click(clock)
    time.sleep(.7)
    step('clock popover opened')
    clear = find(lambda n: n.name == 'Clear all')
    if clear is not None:
        click(clear)
        time.sleep(.4)
        step('clear-all clicked')
    clock = wait_node(is_clock)
    if clock is None:
        failures.append('clock button vanished after first click')
        return finish(failures)
    click(clock)
    time.sleep(.5)
    step('clock popover closed')
    click(clock)
    time.sleep(.5)
    step('clock popover reopened')
    click(clock)
    time.sleep(.3)
    if not alive():
        failures.append('clock click killed the desktop')

    ptyxis = wait_node(lambda n: n.name.lower() == 'ptyxis')
    if ptyxis is None:
        print('FAIL: ptyxis favorite not found; tree:')
        dump_tree()
        failures.append('ptyxis favorite not found')
    else:
        step('favorite found')
        # Let each one-shot hover timeout expire before leaving. Repeating the
        # cycle catches attempts to remove a source that has already fired.
        for _ in range(2):
            hover(ptyxis)
            time.sleep(.6)
            leave()
            time.sleep(.4)
            step('idle favorite hover')
        click(ptyxis)  # launch
        time.sleep(1.5)
        step('favorite launched')
        # Give the preview a uniquely named, directly launched capture fixture.
        fixture = subprocess.Popen(['ptyxis', '--new-window', '-x',
                                    r"""sh -c 'printf "\033]2;UFLinux preview fixture\007"; sleep 2; printf "\033]2;UFLinux preview updated\007"; sleep 30'"""])
        atexit.register(lambda: fixture.poll() is None and fixture.terminate())
        time.sleep(.8)
        ptyxis = wait_node(lambda n: n.name.lower() == 'ptyxis')
        if ptyxis is None:
            failures.append('favorite button vanished after launch')
            return finish(failures)
        def preview_state(expected_title):
            """(card visible, thumbnail visible) for one hover."""
            pump()
            card = image = False
            for n in nodes():
                if n.name == expected_title:
                    card = card or n.getState().contains(pyatspi.STATE_SHOWING)
                elif n.name == 'Preview of ' + expected_title:
                    image = image or n.getState().contains(pyatspi.STATE_SHOWING)
            return card, image

        for expected_title in ('UFLinux preview fixture', 'UFLinux preview updated'):
            hover(ptyxis, settle=0)
            # The card is built and captured offscreen, so nothing may be
            # visible before the hover dwell has elapsed.
            time.sleep(.1)
            if preview_state(expected_title)[0]:
                failures.append('preview card appeared before the hover dwell expired')
            preview = None
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                card, image = preview_state(expected_title)
                if card and image:
                    preview = find(lambda n: n.name == expected_title)
                    break
                time.sleep(.02)
            else:
                dump_tree()
                failures.append('captured preview image did not become visible')
                preview = None
            # The same card must remain mapped, not disappear and reopen under
            # an unmoving pointer when the popup takes a pointer grab.
            until = time.monotonic() + 3
            while preview is not None and time.monotonic() < until:
                pump()
                if not preview.getState().contains(pyatspi.STATE_SHOWING):
                    failures.append('preview closed under a stationary pointer')
                    break
                time.sleep(.05)
            if preview is not None and preview.name != 'UFLinux preview updated':
                failures.append('preview title did not update in place')
            # Return before the leave grace expires; the same card must survive.
            motion(600, 100, settle=.05)
            hover(ptyxis)
            time.sleep(.5)
            if preview is not None and not preview.getState().contains(pyatspi.STATE_SHOWING):
                failures.append('returning to the icon did not cancel preview dismissal')
            leave()
            time.sleep(.5)
            if preview is not None and preview.getState().contains(pyatspi.STATE_SHOWING):
                failures.append('preview stayed open after leaving both icon and card')
            step('running favorite hover')
        click(ptyxis)  # activate
        time.sleep(.7)
        step('favorite activated')
        click(ptyxis)  # minimize
        time.sleep(.7)
        step('favorite minimized')
        ptyxis = wait_node(lambda n: n.name.lower() == 'ptyxis')
        if ptyxis is None:
            failures.append('favorite button vanished after minimize')
            return finish(failures)
        click(ptyxis)  # activate again
        time.sleep(.7)
        step('favorite reactivated')
        if not alive():
            failures.append('favorite interaction killed the desktop')

    check_preview_switches(failures)
    return finish(failures)


def finish(failures):
    if failures:
        print('FAILURES:', failures)
        return 1
    print('panel interaction survived')
    return 0


if __name__ == '__main__':
    sys.exit(main())
