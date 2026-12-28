#!/usr/bin/env python3
"""Real GTK/UFlinux launcher interactions in the private desktop smoke session."""
import json
from compositor_control import emulated, mode, scale, screenshot, state as compositor_state, output as hotplug_output, pointer_click, pointer_move, primary_size
import os
from pathlib import Path
import signal
import subprocess
import time
import sys
import select
import pyatspi
from gi.repository import Gio, GLib

# What one step of driving the launcher is allowed to take, and how long a state it is
# waiting for has to arrive in. See compositor_control: the patience belongs to the
# architecture, since an emulated run does the same work more slowly.
step_timeout = 120 if emulated else 20
wait_timeout = 60 if emulated else 5

results = Path('/tmp/uflinux-settings-smoke-results')
results.mkdir(exist_ok=True)
log = results / 'start-menu.log'
keyboard = subprocess.Popen(['/tmp/uflinux-ui-driver/keyboard-driver'], stdin=subprocess.PIPE,
    stdout=subprocess.PIPE, text=True, bufsize=1)
def keyboard_reply():
    assert select.select([keyboard.stdout], [], [], 20)[0], 'Virtual keyboard timed out'
    return keyboard.stdout.readline()
assert keyboard_reply() == 'ready\n', 'Virtual keyboard did not initialize'
def command(*args):
    if args[0] == 'wtype':
        # Keep the device attached across popups and hide/show cycles. Creating
        # a new virtual keyboard for each key can reset the compositor's focus.
        index = 1
        while index < len(args):
            option, value = args[index:index + 2]
            if option == '-k': request = 'key ' + value
            elif option in ('-M', '-m'): request = 'mod ' + value + (' 1' if option == '-M' else ' 0')
            else: raise AssertionError('Unsupported keyboard option: ' + option)
            keyboard.stdin.write(request + '\n'); keyboard.stdin.flush()
            assert keyboard_reply() == 'ok\n', 'Virtual keyboard request failed: ' + request
            index += 2
        return
    with log.open('a') as stream:
        subprocess.run(args, check=True, stdout=stream, stderr=stream, timeout=step_timeout)
def wait(predicate, description, timeout=wait_timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        while GLib.MainContext.default().pending(): GLib.MainContext.default().iteration(False)
        try:
            result = predicate()
            if result: return result
        except (RuntimeError, LookupError, AttributeError, GLib.GError): pass
        time.sleep(.05)
    raise AssertionError(description)
# Accessibles live inside the client processes. A resident app (e.g. Settings)
# can destroy a widget between reading a child list and querying the object, so
# every property read must tolerate atspi_error "Object does not exist" and
# treat the node as simply gone.
def role_of(item):
    try: return item.getRoleName()
    except GLib.GError: return None
def showing(item):
    try: return item.getState().contains(pyatspi.STATE_SHOWING)
    except GLib.GError: return False
def name_of(item):
    try: return item.name
    except GLib.GError: return None
def tree(root=None):
    queue = list(root) if root is not None else [a for a in pyatspi.Registry.getDesktop(0) if name_of(a) in ('uflinux-settings', 'uflinux-desktop')]
    found = []
    while queue:
        item = queue.pop(0)
        item_role = role_of(item)
        if item_role is None: continue
        if item_role == 'frame' and not showing(item): continue
        found.append(item)
        try: queue.extend([child for child in item if child])
        except Exception: pass
        assert len(found) < 6000, 'Unbounded launcher widget tree'
    return found
def find(name, role=None):
    for a in tree():
        if name_of(a) != name: continue
        if role is None or role_of(a) == role: return a
    return None
def menu(): return find('Start menu', 'frame')
def click(item):
    action = item.queryAction(); assert action.nActions, item.name
    assert action.doAction(0)
def launcher_button(name):
    frame = menu() or find('Search', 'frame')
    if not frame: return None
    return next((a for a in tree(frame) if name_of(a) == name and showing(a)
                 and role_of(a) in ('button', 'push button', 'toggle button')
                 and a.queryAction().nActions), None)

def click_popup_button(frame, button):
    # A grabbing Wayland popup needs an input serial from this mapping.
    # AT-SPI activation can reuse a key release from before Start reopened.
    x, y, w, h = surface_bounds(button)
    pointer_click(x + w // 2, primary_size()[1] - surface_bounds(frame)[3] + y + h // 2)

def open_user_menu():
    profile = wait(lambda: launcher_button('User menu'), 'Profile button missing')
    click_popup_button(menu(), profile)
    wait(lambda: launcher_button('User Settings'), 'User Settings missing')
    lock = wait(lambda: launcher_button('Lock'), 'Lock missing from profile')
    if 'UFLINUX_RDS_MODE' in os.environ:
        assert not lock.getState().contains(pyatspi.STATE_SENSITIVE)
    return wait(lambda: launcher_button('Log out'), 'Log out missing from profile')

def diagnostics(kind, error, traceback):
    try:
        screenshot(str(results / 'start-menu-failure.png'))
        (results / 'start-menu-tree.json').write_text(json.dumps([(name_of(a), role_of(a)) for a in tree()], ensure_ascii=False, indent=2))
    except Exception: pass
    # A missing menu is usually because the resident desktop is gone: a client
    # then starts its own foreground shell and fails as a timeout instead.
    # Say so, and show the reason, rather than a tree of AT-SPI lookups. The
    # preferences protocol restarts the shell on purpose, so follow the file the
    # suite keeps current before blaming an id that was expected to die.
    try:
        pid = int((results / 'service.pid').read_text()
                  if (results / 'service.pid').is_file() else os.environ['UFLINUX_DESKTOP_PID'])
    except (KeyError, ValueError):
        pid = 0
    # os.kill() would signal the whole process group for pid 0, so only probe a
    # pid that was actually reported.
    if pid and not os.path.isdir('/proc/%d' % pid):
        print('Resident desktop (pid %d) exited during this test' % pid, file=sys.stderr)
        try:
            tail = Path(os.environ['UFLINUX_DESKTOP_LOG']).read_text().splitlines()[-40:]
            print('\n'.join(tail), file=sys.stderr)
        except OSError: pass
    sys.__excepthook__(kind, error, traceback)
sys.excepthook = diagnostics
def open_menu(search_enabled=True):
    assert not menu(), 'An earlier Start menu remained open'
    command('uflinux-desktop', '--start-menu', '--output', 'Meta-0')
    wait(menu, 'Start menu did not appear')
    wait(lambda: not find('Loading applications…'), 'Application catalog did not load')
    if search_enabled:
        field = wait(lambda: find('Search applications and files'), 'Search field is missing')
        assert field.queryText().getText(0, -1) == '', 'Search was retained after hiding'
    else:
        assert not find('Search applications and files'), 'Start search was on by default'
        screenshot(str(results / 'start-menu-default.png'))
    assert not find('Back to favorites'), 'Application browser was retained after hiding'

bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
def search_running():
    return bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
                         'NameHasOwner', GLib.Variant('(s)', ('org.uflinux.Search1',)),
                         None, Gio.DBusCallFlags.NO_AUTO_START, 2000, None).unpack()[0]

def stop_search_provider():
    """End the provider an earlier test in this session may have activated.

    The search provider is a bus-activated daemon and it stays up after the last
    search closes, so its absence says nothing about this test until it is taken
    down. The desktop hotkey test opens Search before this one runs, and that
    leaves the provider running.
    """
    if not search_running():
        return
    owner = bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
                          'GetConnectionUnixProcessID',
                          GLib.Variant('(s)', ('org.uflinux.Search1',)),
                          None, Gio.DBusCallFlags.NONE, 2000, None).unpack()[0]
    if not owner:
        return
    os.kill(owner, signal.SIGTERM)
    wait(lambda: not search_running(), 'Search provider did not stop when asked to')

