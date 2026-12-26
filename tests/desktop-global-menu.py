"""Exercise both global menu protocols on a disposable 1280x800 test display.

Run with a resident desktop and no app windows. The DBusMenu fixture needs
a C compiler, wayland-scanner and GTK development files, or APPMENU_BRIDGE
pointing to the already compiled test library.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from compositor_control import control, headless_key, local_key, output, pointer_click, pointer_move, windows

HERE = Path(__file__).resolve().parent


def bridge(tmp):
    if os.getenv("APPMENU_BRIDGE"):
        return os.environ["APPMENU_BRIDGE"]
    xml = HERE.parent / "aports/uflinux-compositor/appmenu.xml"
    for mode, name in (("client-header", "appmenu-client.h"), ("private-code", "appmenu.c")):
        subprocess.run(["wayland-scanner", mode, xml, name], cwd=tmp, check=True)
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "gtk4",
                                     "wayland-client"], text=True).split()
    subprocess.run(["cc", "-shared", "-fPIC", "-I.", HERE / "appmenu-client.c", "appmenu.c",
                    "-o", "appmenu.so", *flags], cwd=tmp, check=True)
    return str(Path(tmp) / "appmenu.so")


def wait(check):
    for _ in range(100):
        if check():
            return
        time.sleep(.05)
    raise AssertionError(windows())


def apply(prefs):
    request = dict(action="set-appearance", appearance=prefs)
    subprocess.run(["uflinux-settingsctl", "request"], input=json.dumps(request),
                   text=True, timeout=8, check=True)
    time.sleep(.5)


def exercise(application, tmp, prefs):
    prefs["desktop"]["layout"] = "uflinux"
    apply(prefs)
    log = Path(tmp) / application
    with log.open("w") as stream:
        client = subprocess.Popen([sys.executable, HERE / "appmenu-client.py", application],
                                  stdout=stream, env=dict(os.environ, APPMENU_BRIDGE=bridge(tmp)))
    try:
        wait(lambda: windows() and windows()[0]["focused"])
        wid = windows()[0]["id"]

        def info():
            return control("MenuInfo", "(t)", (wid,))

        prefs["desktop"]["layout"] = "gate"
        apply(prefs)
        assert info()[-1] == "Meta-0", info()
        if application == "gtk":
            wait(lambda: "shell True" in log.read_text())
            assert info()[0][-1], info()
            pointer_click(272, 0)
            time.sleep(.25)
            pointer_click(294, 62)
            wait(lambda: "activated" in log.read_text())
            output(True)
            try:
                time.sleep(.8)
                headless_key("Super+Shift+Right")
                wait(lambda: info()[-1] != "Meta-0")
            finally:
                output(False)
            wait(lambda: info()[-1] == "Meta-0")
            prefs["desktop"]["layout"] = "gnome"
            apply(prefs)
            wait(lambda: log.read_text().strip().endswith("shell False"))
        else:
            assert info()[2] == "/Menu", info()
            wait(lambda: "GetLayout 0" in log.read_text())
            pointer_click(228, 0)
            wait(lambda: "AboutToShow 1" in log.read_text())
            time.sleep(.25)
            pointer_click(264, 62)
            wait(lambda: "Event 2" in log.read_text())
        print(application, "menu passed", flush=True)
    finally:
        client.terminate()
        client.wait(timeout=5)
        wait(lambda: not windows())


def main():
    control("TestState")
    assert not windows()
    local_key("Shift_L")
    pointer_move(300, 320)
    time.sleep(.4)
    original = json.loads(subprocess.check_output(
        ["uflinux-settingsctl", "status", "--cached"]))["appearance"]
    prefs = dict(original, desktop=dict(original["desktop"]))
    prefs["desktop"]["positions"] = dict(original["desktop"]["positions"],
                                        gate_global_menu=True, gnome_global_menu=False)
    try:
        with tempfile.TemporaryDirectory() as tmp:
            for app in ("gtk", "dbusmenu"):
                exercise(app, tmp, prefs)
    finally:
        apply(original)


if __name__ == "__main__":
    main()
