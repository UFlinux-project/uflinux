#!/usr/bin/env python3
"""Operate real GTK controls over AT-SPI and the private Wayland input protocol."""
import atexit
import json
from compositor_control import emulated, pointer_click as press_at, window as compositor_window
import os
from pathlib import Path
import select
import subprocess
import time
import pyatspi
from gi.repository import Gio,GLib
try:
    # Gio.DesktopAppInfo moved to GioUnix and is deprecated in newer GI
    # introspection data; fall back on older glib where GioUnix is absent.
    from gi.repository import GioUnix
    DesktopAppInfo = GioUnix.DesktopAppInfo
except ImportError:
    DesktopAppInfo = Gio.DesktopAppInfo

# One virtual keyboard for the whole run, attached before the first key and
# detached at the end. A keyboard that lives for one keypress, the way `wtype`
# makes it, takes the seat's keyboard with it when it goes away, and a compositor
# that drops the keyboard focus with the device does not hand it back when the
# next device appears: a shortcut pressed later then lands on a window that has
# no keyboard to press it with. The PowerPC run of one release build lost its
# Ctrl+F that way, with the seat announcing pointer-only capability in the
# desktop log seconds before the assertion, and a compositor that clears the
# focus on purpose when a virtual keyboard disconnects needs no slow
# architecture to do the same.
keyboard=subprocess.Popen(['/tmp/uflinux-ui-driver/keyboard-driver'],
    stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,bufsize=1)
def keyboard_reply():
    assert select.select([keyboard.stdout],[],[],20)[0],'Virtual keyboard timed out'
    return keyboard.stdout.readline()
assert keyboard_reply()=='ready\n','Virtual keyboard did not initialize'
def close_keyboard():
    try:
        keyboard.stdin.close()
        keyboard.wait(timeout=10)
    except Exception:
        keyboard.kill(); keyboard.wait(timeout=10)
atexit.register(close_keyboard)
# What one step of driving the interface is allowed to take. A pointer command sets up a
# RemoteDesktop and a ScreenCast session, records a monitor and starts a PipeWire sink
# before it moves anything, and the interface is read over the accessibility bus; all of
# that is the same work as on a machine, done through an emulator as well on the two
# architectures compiled under qemu-user TCG, as `emulated` from the shared driver says.
# The patience is the architecture's, as the other checks of this suite already concede.
step_timeout = 120 if emulated else 15
wait_rounds = 800 if emulated else 80


def command(*args):
    if args[0]=='wtype':
        # Keep the device attached across popups and focus changes: see the
        # comment on `keyboard`. Only the options this test uses are translated.
        index=1
        while index<len(args):
            option=args[index]; index+=1
            if option=='-s':
                time.sleep(int(args[index])/1000); index+=1; continue
            value=args[index]; index+=1
            if option=='-k': request='key '+value
            elif option in ('-M','-m'): request='mod '+value+(' 1' if option=='-M' else ' 0')
            else: raise AssertionError('Unsupported keyboard option: '+option)
            keyboard.stdin.write(request+'\n'); keyboard.stdin.flush()
            assert keyboard_reply()=='ok\n','Virtual keyboard request failed: '+request
        return
    subprocess.run(args,check=True,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,timeout=step_timeout)
def state(): return json.loads(subprocess.check_output(['uflinux-settingsctl','status'],text=True,timeout=step_timeout))
def wait(predicate,description):
    # A description can be a function, which is only called when the wait fails:
    # a probe of what the interface looks like has to run then, not before the
    # controls had a chance to appear.
    for _ in range(wait_rounds):
        while GLib.MainContext.default().pending(): GLib.MainContext.default().iteration(False)
        try:
            value=predicate()
            if value:return value
        except (RuntimeError,LookupError,AttributeError,GLib.GError):pass
        time.sleep(.05)
    raise AssertionError(description() if callable(description) else description)
