"""Live layout transitions in an isolated UFlinux test compositor."""
import copy
import json
import os
import subprocess
import sys
import time

from compositor_control import _bus, _call, control, local_key, pointer_click, pointer_move, screenshot, state


BARS = ("bottom", "left", "right", "top")
DOCKS = ("bottom", "left", "right")
EDGES = {"uflinux": BARS, "eleven": BARS, "gate": DOCKS, "ubuntu": DOCKS, "gnome": ("top",)}


def command(*args):
    return subprocess.check_output(args, timeout=8, text=True)


def apply(appearance):
    request = dict(action="set-appearance", appearance=appearance)
    subprocess.run(["uflinux-settingsctl", "request"], input=json.dumps(request),
                   text=True, check=True, timeout=8)


def wait(predicate):
    for _ in range(80):
        if predicate():
            return
        time.sleep(.05)
    raise AssertionError(state())


def shot(name):
    if os.getenv("UFLINUX_LAYOUT_SHOTS"):
        time.sleep(.32)
        screenshot(os.path.join(os.environ["UFLINUX_LAYOUT_SHOTS"], name + ".png"))


def panel(*args):
    command("uflinux-desktop", *args, "--output", "Meta-0")


def popup():
    return json.loads(command("uflinux-desktop", "--status"))["popup"]


def check_overview(layout):
    wait(lambda: popup() is None)
    local_key("Super_L")
    if layout in ("uflinux", "eleven"):
        wait(lambda: popup() == "start")
        panel("--hide")
        wait(lambda: popup() is None)
        panel("--overview")
    wait(lambda: state()["overview"]["open"])
    time.sleep(.2)
    shot(layout + "-overview")
    panel("--applications")
    time.sleep(.25)
    shot(layout + "-applications")
    local_key("s")
    time.sleep(.12)
    # Back out through search, apps, then the window spread.
    for _ in range(2):
        local_key("Escape")
        time.sleep(.12)
        assert state()["overview"]["open"], layout
    local_key("Escape")
    wait(lambda: not state()["overview"]["open"])
    for action in ("--start-menu", "--search"):
        panel(action)
        if layout in ("uflinux", "eleven", "gate"):
            expected = "start" if action == "--start-menu" else "search"
            wait(lambda: popup() == expected)
        else:
            wait(lambda: state()["overview"]["open"])
            assert popup() is None
        panel("--hide")
        wait(lambda: not state()["overview"]["open"] and popup() is None)


