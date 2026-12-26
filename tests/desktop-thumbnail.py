"""Check the real PipeWire thumbnail before GTK places it in a preview card.

Run inside an isolated UFlinux test session with one 1920 × 1200 output,
PipeWire, WirePlumber, GTK 4, PyGObject and gst-launch-1.0.
"""
import subprocess
import time

import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk

import compositor_control as control


def wait_for(predicate):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        while GLib.MainContext.default().pending():
            GLib.MainContext.default().iteration(False)
        if predicate():
            return
        time.sleep(.02)
    raise AssertionError("Timed out waiting for the test window")


def thumbnail(window_id):
    cast = control.CAST
    session, = control._call(cast, "/org/gnome/Mutter/ScreenCast", cast, "CreateSession",
                             "(a{sv})", ({},))
    try:
        props = {"window-id": GLib.Variant("t", window_id),
                 "cursor-mode": GLib.Variant("u", 0),
                 "uflinux-snapshot": GLib.Variant("b", True),
                 "uflinux-thumbnail": GLib.Variant("(uu)", (320, 180))}
        stream, = control._call(cast, session, cast + ".Session", "RecordWindow",
                                "(a{sv})", (props,))
        node = control._node(session, stream, lambda: control._call(
            cast, session, cast + ".Session", "Start"))
        return subprocess.check_output([
            "gst-launch-1.0", "-q", "pipewiresrc", f"path={node}", "num-buffers=1",
            "!", "videoconvert", "!", "video/x-raw,format=RGBA", "!", "fdsink", "fd=1",
        ], timeout=6)
    finally:
        control._call(cast, session, cast + ".Session", "Stop")


def check(width, height, tw, th):
    title = f"Thumbnail fixture {width}x{height}"
    window = Gtk.Window(title=title, decorated=False)
    window.set_default_size(width, height)
    window.present()
    try:
        def fixture():
            return next((w for w in control.windows() if w["title"] == title), None)

        wait_for(lambda: window.get_mapped() and fixture())
        # Wait for the opening effect to finish before checking exact edge pixels.
        time.sleep(.3)
        frame = thumbnail(fixture()["id"])
        assert len(frame) == tw * th * 4, (tw, th, len(frame))
        for x, y in ((1, 1), (tw - 2, 1), (1, th - 2), (tw - 2, th - 2),
                     (tw // 2, th // 2)):
            offset = (y * tw + x) * 4
            r, g, b, _ = frame[offset:offset + 4]
            if x == tw // 2:
                assert r > 200 and g < 30, (x, y, r, g, b)
            else:
                assert g > 200 and r < 30, (x, y, r, g, b)
    finally:
        window.destroy()


if __name__ == "__main__":
    # TestState is available only in the isolated test compositor.
    assert control.primary_size() == (1920, 1200)
    Gtk.init()
    css = Gtk.CssProvider()
    css.load_from_data(b"window { background: red; border: 12px solid lime; border-radius: 0; }")
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), css, 800)
    try:
        for scale in (1, 1.25, 1.5, 2):
            control.scale(scale)
            wait_for(lambda: control.primary_size()[0] == round(1920 / scale))
            check(640, 260, 320, 130)
            check(280, 440, 115, 180)
            print(f"Window edges and aspect ratios passed at {scale:.0%}", flush=True)
    finally:
        control.scale(1)