def tree():
    root=pyatspi.Registry.getDesktop(0)
    queue=[a for a in root if a.name=='uflinux-settings']
    result=[]
    while queue:
        a=queue.pop()
        # A resident client can destroy an accessible between reading a child
        # list and querying it; treat atspi_error "Object does not exist" as a
        # node that is simply gone.
        try:
            a.getRoleName()
        except GLib.GError:
            continue
        result.append(a)
        try:queue.extend([c for c in a if c])
        except Exception:pass
        assert len(result)<2000,'Unbounded accessible tree'
    return result
def find(name,role=None):
    return next((a for a in tree() if a.name==name and (not role or a.getRoleName()==role)),None)
def click(a):
    action=a.queryAction()
    assert action.nActions, 'Control has no keyboard/accessibility action: '+a.name
    assert action.doAction(0)
def control_in(node,roles):
    # The control inside a row, however deep the widget set nests it.
    queue=[node]
    while queue:
        a=queue.pop()
        if a.getRoleName() in roles:return a
        queue.extend([c for c in a if c])
    return None
def control_for(name,roles):
    # The control a row is for, whichever backend drew it. A row of hand-built
    # GTK is a box whose label child carries the title, with the control beside
    # that label, so the search descends from the label's parent. A libadwaita
    # preference row carries its own title, and a combo row *is* the combo box:
    # its picker has no node below the title, so the named node itself is
    # checked first and the search then climbs through the row's ancestors.
    nodes=tree()
    for a in nodes:
        if a.name==name and a.getRoleName() in roles:return a
    label=next((a for a in nodes if a.name==name and a.getRoleName()=='label'),None)
    node=label.parent if label is not None else None
    while node is not None:
        found=control_in(node,roles)
        if found is not None:return found
        node=getattr(node,'parent',None)
    return None
def sheet(name):
    # A sheet is its own window in the desktop shell's copy of these pages and a
    # dialog node inside the frame in the libadwaita one.
    return next((a for a in tree() if a.name==name
                 and a.getRoleName() in ('frame','dialog')),None)
current=['network']
def page(name):
    command('uflinux-settings','--page',name);current[0]=name;time.sleep(.2)
def network_tabs():
    # A network tab exists exactly when its technology or subsystem is
    # available (see tabs() in pages/network.rs), so derive the expected set
    # from the published daemon state instead of hardcoding a layout the
    # connman fixture may not provide (it exposes wifi only).
    s=state();n=s['network'];kinds={t['kind'] for t in n['technologies']}
    labels=[]
    if 'wifi' in kinds or n['wifi_hardware_blocked'] or n['wifi_software_blocked']:labels.append('Wi-Fi')
    if 'ethernet' in kinds:labels.append('Ethernet')
    if s['vpn']['available'] or s['vpn']['activatable']:labels.append('VPN')
    return labels
def diagnostics():
    try:
        snapshot=state()
    except Exception as error:
        return json.dumps({'status failed':repr(error)})
    try:
        nodes=sorted({(a.getRoleName(),a.name) for a in tree()})
    except Exception as error:
        nodes='tree failed: '+repr(error)
    # Which applications the accessibility bus reports, because a press that lands on a
    # window other than the one under test looks exactly like a press that did nothing,
    # and a session that gained an overlay or switched its display off under the check
    # shows here before it shows anywhere else.
    try:
        apps=sorted(a.name for a in pyatspi.Registry.getDesktop(0))
    except Exception as error:
        apps='desktop failed: '+repr(error)
    return json.dumps({'network':snapshot.get('network'),'displays':snapshot.get('displays'),
                       'apps':apps,'atspi':nodes})
def focused():
    # Which controls the keyboard is pointed at right now. A key that changes nothing
    # is usually a key that reached a widget other than the one the step means to press
    # it on, or one that reached nothing at all between two handovers of the focus, and
    # a step that fails without saying which of those it was cannot be told apart from
    # a control that is broken.
    try:
        return sorted({(a.getRoleName(),a.name) for a in tree()
                       if a.getState().contains(pyatspi.STATE_FOCUSED)})
    except Exception as error:
        return [('tree failed',repr(error))]

