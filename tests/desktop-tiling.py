#!/usr/bin/env python3
"""Exercise the focused terminal in the disposable UFlinux desktop smoke session."""
import json
import os
from pathlib import Path
import subprocess
import time

from compositor_control import _request


def send(cmd, **args):
    return _request(dict(cmd=cmd, **args))


def combo(keys):
    send("combo", keys=keys)


def wait(check):
    deadline = time.monotonic() + 10
    while True:
        state = send("state")
        if check(state):
            return state
        if time.monotonic() > deadline:
            raise AssertionError((state["windows"], state["snap_layouts"], state["snap_preview"]))
        time.sleep(.025)


def window(state):
    return next(w for w in state["windows"] if w["id"] == target)


def open_picker(count):
    # Config reload is debounced. A reload also dismisses any open chooser.
    for _ in range(50):
        if not send("state")["snap_layouts"]:
            combo("Super+z")
        view = send("state")["snap_layouts"]
        if view and len(view["cells"]) == count:
            return view
        combo("Escape")
        time.sleep(.1)
    raise AssertionError("layout changes did not reach UFlinux")


def write(settings):
    subprocess.run(["uflinux-settingsctl", "request"], input=json.dumps(
        {"action": "set-tiling", "settings": settings}), text=True, check=True, timeout=15)


