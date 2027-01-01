#!/usr/bin/env python3
"""Exercise the installed compositor with libX11 clients on a private display."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def children():
    parent = Path("/proc") / os.environ["UFLINUX_COMPOSITOR_PID"]
    for path in (parent / "task").glob("*/children"):
        for pid in path.read_text().split():
            try:
                name = (Path("/proc") / pid / "exe").readlink().name
            except FileNotFoundError:
                continue
            if name in ("Xwayland", "mutter-x11-frames"):
                yield name, pid


def wait_for_pair():
    for _ in range(150):
        pair = sorted(children())
        if [name for name, _ in pair] == ["Xwayland", "mutter-x11-frames"]:
            return pair
        time.sleep(0.1)
    raise RuntimeError(f"Expected one X server and frame helper, found {pair}")


def client(policy):
    if policy == "disabled":
        if os.getenv("DISPLAY") or list(children()):
            raise RuntimeError("--no-x11 did not disable X11")
        return
    if not os.getenv("DISPLAY") or not Path(os.environ["XAUTHORITY"]).is_file():
        raise RuntimeError("Missing X11 display or authorization file")
    if policy == "mandatory":
        wait_for_pair()
        return
    if list(children()):
        raise RuntimeError("An X11 process started before the first connection")
    clients = [subprocess.Popen(["xdpyinfo"], stdout=subprocess.DEVNULL) for _ in range(2)]
    for process in clients:
        if process.wait(timeout=20):
            raise RuntimeError("Initial X11 connection failed")
    pair = wait_for_pair()
    with subprocess.Popen(["xmessage", "-title", "UFlinux X11 probe", "Hello"]) as window:
        try:
            for _ in range(100):
                windows = subprocess.check_output([
                    "gdbus", "call", "--session", "--dest", "org.uflinux.Compositor1",
                    "--object-path", "/org/uflinux/Compositor1",
                    "--method", "org.uflinux.Compositor1.ListWindows",
                ], text=True)
                if "UFlinux X11 probe" in windows:
                    break
                time.sleep(0.1)
            else:
                raise RuntimeError(f"X11 window did not appear: {windows}")
            if sorted(children()) != pair:
                raise RuntimeError("The X server restarted")
        finally:
            window.terminate()


def main():
    for role, policy in [("desktop", "on-demand"), ("rds", "on-demand"),
                         ("desktop", "mandatory"), ("greeter", "disabled")]:
        with tempfile.TemporaryDirectory() as runtime:
            env = dict(os.environ, HOME=runtime, XDG_RUNTIME_DIR=runtime, GSETTINGS_BACKEND="memory",
                       LIBGL_ALWAYS_SOFTWARE="1", GSK_RENDERER="cairo", GTK_A11Y="none")
            for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "XAUTHORITY", "UFLINUX_XWAYLAND"):
                env.pop(key, None)
            if policy != "on-demand":
                env["UFLINUX_XWAYLAND"] = "mandatory"
            args = ["dbus-run-session", "--", "uflinux-compositor", "--headless",
                    "--virtual-monitor", "1024x768@60", "--role=" + role]
            if policy == "disabled":
                args.append("--no-x11")
            subprocess.run([*args, "--", sys.executable, __file__, policy], env=env, check=True, timeout=60)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        main()
    else:
        client(sys.argv[1])
