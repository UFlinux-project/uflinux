"""Exercise the headless compositor with real Wayland buffers and virtual input."""
import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk

Gtk.init()
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
shell = "org.uflinux.Compositor1"
remote = "org.gnome.Mutter.RemoteDesktop"


def call(method, signature="", *args, dest=shell, path="/org/uflinux/Compositor1", interface=shell):
    params = GLib.Variant(signature, args) if signature else None
    return bus.call_sync(dest, path, interface, method, params, None,
                         Gio.DBusCallFlags.NO_AUTO_START, 5000, None).unpack()


def render(ms=120):
    loop = GLib.MainLoop()
    GLib.timeout_add(ms, loop.quit)
    loop.run()


def wait_for(predicate):
    for _ in range(100):
        render(30)
        if predicate():
            return
    raise RuntimeError(f"Unexpected desktop state {call('TestState')} {call('ListWindows')}")


def action(name, window=0):
    call("WindowAction", "(ts)", window, name)
    render()


call("Configure", "(a{su})", {"motion": 1, "themed": 1, "speed": 2, "priority": 0})
call("Preferences", "(bbuuuaa(iiii))", True, False, 0, 200, 4,
     [[(0, 0, 6000, 12000), (6000, 0, 12000, 12000)],
      [(0, 0, 6000, 12000), (6000, 0, 12000, 6000), (6000, 6000, 12000, 12000)]])

# Upload a wallpaper-sized image through a normal client. Shell privileges stay
# restricted to the installed desktop, which is built in a separate package.
image = Gtk.Window(title="Background", decorated=False)
image.set_default_size(1280, 720)
pixels = GLib.Bytes.new(bytes((48, 96, 144, 255)) * (1280 * 720))
texture = Gdk.MemoryTexture.new(1280, 720, Gdk.MemoryFormat.B8G8R8A8_PREMULTIPLIED, pixels, 1280 * 4)
image.set_child(Gtk.Picture.new_for_paintable(texture))
image.present()
wait_for(lambda: len(call("ListWindows")[0]) == 1)
render()
image.destroy()
wait_for(lambda: not call("ListWindows")[0])

# The desktop owns the overview. Receive its activation on the private
# training bus so we can check the compositor forwarded the active output.
requests = []
desktop = Gio.SimpleActionGroup.new()
overview = Gio.SimpleAction.new("overview", GLib.VariantType.new("s"))
overview.connect("activate", lambda _, output: requests.append(output.get_string()))
desktop.add_action(overview)
bus.export_action_group("/org/uflinux/Desktop", desktop)
call("RequestName", "(su)", "org.uflinux.Desktop", 4, dest="org.freedesktop.DBus",
     path="/org/freedesktop/DBus", interface="org.freedesktop.DBus")

windows = []
for i in range(4):
    window = Gtk.Window(title=f"Editor {i}", decorated=False)
    window.set_default_size(420, 270)
    window.set_child(Gtk.Label(label=f"Document {i}"))
    window.present()
    windows.append(window)
wait_for(lambda: len(call("ListWindows")[0]) == len(windows))
ids = {row[2]: row[0] for row in call("ListWindows")[0]}
for i, window in enumerate(windows):
    target = ids[window.get_title()]
    action("focus", target)
    window.set_default_size(520 + 48 * i, 320 + 32 * i)
    render()
    action("minimize", target)
    action("restore", target)
    action("focus", target)
    action("overview")
    wait_for(lambda: requests)
    if requests.pop() != call("TestState")[0][0][0]:
        raise RuntimeError("overview requested on the wrong output")
    action("snap")
    if not call("TestState")[4]:
        raise RuntimeError("snap failed to open")
    action("snap")

# A keyboard-only session needs no PipeWire daemon.
session, = call("CreateSession", dest=remote, path="/org/gnome/Mutter/RemoteDesktop", interface=remote)


def input_call(method, signature="", *args):
    call(method, signature, *args, dest=remote, path=session, interface=remote + ".Session")


input_call("Start")
for direction in (Gdk.KEY_Right, Gdk.KEY_Left):
    keys = [Gdk.KEY_Super_L, Gdk.KEY_Control_L, Gdk.KEY_Shift_L, direction]
    for pressed in (True, False):
        for key in keys if pressed else reversed(keys):
            input_call("NotifyKeyboardKeysym", "(ub)", key, pressed)
    render()
    workspace = int(direction == Gdk.KEY_Right)
    wait_for(lambda: target in call("TestState")[1][workspace])
input_call("Stop")

action("show-desktop")
action("show-desktop")
for size, count in [((1024, 768), 2), ((0, 0), 1)]:
    call("TestOutput", "(uu)", *size)
    wait_for(lambda: len(call("TestState")[0]) == count)
    render()
for size in ((1440, 900), (1280, 720)):
    call("ResizeVirtual", "(uu)", *size)
    wait_for(lambda: call("TestState")[0][0][4:6] == size)
    render()
for window in windows:
    window.destroy()
    render()
wait_for(lambda: not call("ListWindows")[0])