def set_start_search(enabled, taskbar_search=None, files=None):
    appearance = json.loads(subprocess.check_output(
        ['uflinux-settingsctl', 'status'], text=True, timeout=step_timeout))['appearance']
    appearance['desktop']['start_menu_search'] = enabled
    if taskbar_search is not None:
        appearance['desktop']['search'] = taskbar_search
    if files is not None:
        appearance['desktop']['files'] = files
    subprocess.run(['uflinux-settingsctl', 'request'], input=json.dumps({
        'action': 'set-appearance', 'appearance': appearance,
    }), text=True, check=True, timeout=step_timeout)

def search_tab(name):
    frame = find('Search', 'frame')
    return frame and next((a for a in tree(frame) if role_of(a) == 'page tab'
                           and name_of(a) == name and showing(a)), None)

def check_popup_remap():
    # A pointer over the popup causes a motion event when it disappears.
    # Reopen while GTK is still reusing the hidden Wayland surface.
    from compositor_control import _request
    _, height = primary_size()
    _request(dict(cmd='move', x=166, y=height - 120))
    def activate(name):
        args = [] if name == 'hide' else [GLib.Variant('s', 'Meta-0')]
        bus.call_sync('org.uflinux.Desktop', '/org/uflinux/Desktop', 'org.gtk.Actions',
                      'Activate', GLib.Variant('(sava{sv})', (name, args, {})),
                      None, Gio.DBusCallFlags.NO_AUTO_START, 5000, None)

    with Path(os.environ['UFLINUX_DESKTOP_LOG']).open('rb') as stream:
        stream.seek(0, os.SEEK_END)
        for action in ('start-menu', 'search'):
            for _ in range(10):
                activate(action)
                end = time.monotonic() + 10
                chunk = b''
                while b'UFLINUX_START_PAINT_US=' not in chunk:
                    chunk += stream.read()
                    assert b'gdk_frame_timings_throttling_hint' not in chunk, chunk[-2000:]
                    assert time.monotonic() < end, f'{action} did not repaint on remap'
                    time.sleep(.002)
                activate('hide')
                time.sleep(.018)
        assert b'gdk_frame_timings_throttling_hint' not in stream.read()
    wait(lambda: not menu() and not find('Search', 'frame'), 'Launcher stayed open')

def search_text():
    field = find('Search applications and files')
    return field.queryText().getText(0, -1) if field else None

def search(text):
    field = wait(lambda: find('Search applications and files'), 'Search field is missing')
    assert field.queryEditableText().setTextContents(text)
    time.sleep(.3)

# The provider's bus name carries its interface version and its object path does not.
SEARCH_PATH = '/org/uflinux/Search'

def provider_status():
    """What the search provider reports about itself, or None when it is not running."""
    if not search_running():
        return None
    try:
        reply = bus.call_sync('org.uflinux.Search1', SEARCH_PATH, 'org.uflinux.Search1',
                              'Status', GLib.Variant('(s)', ('{"method":"status"}',)),
                              None, Gio.DBusCallFlags.NONE, 30000, None)
    except GLib.GError as error:
        # A provider that cannot answer in time is a provider that is still working,
        # which is the one answer this wait must not treat as a finished crawl.
        return {'busy': True, 'note': str(error), 'roots': [], 'indexes': []}
    return json.loads(reply.unpack()[0])