def drag(offset=0):
    g = window(send("state"))["geometry"]
    send("move", x=g["x"] + g["w"] // 2, y=g["y"] + g["h"] // 2)
    send("key", key="Super_L", state="press")
    send("button", button="left", state="press")
    send("move", x=center, y=area["y"] + 135)
    assert not send("state")["snap_layouts"]
    send("move", x=center, y=area["y"] + offset)
    cells = wait(lambda s: s["snap_layouts"] and not s["snap_layouts"]["keyboard"])["snap_layouts"]["cells"]
    x, y, w, h, available = cells[0]
    assert available
    send("move", x=x + w // 2, y=y + h // 2)
    return wait(lambda s: s["snap_preview"])["snap_preview"]


def edge_snap(area, col, row):
    g = window(send("state"))["geometry"]
    send("move", x=g["x"] + g["w"] // 2, y=g["y"] + g["h"] // 2)
    send("key", key="Super_L", state="press")
    send("button", button="left", state="press")
    send("move", x=center, y=area["y"] + 135)
    send("move", x=area["x"] + (area["w"] - 1 if col else 0),
         y=area["y"] + (area["h"] // 2 if row is None else row * (area["h"] - 1)))
    preview = wait(lambda s: s["snap_preview"])["snap_preview"]
    assert abs(preview["w"] - area["w"] // 2) < 16
    assert abs(preview["h"] - area["h"] // (1 if row is None else 2)) < 16
    assert abs(preview["x"] - area["x"] - col * area["w"] // 2) < 16
    assert abs(preview["y"] - area["y"] - (row or 0) * area["h"] // 2) < 16
    release()
    wait(lambda s: window(s)["geometry"] == preview and not s["snap_preview"])
    combo("Super+Down")
    wait(lambda s: window(s)["snapped"] is None and window(s)["geometry"] == g)


def release():
    send("button", button="left", state="release")
    send("key", key="Super_L", state="release")


def resources():
    proc = Path("/proc") / os.environ["UFLINUX_COMPOSITOR_PID"]
    pss = int(next(l.split()[1] for l in (proc/"smaps_rollup").read_text().splitlines()
                   if l.startswith("Pss:")))
    return pss, len(list((proc/"fd").iterdir()))


def cycle(n):
    for _ in range(n):
        combo("Super+z")
        assert send("state")["snap_layouts"]["keyboard"]
        time.sleep(.035)
        combo("Escape")
        assert send("state")["snap_layouts"] is None
        time.sleep(.035)


def check_output_removal():
    # The custom layout is 60/40. A second portrait output forces UFlinux to
    # recompute both the placement and the saved floating position.
    send("output_add", spec="Meta-1:900x1200@60")
    try:
        outputs = wait(lambda s: len(s["outputs"]) == 2)["outputs"]
        second = next(o["usable"] for o in outputs if o["name"] == "Meta-1")
        combo("Super+Shift+Right")
        wait(lambda s: window(s)["geometry"]["x"] >= second["x"])
        view = open_picker(3)
        assert view["geometry"][0] >= second["x"]
        combo("Return")
        wait(lambda s: window(s)["snapped"] == "custom"
             and window(s)["geometry"]["w"] == (second["w"] - 6) * 3 // 5 - 6)
        open_picker(3)
        # Let the client process output enter and fractional scale changes.
        time.sleep(.3)
    finally:
        send("output_remove", name="Meta-1")
    wait(lambda s: not s["snap_layouts"] and not s["snap_preview"]
         and window(s)["geometry"]["w"] == (area["w"] - 6) * 3 // 5 - 6)
    combo("Super+Down")
    restored = wait(lambda s: window(s)["snapped"] is None)
    rect = window(restored)["geometry"]
    assert rect["x"] < area["x"] + area["w"] and rect["x"] + rect["w"] > area["x"]


if __name__ == "__main__":
    initial = send("state")
    target = next(w["id"] for w in initial["windows"] if w["focused"])
    area = initial["outputs"][0]["usable"]
    center = area["x"] + area["w"] // 2
    old = json.loads(subprocess.check_output(["uflinux-settingsctl", "status"]))["window_tiling"]
    try:
        subprocess.run(["uflinux-settingsctl", "request"], input='{"action":"reset-tiling"}',
                       text=True, check=True, timeout=15)
        combo("Super+Down")
        time.sleep(.4)
        assert open_picker(22)["selected"] == 0
        combo("Left")
        assert send("state")["snap_layouts"]["selected"] == 21
        combo("Right")
        assert send("state")["snap_layouts"]["selected"] == 0
        combo("Right")
        assert send("state")["snap_layouts"]["selected"] == 1
        combo("Return")
        wait(lambda s: window(s)["snapped"] == "right" and not s["snap_layouts"])
        combo("Super+Down")
        wait(lambda s: window(s)["snapped"] is None)
        write({"gaps": 6, "tiling": {"layouts": [
            {"name": "Custom", "preset": False, "visible": True,
             "splits": [7200, 0, -6000, 0, 0]}]}})
        open_picker(3)
        combo("Escape")
        before = window(send("state"))["geometry"]
        preview = drag()
        assert preview["x"] == area["x"] + 6
        assert preview["w"] == (area["w"] - 6) * 3 // 5 - 6
        combo("Escape")
        release()
        wait(lambda s: window(s)["geometry"] == before and not s["snap_preview"]
             and not s["snap_layouts"])
        # Crossing the top-center trigger should not swallow native maximize
        # on the rest of the same edge.
        drag()
        send("move", x=area["x"] + area["w"] // 4, y=area["y"])
        wait(lambda s: not s["snap_layouts"])
        release()
        wait(lambda s: window(s)["geometry"] == area and not window(s)["fullscreen"])
        combo("Super+Down")
        wait(lambda s: window(s)["geometry"]["w"] == before["w"])
        assert drag(32) == preview
        release()
        wait(lambda s: window(s)["snapped"] == "custom"
             and window(s)["geometry"]["w"] == preview["w"] and not s["snap_layouts"])
        combo("Super+Down")
        wait(lambda s: window(s)["snapped"] is None)
        for col in (0, 1):
            for row in (0, None, 1):
                edge_snap(area, col, row)
        if os.environ.get("UFLINUX_TEST_TILING_HOTPLUG") == "1":
            check_output_removal()
        assert not send("state")["snap_layouts"] and not send("state")["moving"]
        if os.environ.get("UFLINUX_TEST_TILING_MEMORY") == "1":
            cycle(10)
            start, fds = resources()
            cycle(100)
            end, final_fds = resources()
            print(f"100 tiling cycles, PSS {start} -> {end} KiB, descriptors {fds} -> {final_fds}")
            assert end - start < 5120 and final_fds <= fds
    finally:
        write(old)
