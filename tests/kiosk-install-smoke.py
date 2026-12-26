"""Drive the real GTK wizard in an isolated ISO VM via GTK's AT-SPI interface.

Run as live on the serial console. Each probe gets a fresh accessibility tree
because the installer replaces its widgets when changing pages.
"""
import ctypes
import os
from pathlib import Path
import subprocess
import sys
import time


def controls():
    # The serial login and the installer share a uid but only the latter has a session bus.
    for proc in Path("/proc").glob("[0-9]*"):
        try:
            if proc.stat().st_uid != os.getuid() or not (proc / "cmdline").read_bytes().startswith(
                    b"/usr/bin/uflinux-installer\0--live-session\0"):
                continue
            for field in (proc / "environ").read_bytes().split(b"\0"):
                if field.startswith((b"DBUS_SESSION_BUS_ADDRESS=", b"XDG_RUNTIME_DIR=", b"WAYLAND_DISPLAY=")):
                    key, value = field.decode().split("=", 1)
                    os.environ[key] = value
            break
        except FileNotFoundError:
            continue
    else:
        return

    api = ctypes.CDLL("libatspi.so.0")
    ptr, string, integer = ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int

    def call(name, result, *args):
        method = getattr(api, "atspi_" + name)
        method.restype = result
        return method(*args)

    def visit(node):
        if not node:
            return
        name = call("accessible_get_name", string, node, None) or b""
        role = call("accessible_get_role_name", string, node, None) or b""

        def activate():
            if role == b"check box":
                # GTK exposes the checkbox states but no AT-SPI toggle action.
                states = ptr(call("accessible_get_state_set", ptr, node))
                if not states:
                    return False
                # ATSPI_STATE_CHECKED and ATSPI_STATE_FOCUSED.
                if call("state_set_contains", integer, states, 4):
                    print("DISK_ACKNOWLEDGED")
                elif call("state_set_contains", integer, states, 12):
                    print("DISK_CONFIRM_FOCUSED")
                return True
            states = ptr(call("accessible_get_state_set", ptr, node))
            # ATSPI_STATE_SENSITIVE. The network page can remain on screen
            # while the probe is still running and its forward button is disabled.
            if not states or not call("state_set_contains", integer, states, 24):
                return False
            action = ptr(call("accessible_get_action_iface", ptr, node))
            return action and call("action_do_action", integer, action, 0, None)

        def fill(value):
            field = ptr(call("accessible_get_editable_text_iface", ptr, node))
            return field and call("editable_text_set_text_contents", integer, field, value.encode(), None)

        yield role.decode(), name.decode(), activate, fill
        for index in range(call("accessible_get_child_count", integer, node, None)):
            yield from visit(ptr(call("accessible_get_child_at_index", ptr, node, index, None)))

    call("init", integer)
    yield from visit(ptr(call("get_desktop", ptr, 0)))


def probe(page):
    items = list(controls())
    if not items:
        return False

    def click(*names):
        return next((activate() for role, name, activate, _ in items
                     if role in ("button", "check box") and name in names), False)

    if page == "welcome":
        return click("Install UFlinux")
    if page == "disk":
        for role, name, activate, _ in items:
            if role == "toggle button" and "/dev/vda" in name.split():
                return activate()
        return False
    if page == "account":
        fields = {"Your name": "Alice", "Username": "alice", "Computer name": "uflinux-gui",
                  "Password": "uflinux-test-password", "Repeat password": "uflinux-test-password"}
        for role, name, _, fill in items:
            if role in ("text", "password text") and name in fields:
                if not fill(fields.pop(name)):
                    raise RuntimeError(f"Could not fill {name}")
        return not fields
    if page in ("review", "confirm"):
        if any(name == "Checking internet connection…" for _, name, *_ in items):
            return False
        # Verify the reviewed target again before acknowledging the change.
        if not any(role == "label" and "/dev/vda" in name.split() for role, name, *_ in items):
            return False
        return click("I understand the listed disk changes")
    if page in ("install", "complete"):
        # The transfer/install pipeline can pause at an optional-suite prompt
        # (for example, when the test VM cannot reach the package mirror). Make
        # the smoke test choose "Skip" rather than leaving the wizard blocked
        # behind its retry dialog forever.
        if click("Skip"):
            return False
        if page == "install":
            return click("Install")
    if page == "complete":
        if any(name.startswith("Installation failed") for _, name, *_ in items):
            raise RuntimeError("Graphical installation failed")
        return (
            any(role == "label" and name == "Installation complete" for role, name, *_ in items)
            and any(role == "button" and name == "Restart now" for role, name, *_ in items)
        )
    # The page title is the first label, ahead of the sidebar's repeated titles.
    heading = next((name for role, name, *_ in items if role == "label"), None)
    return heading == page and click("Next", "Continue offline")


def main():
    if (not Path("/run/uflinux-live").is_file() or
            Path("/sys/block/vda/serial").read_text().strip() != "uflinux-test"):
        raise RuntimeError("Expected the disposable live ISO test VM")
    if len(sys.argv) == 3 and sys.argv[1] == "probe":
        return 0 if probe(sys.argv[2]) else 2
    if sys.argv[1:] == ["focus"]:
        return 0 if probe("confirm") else 2
    if sys.argv[1:] == ["finish"]:
        pages = ("install", "complete")
    else:
        pages = ("welcome", "Region & Keyboard", "Time zone", "Connect to a network",
                 "disk", "Storage", "account", "Create your account", "Personalize your desktop", "Software suites", "review")
    for page in pages:
        limit = time.monotonic() + (1500 if page == "complete" else 90)
        while time.monotonic() < limit:
            status = subprocess.run([sys.executable, __file__, "probe", page], timeout=30).returncode
            if status == 0:
                break
            if status != 2:
                raise RuntimeError(f"Failed to interact with {page}")
            time.sleep(3 if page == "complete" else 0.5)
        else:
            raise RuntimeError(f"Timed out on {page}")
        time.sleep(0.5)
    print("Finished GTK steps through", pages[-1])


if __name__ == "__main__":
    sys.exit(main())