def provider_search(text):
    """What the provider itself answers for a query, for a failure message."""
    try:
        reply = bus.call_sync('org.uflinux.Search1', SEARCH_PATH, 'org.uflinux.Search1',
                              'SearchFiles',
                              GLib.Variant('(s)', (json.dumps(
                                  {'method': 'search-files', 'text': text}),)),
                              None, Gio.DBusCallFlags.NONE, 30000, None)
        return json.loads(reply.unpack()[0])
    except GLib.GError as error:
        return str(error)

def wait_for_quiet_index(timeout=1800):
    """Wait out the crawl the provider is running, and return its report.

    A query during a crawl is answered from the index as it stood before the crawl,
    which for the first crawl of a session is no index at all, so no amount of
    patience with the entry alone can end this wait. The provider says whether it is
    crawling, which is how long it takes, rather than a guessed number of seconds.
    A provider that has exited reports no crawl, and the next query starts it again.
    The budget is generous because the same crawl also runs on architectures the suite
    reaches through an emulator, where indexing the same files takes many times longer.
    """
    deadline = time.monotonic() + timeout
    quiet = False
    while time.monotonic() < deadline:
        status = provider_status()
        # A crawl the worker has not picked up yet is not in `busy`, so one quiet
        # reading after handing over a crawl says nothing: the report has to be
        # quiet twice, a poll apart, before the wait can end.
        if status is None or not status['busy']:
            if quiet: return status
            quiet = True
        else:
            quiet = False
        time.sleep(.5)
    raise AssertionError('The search provider never finished its crawl')

def reindex():
    """Ask the provider for another crawl, as the file watcher does for a new file."""
    deadline = time.monotonic() + 600
    while True:
        try:
            bus.call_sync('org.uflinux.Search1', SEARCH_PATH, 'org.uflinux.Search1',
                          'Reindex', GLib.Variant('(s)', ('{"method":"reindex"}',)),
                          None, Gio.DBusCallFlags.NONE, 30000, None)
            return
        except GLib.GError:
            # Refused while a crawl holds the writer, so ask again once it lets go.
            assert time.monotonic() < deadline, 'The search provider never took a re-index'
            time.sleep(1)

def search_until(text, name, timeout=300):
    """Type a query, and type it again, until the result appears or None.

    Typing the query again is what a user does while a search fills in, and it is how
    a refreshed index reaches the entry. The budget covers an emulated architecture,
    where reading the accessible tree, and answering the query behind it, both take
    many times longer than on the architecture the suite was written against.
    """
    deadline = time.monotonic() + timeout
    while True:
        search('')
        search(text)
        hit = find(name)
        if hit: return hit
        if time.monotonic() >= deadline: return None
        time.sleep(2)
def close_menu():
    command('uflinux-desktop', '--start-menu')
    wait(lambda: not menu(), 'Super-style toggle failed to close Start')