compositor_window('focus', app_id='org.uflinux.Settings')

compositor_window('maximize', app_id='org.uflinux.Settings')
time.sleep(.3)
# Every page tab must be a visible control, and switching tabs must not resize
# the window (the stack keeps one homogeneous size request).
def tab(label):
    # AdwInlineViewSwitcher exposes its buttons as AT-SPI page tabs.
    # A transient session-bus failure can also leave the resident UI
    # on its empty startup snapshot with no Changed to recover it, so
    # re-activate the page and ask the daemon to re-publish between rounds,
    # and dump the daemon state plus the AT-SPI tree on failure.
    for _ in range(10):
        for _ in range(20):
            while GLib.MainContext.default().pending(): GLib.MainContext.default().iteration(False)
            try:
                found=next((a for a in tree() if a.name==label and a.getRoleName()=='page tab'),None)
                if found:return found
            except (RuntimeError,LookupError,AttributeError,GLib.GError):pass
            time.sleep(.05)
        page(current[0])
        subprocess.run(['uflinux-settingsctl','request'],input='{"action":"refresh"}',text=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=15)
    raise AssertionError('Missing '+label+' tab: '+diagnostics())
def window_size():
    frame=next(a for a in tree() if a.getRoleName()=='frame')
    return frame.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
page('network')
# Search stays visible at the default window width.
search=wait(lambda:find('Search settings'),'The sidebar search field is missing')
assert search.getRoleName() in ('entry','text'),'Sidebar search has an unexpected role: '+search.getRoleName()
assert search.getState().contains(pyatspi.STATE_SHOWING),'Sidebar search is not visible'
assert not [a for a in tree() if 'Show or hide settings navigation' in (a.name, a.description)], \
    'The removed sidebar toggle is still present'

def sidebar_row(label):
    for node in tree():
        if node.name == label and node.getState().contains(pyatspi.STATE_SHOWING):
            while node is not None and node.getRoleName() != 'list item':
                node = node.parent
            if node is not None:
                return node
    return None

def date_page_shown():
    row = sidebar_row('Date & Time')
    return (row is not None and row.getState().contains(pyatspi.STATE_SELECTED)
            and find('Manual date and time') is not None)

