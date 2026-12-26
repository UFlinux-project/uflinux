"""Keyboard selection in a fresh UFlinux virtual session with no other windows."""
import copy
import json
import subprocess
import time

import gi
gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk

from compositor_control import local_key, state


def settle(seconds=.3):
    context = GLib.MainContext.default()
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        while context.pending():
            context.iteration(False)
        time.sleep(.002)


def apply(appearance):
    request = dict(action="set-appearance", appearance=appearance)
    subprocess.run(["uflinux-settingsctl", "request"], input=json.dumps(request),
                   text=True, timeout=8, check=True)
    settle()


def panel(action):
    subprocess.run(["uflinux-desktop", action, "--output", "Meta-0"], timeout=8, check=True)
    settle()


def pick(tab=False, update=None, query=""):
    panel("--overview")
    assert state()["overview"]["open"]
    for letter in query:
        local_key(letter)
    if query:
        settle()
    if tab:
        local_key("Tab")
    if update:
        update()
        settle()
        assert state()["overview"]["open"]
    local_key("Return")
    settle()
    result = state()
    assert not result["overview"]["open"], result
    return next(w["id"] for w in result["windows"] if w["focused"])


def main():
    assert not state()["windows"], "Use an empty disposable test session"
    local_key("Shift_L")
    Gtk.init()
    original = json.loads(subprocess.check_output(
        ["uflinux-settingsctl", "status", "--cached"], timeout=8))["appearance"]
    appearance = copy.deepcopy(original)
    prefs = appearance["desktop"]
    prefs.update(layout="uflinux", start_menu_search=True, search=0, files=False)
    windows = []
    try:
        apply(appearance)
        for title in ("ufprobe first", "second ufprobe", "unrelated"):
            window = Gtk.Window(title=title, decorated=False)
            window.set_default_size(360, 240)
            window.present()
            windows.append(window)
        settle(.6)
        ids = {w["title"]: w["id"] for w in state()["windows"]}
        assert len(ids) == 3, ids
        first = pick()
        second = pick(tab=True)
        assert first != second
        assert pick(tab=True, update=lambda: windows[2].set_title("new title")) == second

        # A new exact match goes to the front. Tab selected the window whose
        # title contains the query as its second word, now at position three.
        assert pick(query="ufprobe") == ids["ufprobe first"]
        assert pick(tab=True, query="ufprobe", update=lambda: windows[2].set_title(
            "ufprobe")) == ids["second ufprobe"]

        def update_preferences():
            positions = prefs["positions"]
            positions["eleven"] = "left" if positions["eleven"] != "left" else "right"
            prefs["files"] = True
            apply(appearance)

        # The inactive layout must not tear down the open Overview. A file
        # provider refresh must keep the explicit selection, too.
        assert pick(tab=True, query="ufprobe", update=update_preferences) == ids["ufprobe first"]
        # A disappearing explicit choice must never turn Enter into a launch
        # of whichever remaining match is now first.
        panel("--overview")
        for letter in "ufprobe":
            local_key(letter)
        settle()
        local_key("Tab")
        windows[0].close()
        settle()
        local_key("Return")
        settle()
        assert state()["overview"]["open"]
        local_key("Tab")
        local_key("Return")
        settle()
        final = state()
        assert not final["overview"]["open"]
        assert next(w["id"] for w in final["windows"] if w["focused"]) == ids["unrelated"]
        print("Overview keyboard selection passed")
    finally:
        panel("--hide")
        for window in windows:
            window.close()
        apply(original)


if __name__ == "__main__":
    main()
