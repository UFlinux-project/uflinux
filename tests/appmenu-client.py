"""A native Wayland DBusMenu test client with a lazy submenu."""
import ctypes
import os
import sys

import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gio, GLib, Gtk

XML = """<node><interface name="com.canonical.dbusmenu">
<method name="AboutToShow"><arg type="i"/><arg direction="out" type="b"/></method>
<method name="GetLayout"><arg type="i"/><arg type="i"/><arg type="as"/>
<arg direction="out" type="u"/><arg direction="out" type="(ia{sv}av)"/></method>
<method name="Event"><arg type="i"/><arg type="s"/><arg type="v"/><arg type="u"/></method>
</interface></node>"""
V = GLib.Variant
loaded = False


def item(number, label, children=(), **props):
    return V("(ia{sv}av)", (number, dict(props, label=V("s", label)), list(children)))


def request(bus, sender, path, interface, method, params, invocation):
    global loaded
    index = params.unpack()[0]
    print(method, index, flush=True)
    if method == "AboutToShow":
        changed = index == 1 and not loaded
        loaded |= changed
        invocation.return_value(V("(b)", (changed,)))
    elif method == "Event":
        invocation.return_value(None)
    else:
        entries = [
            item(2, "_Run" if loaded else "Loading", shortcut=V("aas", [["Control", "r"]])),
            item(3, "Disabled", enabled=V("b", False)),
            item(4, "Hidden", visible=V("b", False)),
            item(5, "", type=V("s", "separator")),
            item(6, "Checked", **{"toggle-type": V("s", "checkmark"), "toggle-state": V("i", 1)}),
            item(7, "Choice", **{"toggle-type": V("s", "radio"), "toggle-state": V("i", 1)}),
            item(8, "Nested", [item(9, "Child")]),
        ]
        headings = [item(1, "_File", entries)]
        headings.extend(item(x, "Menu %d" % x, [item(x+100, "Action")]) for x in range(10, 23))
        invocation.return_value(V("(u(ia{sv}av))", (1, (0, {}, headings))))


def activate(app):
    window = Gtk.ApplicationWindow(application=app, title="Menu test")
    window.set_default_size(420, 320)
    settings = Gtk.Settings.get_default()

    def changed(*args):
        print("shell", settings.get_property("gtk-shell-shows-menubar"), flush=True)

    settings.connect("notify::gtk-shell-shows-menubar", changed)
    changed()
    action = Gio.SimpleAction.new("demo", None)
    action.connect("activate", lambda *args: print("activated", flush=True))
    window.add_action(action)
    file_menu = Gio.Menu.new()
    file_menu.append("Run action", "win.demo")
    menu = Gio.Menu.new()
    menu.append_submenu("_File", file_menu)
    app.set_menubar(menu)
    window.present()


if sys.argv[1:] == ["gtk"]:
    app = Gtk.Application(application_id="org.example.GateTest")
    app.connect("activate", activate)
    sys.exit(app.run(sys.argv[:1]))

Gtk.init()
window = Gtk.Window(title="Editor")
window.set_default_size(420, 320)
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
bus.register_object("/Menu", Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], request)
window.present()
bridge = ctypes.CDLL(os.environ["APPMENU_BRIDGE"])
bridge.publish.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
bridge.publish.restype = None
bridge.publish(hash(window.get_surface()), bus.get_unique_name().encode())
GLib.MainLoop().run()