def panel_click(name):
    # Translate the bottom panel's surface coordinates into output coordinates.
    # A proportional click can land on a different button at another resolution.
    panel = wait(lambda: find('UFlinux panel', 'frame'), 'Taskbar is missing')
    button = wait(lambda: next((a for a in tree(panel) if name_of(a) == name
                                and role_of(a) in ('button', 'push button')), None),
                  f'Taskbar button is missing: {name}')
    x, y, w, h = surface_bounds(button)
    pointer_click(x + w // 2, primary_size()[1] - surface_bounds(panel)[3] + y + h // 2)
def bounds(item):
    rect = item.queryComponent().getExtents(pyatspi.DESKTOP_COORDS)
    return (rect.x, rect.y, rect.width, rect.height)
def surface_bounds(item):
    # GTK reports desktop-relative coordinates as (0,0) for a layer-shell surface,
    # because the client never learns where the compositor placed it. Window
    # coordinates are relative to the surface itself and are the only ones that
    # can compare two widgets of the same window.
    rect = item.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
    return (rect.x, rect.y, rect.width, rect.height)
def menu_rows():
    # Names of visible launcher result rows, in order. A GtkListView row exposes
    # them through its labels, and every result row carries an icon, so requiring
    # an image keeps the "Applications" section headers out of the list.
    frame = wait(menu, 'Start menu disappeared')
    return [[name_of(a) for a in tree(row) if role_of(a) == 'label']
            for row in tree(frame)
            if role_of(row) == 'list item' and any(role_of(c) == 'image' for c in tree(row))]
def assert_row_is_centered(name):
    # A program name must sit at the vertical middle of its row, level with the icon.
    label = wait(lambda: find(name), 'Row %s disappeared' % name)
    row = label
    while row is not None and role_of(row) != 'list item':
        row = row.parent
    assert row is not None, 'No list item contains ' + name
    icon = next((a for a in tree(row) if role_of(a) == 'image'), None)
    assert icon is not None, 'Row %s has no icon' % name
    text = surface_bounds(label); marker = surface_bounds(icon)
    offset = abs((text[1] + text[3] / 2) - (marker[1] + marker[3] / 2))
    assert offset <= 2, '%s is %.1fpx away from the vertical center of its row' % (name, offset)

data = Path(os.environ['XDG_DATA_HOME'])
apps = data / 'applications'; apps.mkdir(parents=True, exist_ok=True)
helpers = data / 'launch helpers'; helpers.mkdir(exist_ok=True)
helper = helpers / 'record-launch'
helper.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$XDG_RUNTIME_DIR/start-launch-args"\n')
helper.chmod(0o755)
marker = Path(os.environ['XDG_RUNTIME_DIR']) / 'start-launch-args'
created = []
def fixture(key, name, extra='', executable=None):
    path = apps / ('uflinux-launcher-test-' + key + '.desktop')
    path.write_text('[Desktop Entry]\nType=Application\nName=' + name + '\nComment=Launch catalog fixture\nKeywords=Unicode;Documents;LaunchProbe;\nIcon=utilities-terminal\nExec=' + (executable or '"' + str(helper) + '" "argument with spaces" %U') + '\n' + extra)
    created.append(path)
fixture('visible', 'UFLinux Fixture Straße')
fixture('typeahead', 'Fifi UFLinux Typeahead Fixture')
fixture('keyboard', '000 UFLinux Keyboard Launch')
fixture('hidden', 'UFLinux Fixture Hidden', 'Hidden=true\n')
fixture('nodisplay', 'UFLinux Fixture NoDisplay', 'NoDisplay=true\n')
fixture('only', 'UFLinux Fixture GNOME', 'OnlyShowIn=GNOME;\n')
fixture('not', 'UFLinux Fixture NotHere', 'NotShowIn=UFlinux;\n')
fixture('try', 'UFLinux Fixture MissingTryExec', 'TryExec=/uflinux-test-does-not-exist\n')
broken = apps / 'org.uflinux.NonexistentFixture.desktop'
broken.write_text('[Desktop Entry]\nType=Application\nName=UFLinux Fixture Broken\nDBusActivatable=true\n')
created.append(broken)
search_file = Path.home() / f'UFLinuxStartSearchFile{os.getpid()}.txt'
search_file.touch()
created.append(search_file)
command('update-desktop-database', str(apps))
try:
    for _ in range(100):
        status = subprocess.check_output(['uflinux-desktop', '--status'], text=True, timeout=10)
        if json.loads(status)['ready']: break
        time.sleep(.05)
    else: raise AssertionError('Resident Start menu was not prepared')
    # Give the headless seat keyboard and pointer capabilities before GTK
    # tries to focus Start. Shift alone leaves the focused application intact.
    command('wtype', '-k', 'Shift_L')
    width, height = primary_size()
    pointer_move(width // 2, height // 2)
    # Take down a provider an earlier test activated. Whether the desktop starts
    # it on its own is what the check after opening Start says.
    stop_search_provider()
    open_menu(search_enabled=False)
    browse = wait(lambda: find('All Applications', 'button') or find('All Applications', 'push button'),
                  'All Applications was missing with search off')
    wait(lambda: browse.getState().contains(pyatspi.STATE_FOCUSED),
         'Start did not focus All Applications with search off')
    command('wtype', '-M', 'ctrl', '-k', 'f', '-m', 'ctrl')
    assert menu() and not search_running(), 'A Ctrl shortcut started Search'
    command('wtype', '-k', 'Return')
    wait(lambda: find('Back to favorites'), 'Keyboard did not open All Applications')
    command('wtype', '-k', 'Home')
    wait(lambda: find('000 UFLinux Keyboard Launch'), 'Catalog did not show the keyboard fixture')
    command('wtype', '-k', 'Return')
    wait(lambda: marker.exists() and marker.read_text() == 'argument with spaces\n',
         'Keyboard did not launch the selected application while search was off')
    wait(lambda: not menu(), 'Launching from All Applications did not close Start')
    marker.unlink()
    (apps / 'uflinux-launcher-test-keyboard.desktop').unlink()
    assert not search_running(), 'Opening Start without search activated its provider'

    command('wtype', '-k', 'Super_L')
    wait(menu, 'Super did not open Start for typing')
    command('wtype', '-k', 'f', '-k', 'i', '-k', 'f', '-k', 'i')
    wait(lambda: find('Search', 'frame') and search_text() == 'fifi',
         'Typing in Start did not put the entire query in taskbar Search')
    wait(lambda: find('Fifi UFLinux Typeahead Fixture'), 'Taskbar Search did not return the typed result')
    command('wtype', '-k', 'Escape')
    wait(lambda: not find('Search', 'frame'), 'Escape did not dismiss Search after the handoff')

    for search_mode in (1, 2):
        set_start_search(False, taskbar_search=search_mode)
        open_menu(search_enabled=False)
        command('wtype', '-k', 'Return')
        wait(lambda: find('Back to favorites'), 'All Applications did not open before typing')
        command('wtype', '-k', 'dead_acute', '-k', 'e')
        wait(lambda: find('Search', 'frame') and search_text() == 'é',
             f'Typing a composed character did not open Search in taskbar mode {search_mode}')
        command('wtype', '-k', 'Escape')
        wait(lambda: not find('Search', 'frame'), 'Escape did not close Search')
    set_start_search(False, taskbar_search=0)

    search_button = wait(lambda: find('Search', 'button') or find('Search', 'push button'),
                         'Taskbar search button did not appear')
    # Switch in place from Start. A real panel click raises the dock in Mutter.
    panel_click('Start')
    wait(menu, 'Start did not open before switching to Search')
    panel_click('Search')
    search_frame = wait(lambda: find('Search', 'frame'), 'Taskbar search did not open')
    wait(search_running, 'Taskbar search did not start its provider on demand')
    button_x, _, button_width, _ = surface_bounds(search_button)
    if button_width == 240:
        field = wait(lambda: find('Search applications and files'), 'Search field missing')
        wait(lambda: surface_bounds(field) == (button_x, surface_bounds(search_frame)[3] - 35, 240, 30),
             'The editable search field did not align with the taskbar pill')
        # With the pointer still over the pill a second click must reach the
        # entry, not toggle the panel button underneath it.
        panel_click('Search')
        command('wtype', '-k', 'f')
        wait(lambda: find('Search', 'frame') and search_text() == 'f',
             'The taskbar covered the editable Search field')
        search('')
    tabs = [wait(lambda: search_tab(name), f'{name} search tab missing')
            for name in ('All', 'Apps', 'Files')]
    widths = [surface_bounds(tab)[2] for tab in tabs]
    assert min(widths) > 0 and max(widths) - min(widths) <= 1, widths
    click(tabs[2])
    wait(lambda: find('Type to search files and folders'), 'Files did not open')
    try:
        set_start_search(False, files=False)
        wait(lambda: not search_tab('Files') and find('Favorites'),
             'Disabling file search did not return to All')
    finally:
        set_start_search(False, files=True)
    wait(lambda: search_tab('Files'), 'Files tab did not return')
    click(wait(lambda: search_tab('Apps'), 'Apps tab missing'))
    wait(lambda: find('All Applications'), 'Apps did not open the catalog')
    wait(lambda: sum(role_of(a) == 'list' and showing(a) for a in tree(search_frame)) == 1,
         'Search should expose a single results list to screen readers')
    command('uflinux-desktop', '--hide')
    wait(lambda: not find('Search', 'frame'), 'Taskbar search did not close')
    command('wtype', '-M', 'logo', '-k', 's', '-m', 'logo')
    wait(lambda: find('Search', 'frame'), 'Super+S did not open dedicated search')
    wait(lambda: search_text() == '', 'Search kept the previous typed query')
    wait(lambda: find('Favorites'), 'Search did not reset the active tab to All')
    command('uflinux-desktop', '--hide')
    wait(lambda: not find('Search', 'frame'), 'Dedicated search did not close')

    check_popup_remap()
    open_menu(search_enabled=False)
    def column_width():
        browse = find('All Applications', 'button') or find('All Applications', 'push button')
        return max(0, surface_bounds(browse)[2]) if browse else None
    expected_width = wait(column_width, 'Start menu column was not allocated')
    set_start_search(True)
    wait(lambda: find('Search applications and files'), 'Enabling search did not update open Start')
    wait(lambda: column_width() == expected_width, 'Enabling search resized the Start menu column')
    # The provider was activated by the taskbar search above and queued a crawl of the
    # home directory then, so the query typed here can arrive while that crawl is still
    # running, and a crawl that walked the home directory before this test created its
    # file can have missed the file. Ask the provider, not the clock, when it is done,
    # and ask for a second crawl before blaming the entry for a miss.
    search(search_file.stem)
    status = wait_for_quiet_index()
    # A quiet provider can still have an index from the previous session.
    # Refresh a confirmed miss before polling the UI for up to five minutes.
    reply = provider_search(search_file.stem)
    if isinstance(reply, dict) and reply.get('total') == 0:
        reindex()
        status = wait_for_quiet_index()
    hit = search_until(search_file.stem, search_file.name)
    assert hit, ('Start search did not show the indexed file: %s' % json.dumps(
        # The provider's own answer separates an index that never held the file from
        # an entry that was not told to ask again.
        {'status': status, 'provider': provider_search(search_file.stem)}, default=str))
    set_start_search(False)
    wait(lambda: not find('Search applications and files') and not find(search_file.name),
         'Disabling search left the entry or its results in Start')
    wait(lambda: column_width() == expected_width, 'Disabling search resized the Start menu column')
    assert menu(), 'Toggling search dismissed Start'
    close_menu()
    set_start_search(True)
    open_menu()
    command('wtype', '-k', 'f')
    wait(lambda: menu() and search_text() == 'f', 'Enabled inline search did not keep typing in Start')
    command('wtype', '-k', 'Escape')
    wait(lambda: search_text() == '', 'Escape did not clear the inline query')
    assert find('Home', 'push button') or find('Home', 'button')
    assert not find('Power mode') and not find('Power settings…')
    click(find('All Applications', 'button') or find('All Applications', 'push button'))
    wait(lambda: find('Back to favorites'), 'Application browser did not open')
    command('wtype', '-k', 'Escape')
    wait(lambda: find('Favorites'), 'Escape did not return to favorites')
    # "launchprobe" is a keyword only the fixture carries, so the shipped catalog
    # cannot add a second row: a keyword match with an earlier name would otherwise
    # take row 0 (results are ranked, then sorted by name) and Return would launch
    # that application instead.
    search('STRASSE launchprobe')
    wait(lambda: find('UFLinux Fixture Straße'), 'Unicode/token search missed the visible fixture')
    assert_row_is_centered('UFLinux Fixture Straße')
    assert not find('UFLinux Fixture Hidden')
    rows = menu_rows()
    assert rows and 'UFLinux Fixture Straße' in rows[0], \
        'Return would activate %r' % (rows[:1],)
    command('wtype', '-k', 'Down')
    command('wtype', '-k', 'Return')
    wait(lambda: marker.exists(), 'GIO did not launch the desktop file')
    # The helper truncates the marker before writing every argument, so on a slow
    # machine the file can exist while it is still half-written. Wait for the
    # content instead of asserting on whatever the first read happened to see.
    wait(lambda: marker.read_text() == 'argument with spaces\n',
         'Exec arguments or %U expansion changed')
    wait(lambda: not menu(), 'Launching an application did not close Start')
    open_menu(); search('UFLinux Fixture')
    wait(lambda: find('UFLinux Fixture Straße'), 'Visible desktop entry disappeared')
    for name in ('Hidden', 'NoDisplay', 'GNOME', 'NotHere', 'MissingTryExec'):
        assert not find('UFLinux Fixture ' + name), 'Desktop visibility policy ignored: ' + name
    # Application-monitor refresh while the popup stays open.
    fixture('added', 'UFLinux Fixture Added')
    wait(lambda: find('UFLinux Fixture Added'), 'New desktop file was not discovered while open')
    search('UFLinux Fixture Broken')
    wait(lambda: find('UFLinux Fixture Broken'), 'Broken launcher fixture is not listed')
    # Hold the reply so a successful spawn cannot hide a wait-for-completion bug.
    pending = []
    interface = Gio.DBusNodeInfo.new_for_xml(
        '<node><interface name="org.freedesktop.Application"><method name="Activate">'
        '<arg type="a{sv}" direction="in"/></method></interface></node>')
    registration = bus.register_object('/org/uflinux/NonexistentFixture', interface.interfaces[0],
                                       lambda *args: pending.append(args[-1]), None, None)
    bus.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
                  'RequestName', GLib.Variant('(su)', ('org.uflinux.NonexistentFixture', 4)),
                  None, 0, 5000, None)
    # Focus the results list as in the successful keyboard launch above.
    command('wtype', '-k', 'Down')
    command('wtype', '-k', 'Return')
    wait(lambda: pending, 'Start never activated the delayed application')
    wait(lambda: not menu(), 'Start waited for the application to reply')
    open_menu()
    pending.pop().return_dbus_error('org.uflinux.Test.Failed', 'Delayed failure')
    bus.unregister_object(registration)
    wait(lambda: any('Could not launch application' in (name_of(a) or '') for a in tree()), 'Missing launch error notification')
    assert menu(), 'A late launch failure closed the reopened menu'
    wait(lambda: find('Favorites'), 'Reopened Start did not reset search')
    # Never actually end a session in this headless build harness.
    shutdown = wait(lambda: find('Shut down', 'button') or find('Shut down', 'push button'), 'Shutdown control missing')
    power = [surface_bounds(launcher_button(name)) for name in ('Suspend', 'Restart', 'Shut down')]
    assert all(w == h == 36 for _, _, w, h in power), power
    assert all(b[0] - a[0] == 44 and a[1] == b[1] for a, b in zip(power, power[1:])), power
    home = wait(lambda: find('Home', 'button') or find('Home', 'push button'), 'Home control missing')
    original_bounds = (bounds(home), bounds(shutdown))
    click(shutdown)
    wait(lambda: find('Cancel', 'push button') or find('Cancel', 'button'), 'Shutdown confirmation missing')
    time.sleep(.2)
    assert (bounds(home), bounds(shutdown)) == original_bounds, 'Confirmation shifted the right column'
    click(find('Cancel', 'push button') or find('Cancel', 'button'))
    wait(lambda: not find('Cancel', 'push button') and not find('Cancel', 'button'), 'Shutdown confirmation did not close')
    assert not launcher_button('Log out') and not launcher_button('Lock')
    open_user_menu()
    screenshot(str(results / 'start-menu-profile.png'))
    command('wtype', '-k', 'Escape')
    wait(lambda: not launcher_button('Log out'), 'Escape did not dismiss the user menu')
    assert menu(), 'Escape dismissed Start along with the user menu'
    wait(lambda: launcher_button('User menu').getState().contains(pyatspi.STATE_FOCUSED),
         'Closing the user menu did not restore profile focus')
    click(open_user_menu())
    cancel = wait(lambda: find('Cancel', 'push button') or find('Cancel', 'button'), 'Logout did not ask for confirmation')
    wait(lambda: cancel.getState().contains(pyatspi.STATE_FOCUSED), 'Log out did not focus Cancel')
    click(cancel)
    wait(lambda: not find('Cancel', 'push button') and not find('Cancel', 'button'), 'Cancel did not dismiss confirmation')
    assert menu(), 'Cancelling logout dismissed the menu'
    assert not Path('/tmp/uflinux-login1-actions.log').read_text(), 'Cancelling an action issued a power request'
    click(open_user_menu())
    wait(lambda: find('Cancel', 'push button') or find('Cancel', 'button'), 'Logout confirmation did not reopen')
    command('wtype', '-k', 'Escape')
    wait(lambda: not find('Cancel', 'push button') and not find('Cancel', 'button'), 'Escape did not cancel confirmation')
    command('wtype', '-k', 'Escape')
    wait(lambda: not menu(), 'Escape did not close the empty menu')
    # Consecutive Escape presses cancel confirmation and close the menu.
    open_menu()
    click(open_user_menu())
    wait(lambda: find('Cancel', 'push button') or find('Cancel', 'button'), 'Logout confirmation missing')
    command('wtype', '-k', 'Escape', '-k', 'Escape')
    wait(lambda: not menu(), 'Rapid Escape presses did not cancel confirmation and close Start')
    # Catalog changes must also be observed while the resident menu is hidden.
    fixture('resident', 'UFLinux Fixture Resident')
    command('update-desktop-database', str(apps))
    open_menu(); search('UFLinux Fixture Resident')
    wait(lambda: find('UFLinux Fixture Resident'), 'Hidden catalog refresh was missed')
    close_menu()
    open_menu(); close_menu()
    # A typed, confirmed request is denied by the private test-bus fixture.
    open_menu()
    restart = wait(lambda: find('Restart', 'button') or find('Restart', 'push button'), 'Restart control missing')
    click(restart)
    confirms = wait(lambda: [a for a in tree() if name_of(a)=='Restart' and role_of(a) in ('button','push button') and a!=restart], 'Restart confirmation missing')
    click(confirms[-1])
    wait(lambda: not menu(), 'Confirmed Restart did not dismiss Start')
    def denial_notification():
        frame = find('Notifications', 'frame')
        if frame:
            labels = [name_of(a) or '' for a in tree(frame) if role_of(a) == 'label']
            return 'Action could not be completed' in labels and any(
                'Fixture denied power operation' in label for label in labels)
    wait(denial_notification, 'Desktop notification did not explain the authorization denial')
    calls = [json.loads(line) for line in Path('/tmp/uflinux-login1-actions.log').read_text().splitlines()]
    assert calls == [{'method':'Reboot','interactive':True}], calls
    # Modifier-only binds must not steal existing combinations.
    command('wtype', '-k', 'Super_L'); wait(menu, 'Left Super did not open Start')
    command('wtype', '-k', 'Super_L'); wait(lambda: not menu(), 'Left Super did not toggle Start closed')
    command('wtype', '-k', 'Super_R'); wait(menu, 'Right Super did not open Start')
    command('wtype', '-k', 'Super_R'); wait(lambda: not menu(), 'Right Super did not toggle Start closed')
    command('wtype', '-M', 'logo', '-k', 'i', '-m', 'logo')
    time.sleep(.3); assert not menu(), 'Super+I incorrectly triggered the modifier-only menu'
    open_menu()
    settings_shortcut = wait(lambda: next((item for item in tree(menu())
        if name_of(item) == 'Settings' and role_of(item) in ('button', 'push button')), None),
        'Settings shortcut is missing from Start')
    click(settings_shortcut)
    wait(lambda: not menu(), 'Settings shortcut did not dismiss Start')
    wait(lambda: find('Settings', 'frame'), 'Settings shortcut did not open Settings')
    command('uflinux-desktop', '--start-menu', '--output', 'Meta-0')
    wait(menu, 'Desktop command did not open Start while Settings is open')
    open_user_menu()
    click(launcher_button('User Settings'))
    wait(lambda: not menu(), 'User Settings did not dismiss Start')
    wait(lambda: find('My Account') and find('Manage'), 'User Settings did not open Users')
    open_menu()
    assert not launcher_button('Log out'), 'Profile menu remained open after dismissing Start'
    command('uflinux-desktop', '--start-menu')
    wait(lambda: not menu(), 'Desktop command did not hide Start')
    command('uflinux-desktop', '--panel', 'network', '--output', 'Meta-0')
    wait(lambda: find('Network', 'frame'), 'Network panel did not appear')
    pointer_click(100, 100)
    wait(lambda: not find('Network', 'frame'), 'Outside click did not dismiss the Network panel')
    for panel, title, control in [('network', 'Network', 'Network Settings…'), ('bluetooth', 'Bluetooth', 'Bluetooth Settings…'), ('sound', 'Sound', 'Sound Settings…'), ('power', 'Power', 'Power Settings…')]:
        command('uflinux-desktop', '--panel', panel, '--output', 'Meta-0')
        frame = wait(lambda: find(title, 'frame'), title + ' panel did not appear')
        wait(lambda: find(control), title + ' control missing')
        snapshot = json.loads(subprocess.check_output(['uflinux-settingsctl', 'status'], text=True))
        def shown(name):
            return any(name_of(a) == name and showing(a) for a in tree(frame))
        if panel == 'network':
            wifi = any(t['kind'] == 'wifi' for t in snapshot['network']['technologies']) or snapshot['network']['wifi_hardware_blocked'] or snapshot['network']['wifi_software_blocked']
            wait(lambda: shown('Wi-Fi') == wifi, 'Wi-Fi visibility did not match the hardware')
            n = snapshot['network']
            powered = any(t['kind'] == 'wifi' and t['powered'] for t in n['technologies'])
            can_scan = (powered and n['available'] and not n['offline'] and not n.get('authentication')
                        and not n['wifi_hardware_blocked'] and not n['wifi_software_blocked'])
            wait(lambda: shown('Scan') == can_scan, 'Wi-Fi scan visibility did not match radio state')
            if can_scan:
                assert shown('More options'), 'Missing Wi-Fi actions menu'
        elif panel == 'bluetooth':
            bt = snapshot['bluetooth']
            wait(lambda: shown('More options') == bt['powered'], 'Bluetooth menu did not match radio state')
            assert any(role_of(a) == 'switch' and showing(a) for a in tree(frame)) == bt['available']
        elif panel == 'sound':
            if not snapshot['audio']['available']:
                assert shown('Audio is unavailable or still starting.')
                assert not shown('Choose output device')
                continue
            # The quick sound panel opens on Output, and GTK
            # prunes a hidden page's accessibles entirely, so the input controls
            # are only reachable after selecting the Input tab. The panel lives
            # in the resident desktop, so switch back afterwards: later tests
            # reopen it and expect the default page.
            def page_tab(label):
                tab = wait(lambda: next((a for a in tree(frame) if name_of(a) == label and role_of(a) in ('page tab', 'toggle button')), None), label + ' tab missing from the sound panel')
                click(tab)
            wait(lambda: shown('Choose output device') == bool(snapshot['audio']['outputs']), 'Output visibility did not match the hardware')
            page_tab('Input')
            wait(lambda: shown('Choose input device') == bool(snapshot['audio']['inputs']), 'Input visibility did not match the hardware')
            page_tab('Output')
        else:
            wait(lambda: shown('Brightness') == bool(snapshot['displays']['brightness']), 'Brightness visibility did not match the hardware')
            wait(lambda: shown('Power mode') == snapshot['power']['available'], 'Power profile visibility did not match availability')
    command('uflinux-desktop', '--panel', 'power', '--output', 'Meta-0')
    wait(lambda: not find('Power', 'frame'), 'Power panel did not toggle closed')
    open_menu()
    command('uflinux-desktop', '--panel', 'network', '--output', 'Meta-0')
    wait(lambda: not menu(), 'Quick settings did not replace Start')
    command('uflinux-desktop', '--panel', 'network', '--output', 'Meta-0')
    open_menu()
    panel_click('External power')
    wait(lambda: find('Power', 'frame'), 'Taskbar power button was blocked by Start')
    assert not menu(), 'Taskbar quick-settings click left Start open'
    command('uflinux-desktop', '--start-menu', '--output', 'Meta-0')
    wait(menu, 'Start did not replace panel')
    command('uflinux-desktop', '--start-menu')
    open_menu()
    screenshot(str(results / 'start-menu.png'))
    # A genuine outside click dismisses the transparent layer.
    pointer_click(900, 80)
    wait(lambda: not menu(), 'Clicking outside the card did not dismiss it')
    # Click the real Start button, then the same point again. The second
    # click is captured by the dismissal layer, without reopening on release.
    panel_click('Start')
    wait(menu, 'Desktop Start button did not open the launcher')
    # Keep both the panel and menu alive past Mutter's default ping timeout.
    # Layer-shell has no pong, so a false timeout drops subsequent pointer focus.
    time.sleep(6)
    assert menu(), 'Start disappeared while waiting for the pointer test'
    panel_click('Start')
    time.sleep(.5); assert not menu(), 'Repeated Start click reopened instead of toggling closed'
    # A rounded button must still accept a click at the physical screen edge.
    pointer_click(0, primary_size()[1] - 1)
    wait(menu, 'The bottom-left pixel missed the Start button')
    close_menu()
    set_start_search(False)
    panel_click('Start')
    wait(menu, 'Start did not open from the taskbar before typing')
    command('wtype', '-k', 'f')
    wait(lambda: find('Search', 'frame') and search_text() == 'f', 'Typing after clicking Start did not open Search')
    command('wtype', '-k', 'Escape')
    wait(lambda: not find('Search', 'frame'), 'Escape did not dismiss Search')
    # The selected monitor disappearing must close its layer immediately.
    hotplug_output(True)
    wait(lambda: 'Meta-1' in [o['name'] for o in compositor_state()['outputs']], 'Virtual monitor was not added')
    command('uflinux-desktop', '--start-menu', '--output', 'Meta-1')
    wait(menu, 'Start did not open on the second output')
    command('wtype', '-k', 'f')
    wait(lambda: find('Search', 'frame') and search_text() == 'f', 'Typing on the second output did not open Search')
    assert json.loads(subprocess.check_output(
        ['uflinux-desktop', '--status'], text=True, timeout=10))['output'] == 'Meta-1'
    set_start_search(True)
    command('uflinux-desktop', '--start-menu', '--output', 'Meta-1')
    wait(menu, 'Start did not reopen on the second output')
    hotplug_output(False)
    wait(lambda: not menu(), 'Start survived removal of its monitor')
    scale(1.25)
    open_menu(); screenshot(str(results / 'start-menu-scaled.png')); close_menu()
    scale(1)
    # Exercise bounded height on a small output, then restore its mode.
    output_size = primary_size()
    mode('640x480')
    open_menu(); screenshot(str(results / 'start-menu-small.png')); close_menu()
    command('uflinux-desktop', '--search', '--output', 'Meta-0')
    wait(lambda: find('Search', 'frame'), 'Compact Search missing')
    click(wait(lambda: search_tab('Apps'), 'Apps filter missing'))
    search('STRASSE launchprobe')
    wait(lambda: find('UFLinux Fixture Straße'), 'Compact application search failed')
    more = wait(lambda: launcher_button('More options'), 'Compact actions missing')
    click_popup_button(find('Search', 'frame'), more)
    wait(lambda: launcher_button('Open'), 'Compact result cannot be opened')
    command('wtype', '-k', 'Escape')
    wait(lambda: not launcher_button('Open'), 'Compact actions did not close')
    assert find('Search', 'frame'), 'Closing compact actions dismissed Search'
    command('uflinux-desktop', '--hide')
    wait(lambda: not find('Search', 'frame'), 'Compact Search stayed open')
    mode('%dx%d' % output_size)
    open_menu()
    assert not find('Files', 'page tab')
    assert not find('Apps', 'page tab')
    close_menu()

    (results / 'start-menu.json').write_text(json.dumps({'gio_launch': True, 'unicode_search': True, 'visibility': True,
        'catalog_refresh': True, 'launch_notifications': True, 'confirmation_cancel': True, 'super_keys': True,
        'outside_click': True, 'panel_toggle': True, 'small_display': True, 'fractional_scaling': True, 'output_removal': True, 'application_browser': True,
        'unified_search': True, 'start_menu_search_opt_in': True, 'type_to_search': True}, indent=2) + '\n')
except BaseException:
    diagnostics(*sys.exc_info())
    sys.excepthook = sys.__excepthook__
    raise
finally:
    try:
        for path in created: path.unlink(missing_ok=True)
        marker.unlink(missing_ok=True)
        if menu(): close_menu()
        set_start_search(False, taskbar_search=0)
        command('uflinux-settings', '--page', 'network')
    finally:
        keyboard.stdin.close()
        try: keyboard.wait(timeout=10)
        except subprocess.TimeoutExpired:
            keyboard.kill(); keyboard.wait(timeout=10)
print('Start menu catalog, GIO launch, search, confirmation, keyboard and pointer interactions passed')