def pointer_click(node,shown,description,tries=5):
    """Press a row with the virtual pointer until the press has an effect.

    An AdwActionRow offers no AT-SPI action, so the only way to open one is a click at
    its measured centre, and a compositor running under emulation can drop that click.
    One dropped click is one dead end, so measure the row again and press it again: an
    attempt either reveals what it was for or leaves the row as it was.
    """
    for attempt in range(tries):
        rect=node.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
        press_at(rect.x+rect.width//2, rect.y+rect.height//2)
        try: return wait(shown,description)
        except AssertionError:
            if attempt==tries-1: raise

date_row = wait(lambda: sidebar_row('Date & Time'), 'The Date & Time sidebar label is missing')
# AdwSidebar exposes selection but no AT-SPI action on the row.
pointer_click(date_row, date_page_shown, lambda: 'Clicking Date & Time did not open its page '+diagnostics())
assert any(node.name == 'Date & Time' and node.getRoleName() == 'grouping'
           and node.getState().contains(pyatspi.STATE_SHOWING) for node in tree()), \
    'The Date & Time page heading is missing'
def unchanged_apply(name):
    button = wait(lambda: next((a for a in tree() if a.name in ('Apply', name)
                                and a.getRoleName() in ('button', 'push button')
                                and a.getState().contains(pyatspi.STATE_SHOWING)), None),
                  'Missing '+name)
    assert not button.getState().contains(pyatspi.STATE_SENSITIVE), name+' enabled without a change'

unchanged_apply('Apply time zone')
page('power')
unchanged_apply('Apply power button settings')
page('network')
def search_focused():
    for _ in range(40):
        while GLib.MainContext.default().pending(): GLib.MainContext.default().iteration(False)
        try:
            if search.getState().contains(pyatspi.STATE_FOCUSED): return True
        except (RuntimeError,LookupError,AttributeError,GLib.GError): pass
        time.sleep(.05)
    return False
def search_for(text, result):
    # Ctrl+F is a window shortcut, so it reaches the search field only while the
    # settings window holds the keyboard, and a test that runs for minutes can
    # lose that on the way here, to a portal dialog or to the compositor dropping
    # focus when an input device disappears. The PowerPC run of one release build
    # stopped on this line with no node focused anywhere, so the precondition is
    # put back before every round, the shortcut gets three rounds instead of one,
    # and the daemon state and the accessible tree are dumped when it still fails.
    for attempt in range(3):
        compositor_window('focus', app_id='org.uflinux.Settings')
        command('wtype','-M','ctrl','-k','f','-m','ctrl')
        if search_focused(): break
        if attempt == 2:
            raise AssertionError('Ctrl+F did not focus search: '+diagnostics())
    assert search.queryEditableText().setTextContents(text)
    # Cached content pages can expose the same label before the debounced
    # search has populated its list. Enter needs the visible, selected hit.
    def result_ready():
        if result == 'No Results':
            return any(a.name == result and a.getState().contains(pyatspi.STATE_SHOWING)
                       for a in tree())
        row = sidebar_row(result)
        return row is not None and row.getState().contains(pyatspi.STATE_SELECTED)
    wait(result_ready, lambda:'Search did not select '+result+' '+diagnostics())
    compositor_window('focus', app_id='org.uflinux.Settings')
    assert search_focused(), 'Search lost keyboard focus: '+diagnostics()

search_for('clock','Automatic date and time')
assert find('Connections') is not None, 'Typing changed the current page'
command('wtype','-k','Return')
wait(date_page_shown, lambda:'Activating clock did not select Date & Time '+diagnostics())
search_for('xyzzy','No Results')
command('wtype','-k','Escape')
wait(date_page_shown, 'Escape did not restore the page list')
search_for('sleep','Inactivity')
command('wtype','-k','Return')
wait(lambda:find('Plugged in','grouping'), lambda:'Inactivity subpage did not open '+diagnostics())
unchanged_apply('Apply inactivity settings')
def jump_to(query, result, target):
    # One search round trip: the page list is left behind, the query is typed, and the
    # highlighted hit is activated. The destination takes the keyboard some frames later,
    # which is why the delay step below can ask for the trip again.
    page('network')
    search_for(query, result)
    command('wtype','-k','Return')
    wait(lambda:find(target) and not search.getState().contains(pyatspi.STATE_FOCUSED),
         lambda:'Search did not reveal '+target+diagnostics())
for query, result, target in [
    ('window previews', 'Window previews', 'Window previews'),
    ('flash', 'Flash screen when capturing', 'Flash screen when capturing'),
    ('delay', 'Delay before capture', 'Screenshots'),
    ('capture target', 'Capture target', 'Capture target'),
]:
    jump_to(query, result, target)
    if query == 'window previews':
        initial = state()['appearance']['window_previews']
        for expected in (not initial, initial):
            # The search destination receives focus and scrolls into view
            # on a later frame. Wait for the switch before injecting a key.
            # A second activation is safe only when the daemon still reports
            # the old value and the row has finished updating.
            def preview_switch():
                node = control_for(target, ('switch', 'check box', 'toggle button'))
                if node is None:
                    return None
                flags = node.getState()
                if flags.contains(pyatspi.STATE_SHOWING) and flags.contains(pyatspi.STATE_SENSITIVE):
                    return node
            def preview_changed():
                return state()['appearance']['window_previews'] == expected
            for attempt in range(3):
                switch = wait(preview_switch, 'Missing visible preview switch')
                if preview_changed():
                    break
                if switch.getState().contains(pyatspi.STATE_FOCUSED):
                    command('wtype', '-k', 'space')
                elif switch.queryAction().nActions:
                    click(switch)
                else:
                    output = next(o for o in state()['displays']['outputs'] if o['enabled'])
                    bounds = switch.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
                    assert bounds.width > 0 and bounds.height > 0, 'Unallocated preview switch'
                    x, y = str(bounds.x + bounds.width // 2), str(bounds.y + bounds.height // 2)
                    command('/tmp/uflinux-ui-driver/pointer-driver', x, y, x, y,
                            str(int(output['current']['width'] / output['scale'])),
                            str(int(output['current']['height'] / output['scale'])))
                try:
                    wait(preview_changed, 'Window previews did not reach the daemon')
                    break
                except AssertionError:
                    if attempt == 2:
                        raise
                    compositor_window('focus', app_id='org.uflinux.Settings')
                    time.sleep(.5)
            assert preview_changed(), 'Window previews reverted before persistence'
            config = Path(os.environ['XDG_CONFIG_HOME'], 'uflinux/appearance.json').read_text()
            assert json.loads(config)['window_previews'] == expected
    if query == 'delay':
        # Some libadwaita versions omit SpinRow from the accessibility tree.
        # Verify focus by editing it with the keyboard and restoring the value.
        delay = state()['screen_capture']['delay_seconds']
        step = 1 if delay < 30 else -1
        # The destination of a search takes the keyboard on a later frame than the one on
        # which the entry gives it up, and a machine built through an emulator can stretch
        # that gap past the length of a keystroke, so the press is repeated while the value
        # has not moved at all: a reply that is merely slow is then not mistaken for a
        # second step. Nothing here can be waited for instead. The row is not in the tree,
        # which is why this step reads the daemon at all, and the compositor reports the
        # focused window, not the focused widget, so the value is the only answer to
        # whether the key landed. The first round is the press this step has always made,
        # and a failure prints the whole tree because the empty answer below is itself the
        # clue: it says the window had no focus to give, not that the wrong widget held it.
        for attempt in range(3):
            command('wtype', '-k', 'Up' if step == 1 else 'Down')
            try:
                wait(lambda: state()['screen_capture']['delay_seconds'] == delay + step,
                     lambda: 'Delay result did not focus the spin control: focused='
                             + json.dumps(focused()) + diagnostics())
                break
            except AssertionError:
                moved = state()['screen_capture']['delay_seconds']
                if moved == delay + step:
                    break  # The reply arrived in the moment between the last round and this one.
                if moved != delay or attempt == 2:
                    raise
                # Ask for the destination's focus again: first by handing the window back
                # the keyboard it may have lost on the way, then by making the trip again,
                # since the trip is what runs the frame callback that takes the focus.
                if attempt:
                    jump_to(query, result, target)
                else:
                    compositor_window('focus', app_id='org.uflinux.Settings')
                time.sleep(2 if emulated else .5)
        command('wtype', '-k', 'Down' if step == 1 else 'Up')
        wait(lambda: state()['screen_capture']['delay_seconds'] == delay, 'Delay was not restored')
search_for('codec','Codecs')
command('wtype','-k','Down','-s','100','-k','Return')
wait(lambda:find('Video quality'), 'Second codec result did not reach Screen Capture')
search_for('microphone','Microphone')
command('wtype','-k','Return')
wait(lambda:sidebar_row('Sound') and sidebar_row('Sound').getState().contains(pyatspi.STATE_SELECTED)
     and find('Mute microphone'), 'Search did not reveal the Input tab')
page('network')
page('datetime')
wait(date_page_shown, '--page datetime did not select Date & Time')
page('network')

sizes=[window_size()]
for label in network_tabs():
    click(tab(label));sizes.append(window_size())
assert len(set((s.width,s.height) for s in sizes))==1,'Network tabs changed the window size'
page('audio')
for label in ('Output','Input'):
    tab(label)
page('displays')
canvas=wait(lambda:find('Display layout'),'The layout preview must have an accessible name')
outputs=state()['displays']['outputs']
first=next(o for o in outputs if o['enabled'])
position=wait(lambda:find('Position','list item'),'Missing Position expander')
assert not any(a.name.startswith(('Horizontal position','Vertical position','Drag displays to arrange'))
               for a in tree() if a.getState().contains(pyatspi.STATE_SHOWING))
scale=wait(lambda:find('Scale','slider'),'Missing stepped Scale slider')
output=outputs[0]
if output.get('mode_scales'):
    index=next(i for i,mode in enumerate(output['modes'])
               if all(mode[k]==output['current'][k] for k in ('width','height','refresh')))
    stops=output['mode_scales'][index]['variable' if output['adaptive_sync'] else 'fixed']
else:
    stops=sorted({step/4 for step in range(2,17)} | {output['scale']})
assert scale.queryValue().maximumValue==len(stops)-1, 'Scale has unadvertised stops'
percent=f"{outputs[0]['scale']*100:.2f}".rstrip('0').rstrip('.')+'%'
assert scale.queryValue().currentValue==stops.index(outputs[0]['scale']) and find(percent,'label'), \
    'Scale must show the current percentage at its matching stop'
if output['adaptive_sync_control']:
    assert find('Variable refresh rate','switch'), 'VRR must be a switch'
else:
    assert find('Variable refresh rate') is None, 'Unsupported display offered VRR'
assert find('High dynamic range (HDR)'), 'Missing HDR status'
assert bool(find('High dynamic range (HDR)','switch')) == output['hdr_control']
width=max(o['x']+o['current']['width']/o['scale'] for o in outputs if o['enabled'])
height=max(o['y']+o['current']['height']/o['scale'] for o in outputs if o['enabled'])
driver=str(Path('/tmp/uflinux-ui-driver/pointer-driver'))
# The expander's header is an AdwActionRow without an AT-SPI click action.
field=pointer_click(position,lambda:find('Horizontal position · '+first['name'],'spin button'),
                    lambda:'Horizontal position is unavailable: '+diagnostics())
assert find('Vertical position · '+first['name'],'spin button')
before=field.queryValue().currentValue
# The frame contains the fitted layout; choose a point within its first monitor.
rect=canvas.queryComponent().getExtents(pyatspi.WINDOW_COORDS)
factor=min((rect.width-24)/width,(rect.height-24)/height)
x=int(rect.x+(rect.width-width*factor)/2+(first['x']+first['current']['width']/first['scale']*.3)*factor)
y=int(rect.y+(rect.height-height*factor)/2+(first['y']+first['current']['height']/first['scale']*.4)*factor)
command(driver,str(x),str(y),str(x+30),str(y+8),str(int(width)),str(int(height)))
wait(lambda:field.queryValue().currentValue!=before,'Dragging did not update the numeric position control')
# Mutter puts the top-left display at the origin after a layout change.
new_x=int(field.queryValue().currentValue) if len(outputs)>1 else 0
click(find('Apply display settings','button'))
wait(lambda:state()['displays']['pending'],'Dragging was not applied')
wait(lambda:next(o['x'] for o in state()['displays']['outputs'] if o['name']==first['name'])==new_x,'Numeric field and applied layout differ')
click(wait(lambda:find('Revert','button'),'Missing display confirmation dialog'))
wait(lambda:state()['displays']['pending'] is None,'Display revert did not finish')
wait(lambda:sheet('Keep these display settings?') is None,'Display confirmation dialog did not close')
time.sleep(.3)

# Install two harmless fixture applications, preserving a third association.
applications=Path(os.environ['XDG_DATA_HOME'])/'applications';applications.mkdir(parents=True,exist_ok=True)
for name in ('A','B'):
    (applications/('uflinux-test-'+name+'.desktop')).write_text('[Desktop Entry]\nType=Application\nName=UFLinux Test '+name+'\nExec=/bin/true %U\nMimeType=x-scheme-handler/http;x-scheme-handler/https;application/x-uflinux-unrelated;\n')
command('update-desktop-database',str(applications))
a=DesktopAppInfo.new('uflinux-test-A.desktop')
assert a and a.set_as_default_for_type('x-scheme-handler/http')
assert a.set_as_default_for_type('application/x-uflinux-unrelated')
page('default-apps')
combo=wait(lambda:control_for('Web browser',('combo box',)),
           lambda:'The browser row has no picker: '+diagnostics())
picker=control_in(combo,('toggle button','button','push button'))
if picker is None:
    # A hand-built picker is a combo box with a toggle button inside it. A
    # libadwaita one is a list box row: nothing button-shaped inside it, and no
    # AT-SPI action on it either, so the probe presses it with the virtual
    # pointer, the way a user does.
    pointer_click(combo,lambda:find('UFLinux Test B','label'),'The browser dropdown did not open')
else:
    click(picker)
wait(lambda:find('UFLinux Test B','label'),'The browser dropdown did not open')
target=find('UFLinux Test B','label')
while target.getRoleName()!='list item':
    target=target.parent
    assert target is not None, 'The browser item is outside the dropdown list'
wait(lambda:target.getState().contains(pyatspi.STATE_SHOWING),'Browser choice is not visible')
# Filter the searchable picker before committing a choice. On Wayland a
# virtual keyboard can move focus to the popup before the first row.
entry=wait(lambda:next((node for node in tree() if node.getRoleName()=='entry'
                        and node.name!='Search settings'
                        and node.getState().contains(pyatspi.STATE_SHOWING)),None),
           'Missing browser picker search')
assert entry.queryEditableText().setTextContents('UFLinux Test B')
wait(lambda:not any(node.name=='UFLinux Test A' and node.getRoleName()=='label'
                    and node.getState().contains(pyatspi.STATE_SHOWING)
                    and node.parent.getRoleName()=='list item' for node in tree()),
     'The picker did not filter the browser list')
command('wtype','-s','300','-k','Down','-s','150','-k','Down','-s','150','-k','Return')
wait(lambda:(Gio.AppInfo.get_default_for_type('x-scheme-handler/http',False).get_id()=='uflinux-test-B.desktop'),'The browser selection was not saved through GIO')
# One write covers both schemes, but this process reads them through its own cache of
# application information, which is refreshed by a signal rather than by the write.
wait(lambda:(Gio.AppInfo.get_default_for_type('x-scheme-handler/https',False).get_id()=='uflinux-test-B.desktop'),'The browser selection did not cover the https handler')
wait(lambda:(Gio.AppInfo.get_default_for_type('application/x-uflinux-unrelated',False).get_id()=='uflinux-test-A.desktop'),'An unrelated association was not preserved')
print('GTK display drag/numeric synchronization, apply/revert and default-app association preservation passed')

# The Performance page is the eleventh page. Its switch is deliberately not
# clicked here: writing the boot entries asks for administrator authorization,
# and this harness has no polkit agent (see settings-performance-vm.py, which
# runs with one). The page must still render its controls and its state line,
# and joining the shared page frame must not resize the window.
before=window_size()
page('performance')
switch=wait(lambda:control_for('Workarounds for CPU vulnerabilities',
                               ('switch','toggle button','check box')),
            lambda:'Mitigations row has no control: '+diagnostics())
assert wait(lambda:any('Configured:' in (a.name or '') for a in tree() if a.getRoleName()=='label'),
            'The page never reports what the boot entries are configured to do')
assert window_size()==before,'The Performance page changed the window size'