def check_corner(layout, edge, width, height):
    if layout == "gate":
        for x, name in ((0, "start"), (55, "search")):
            pointer_click(x, 0)
            wait(lambda: popup() == name)
            panel("--hide")
            wait(lambda: popup() is None)
        return
    if layout not in ("uflinux", "ubuntu", "gnome"):
        return
    pointer_move(width // 2, height // 2)
    if layout == "uflinux":
        pointer_click(width - 1 if edge == "right" else 0,
                      height - 1 if edge == "bottom" else 0)
        wait(lambda: popup() == "start")
        panel("--hide")
        wait(lambda: popup() is None)
    else:
        pointer_click(0, 0)
        wait(lambda: state()["overview"]["open"])
        # The same live panel must still own the top-left pixel in Overview.
        time.sleep(.2)
        pointer_click(0, 0)
        wait(lambda: not state()["overview"]["open"])
        if layout == "ubuntu":
            # The last 34 pixels belong to power. Its immediate neighbor
            # must remain a separate sound button, even on the first row.
            if edge == "left":
                for offset, name in ((1, "power"), (34, "power"), (35, "sound")):
                    pointer_click(width - offset, 0)
                    wait(lambda: popup() == name)
                    panel("--hide")
                    wait(lambda: popup() is None)
            # The applications button owns the far end of the entire dock.
            pointer_click(0 if edge == "left" else width - 1, height - 1)
            wait(lambda: state()["overview"]["open"])
            panel("--hide")
            wait(lambda: not state()["overview"]["open"])
    pointer_move(width // 2, height // 2)


def check_gate_resize(edge, width, height):
    # The disposable profile starts with three pins and one unpinned app.
    # This point is inside Show Applications only with the extra task.
    if len(state()["windows"]) != 1:
        return
    if edge == "bottom":
        point = (width // 2 + 214, height - 40)
    else:
        point = (40 if edge == "left" else width - 40, (height + 40) // 2 + 214)
    client = subprocess.Popen([sys.executable, "-c", """
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk
app = Gtk.Application(application_id="org.example.DockResize")
def activate(app):
    window = Gtk.ApplicationWindow(application=app, title="Dock resize test")
    window.present()
app.connect("activate", activate)
app.run()
"""])
    try:
        wait(lambda: len(state()["windows"]) == 2)
        time.sleep(.3)
        pointer_click(*point)
        wait(lambda: state()["overview"]["open"])
        panel("--hide")
        wait(lambda: not state()["overview"]["open"])
    finally:
        client.terminate()
        client.wait(timeout=5)
    wait(lambda: len(state()["windows"]) == 1)
    time.sleep(.3)
    pointer_click(*point)
    time.sleep(.2)
    assert not state()["overview"]["open"], edge
    pointer_move(width // 2, height // 2)


def check_classic_overview(layout, edge, width, height, appearance):
    if layout not in ("uflinux", "eleven"):
        return
    # A single Escape closes the spread if typing did not start a search.
    prefs = appearance["desktop"]
    prefs["start_menu_search"] = False
    apply(appearance)
    panel("--overview")
    wait(lambda: state()["overview"]["open"])
    time.sleep(.2)
    local_key("s")
    time.sleep(.15)
    local_key("Escape")
    wait(lambda: not state()["overview"]["open"])
    prefs["start_menu_search"] = True
    apply(appearance)
    panel("--overview")
    wait(lambda: state()["overview"]["open"])
    time.sleep(.25)
    if edge in ("top", "bottom"):
        # A wide taskbar shows the query even without an Overview field.
        local_key("s")
        time.sleep(.15)
        shot(layout + "-" + edge + "-query")
        local_key("Escape")
        time.sleep(.15)
        assert state()["overview"]["open"], (layout, edge)
    # The former Show Applications button is now empty backdrop.
    dx = 28 if edge == "left" else -28 if edge == "right" else 0
    bottom = height - (40 if edge == "bottom" else 0)
    pointer_click(width // 2 + dx, bottom - 38)
    wait(lambda: not state()["overview"]["open"])
    pointer_move(width // 2, height // 2)


def check_global_menu(appearance):
    desktop = appearance["desktop"]
    positions = desktop["positions"]
    registrar = "com.canonical.AppMenu.Registrar"
    path = "/com/canonical/AppMenu/Registrar"

    def running():
        return _call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                     "NameHasOwner", "(s)", (registrar,))[0]

    for layout, enabled in (("gate", True), ("gnome", False), ("gnome", True),
                            ("gate", False), ("gnome", True), ("ubuntu", False)):
        desktop["layout"] = layout
        if layout != "ubuntu":
            positions[layout + "_global_menu"] = enabled
        apply(appearance)
        wait(lambda: running() == enabled)
        if not enabled:
            continue
        focused = next((w for w in state()["windows"] if w["focused"]), None)
        if focused:
            info = control("MenuInfo", "(t)", (focused["id"],))
            assert info[-1] in {o["name"] for o in state()["outputs"]}, info
        xid = 0xf0000081
        _call(registrar, path, registrar, "RegisterWindow", "(uo)", (xid, "/Menu"))
        entry = (_bus().get_unique_name(), "/Menu")
        assert _call(registrar, path, registrar, "GetMenuForWindow", "(u)", (xid,)) == entry
        assert (xid, *entry) in _call(registrar, path, registrar, "GetMenus")[0]
        _call(registrar, path, registrar, "UnregisterWindow", "(u)", (xid,))
        assert _call(registrar, path, registrar, "GetMenuForWindow", "(u)", (xid,)) == ("", "/")
    print("Global menu switches and registrar passed", flush=True)


def main():
    # The first synthetic key makes Wayland announce the virtual keyboard.
    local_key("Shift_L")
    monitor = state()["outputs"][0]
    width, height = monitor["width"], monitor["height"]
    old = json.loads(command("uflinux-settingsctl", "status", "--cached"))
    appearance = copy.deepcopy(old["appearance"])
    prefs = appearance["desktop"]
    try:
        for layout, edges in EDGES.items():
            prefs["layout"] = layout
            split = layout in ("gate", "ubuntu", "gnome")
            for edge in edges:
                if layout != "gnome":
                    prefs["positions"][layout] = edge
                if layout in ("gate", "ubuntu"):
                    prefs["positions"][layout + "_hide"] = False
                apply(appearance)
                extent = 84 if layout == "gate" else 56
                x = extent if edge == "left" else 0
                y = 40 if split or edge == "top" else 0
                w = width - (extent if edge in ("left", "right") else 0)
                h = height - y - ((extent if split else 40) if edge == "bottom" else 0)
                area = dict(x=x, y=y, w=w, h=h)
                wait(lambda: state()["outputs"][0]["usable"] == area)
                print(layout, edge, area, flush=True)
                shot(layout + "-" + edge)
                for name in ("network", "bluetooth", "sound", "power"):
                    panel("--panel", name)
                    wait(lambda: popup() == name)
                shot(layout + "-" + edge + "-power")
                panel("--hide")
                wait(lambda: popup() is None)
                check_corner(layout, edge, width, height)
                if layout == "gate":
                    check_gate_resize(edge, width, height)
                check_classic_overview(layout, edge, width, height, appearance)
            if split:
                prefs["start_menu_search"] = False
                apply(appearance)
            check_overview(layout)
        for layout in ("gate", "ubuntu"):
            prefs["layout"] = layout
            prefs["positions"][layout + "_hide"] = True
            apply(appearance)
            area = dict(x=0, y=40, w=width, h=height-40)
            wait(lambda: state()["outputs"][0]["usable"] == area)
            time.sleep(.6)
            shot(layout + "-autohide")
            if layout == "gate" and len(state()["windows"]) == 1:
                # The spread centers a single app. Check the focus handoff
                # with and without motion, including a fast second selection.
                target = state()["windows"][0]["id"]
                original = prefs["reduced_motion"]
                for motion in (2, 1):
                    prefs["reduced_motion"] = motion
                    apply(appearance)
                    panel("--overview")
                    wait(lambda: state()["overview"]["open"])
                    time.sleep(.25)
                    # Reverse a slide in flight, reuse the grid, then select
                    # the original live preview with and without motion.
                    for delay in (.08, .4):
                        panel("--applications")
                        time.sleep(delay)
                        local_key("Escape")
                        assert state()["overview"]["open"]
                    time.sleep(.4)
                    pointer_click(width // 2, height // 2)
                    wait(lambda: not state()["overview"]["open"])
                    wait(lambda: any(w["id"] == target and w["focused"]
                                     for w in state()["windows"]))
                prefs["reduced_motion"] = original
        check_global_menu(appearance)
        assert json.loads(command("uflinux-settingsctl", "status", "--cached"))["theme"] == old["theme"]
    finally:
        panel("--hide")
        apply(old["appearance"])


if __name__ == "__main__":
    main()
