#!/usr/bin/env python3
"""Boot the actual ISO, install into a disposable disk, and reboot from XFS."""
import argparse
import base64
import glob
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

import pexpect
from builder import LOCK, sha
from boot_frames import trace
from vm_control import (NEXT_KEY, complete_first_boot, wait_for_screen, press_for_screen, wizard_next,
                        qmp, memory_mib, check_boot_errors, expect_login_prompt, ConsoleScreen, DESKTOP_PACKAGES,
                        auth_controls, masked_length, greeter_button, live_choices, press_key, DOAS_PROMPT, PASSWORD_PROMPT, SHELL_PROMPT,
                        root_filesystem)

ROOT = Path(__file__).resolve().parents[1]
ARCHES = json.loads((ROOT / "config/architectures.json").read_text())
FIRMWARE = {
    "code": ["/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_CODE.fd"],
    "vars": ["/usr/share/OVMF/OVMF_VARS_4M.fd", "/usr/share/OVMF/OVMF_VARS.fd"],
}
GUEST_STATUS = r"\r*\nUFLINUX_RC:([0-9]+)\r*\n"


def locate(patterns, description):
    for pattern in patterns:
        matches = sorted(glob.glob(pattern))
        if matches:
            return matches[0]
    raise RuntimeError("Missing " + description + ": " + ", ".join(patterns))


def command(args, state, installed=False, usb=False):
    emulator = "qemu-system-x86_64"
    if not shutil.which(emulator):
        raise RuntimeError("Missing " + emulator)
    memory = str(getattr(args, "live_mib", memory_mib(installed)) if not installed else memory_mib(True))
    machine = ARCHES["x86_64"]["machine"]
    if args.mode == "uefi":
        # With OVMF and Q35 the emulated HPET can intercept IRQ 8 on live
        # boots. Route it directly to the RTC so hwclock receives its tick.
        machine += ",hpet=off"
    cmd = [emulator, "-machine", machine, "-m", memory, "-smp", "2",
           "-nographic", "-no-reboot",
           "-qmp", f"unix:{state / 'qmp.sock'},server=on,wait=off",
           "-vga", "none", "-device", "virtio-vga", "-device", "virtio-tablet-pci"]
    if args.mode == "uefi":
        code = locate(FIRMWARE["code"], "UEFI firmware")
        variables = state / "vars.fd"
        if not variables.exists():
            shutil.copyfile(locate(FIRMWARE["vars"], "UEFI variable template"), variables)
        cmd += ["-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}",
                "-drive", f"if=pflash,format=raw,unit=1,file={variables}"]
    cmd += ["-drive", f"if=none,id=target,format=raw,file={state / 'target.raw'}",
            "-device", f"virtio-blk-pci,drive=target,serial=uflinux-test,bootindex={'1' if installed else '2'}",
            "-netdev", "user,id=net", "-device", "virtio-net-pci,netdev=net"]
    if not installed and usb:
        cmd += ["-device", "qemu-xhci", "-drive",
                f"if=none,id=usbiso,format=raw,readonly=on,file={Path(args.iso).resolve()}",
                "-device", "usb-storage,drive=usbiso,bootindex=1"]
    elif not installed:
        cmd += ["-device", "virtio-scsi-pci,id=scsi",
                "-drive", f"if=none,id=cd,format=raw,readonly=on,file={Path(args.iso).resolve()}",
                "-device", "scsi-cd,drive=cd,bus=scsi.0,bootindex=1"]
    return cmd


def guest(child, script, admin=True, timeout=-1):
    prefix = "doas sh -ec " if admin else "sh -ec "
    child.sendline(prefix + shlex.quote(script) + "; printf '\\nUFLINUX_RC:%s\\n' $?")
    # The persist ticket expires while the long installed test runs, so an
    # administrative command can ask again. Answering here keeps a diagnostic
    # call from waiting out the whole pexpect timeout on the prompt.
    while child.expect([DOAS_PROMPT, GUEST_STATUS], timeout=timeout) == 0:
        child.sendline("uflinux-test-password")
    result = child.before
    if child.match.group(1) != "0":
        raise RuntimeError("Guest command failed: " + script + "\n" + result)
    return result


def login(child, user, password):
    expect_login_prompt(child)
    child.sendline(user)
    child.expect(PASSWORD_PROMPT)
    child.sendline(password)
    child.expect(SHELL_PROMPT)


def install_to_mounted_target(child, mode):
    child.sendline(f"doas uflinux-install --target /mnt --user alice --boot-mode {mode} --boot-disk /dev/vda; printf '\\nUFLINUX_RC:%s\\n' $?")
    for prompt, reply in ((r"Type (INSTALL [^ ]+) to install:", None),
                          ("Password for alice:", "uflinux-test-password"),
                          ("Repeat password:", "uflinux-test-password")):
        if child.expect([prompt, GUEST_STATUS]) == 1:
            raise RuntimeError(f"Installer exited with status {child.match.group(1)} before {prompt}\n{child.before[-8000:]}")
        child.sendline(reply if reply is not None else child.match.group(1))
    child.expect(GUEST_STATUS)
    if child.match.group(1) != "0":
        raise RuntimeError(f"Installer exited with status {child.match.group(1)}\n{child.before[-8000:]}")


def transfer(child, source, destination):
    """Keep serial lines below the guest TTY's canonical input limit."""
    encoded = base64.b64encode(Path(source).read_bytes()).decode()
    temporary = destination + ".b64"
    guest(child, ": > " + shlex.quote(temporary))
    for offset in range(0, len(encoded), 1000):
        guest(child, "printf '%s' " + shlex.quote(encoded[offset:offset+1000]) + " >> " + shlex.quote(temporary))
    guest(child, "base64 -d " + shlex.quote(temporary) + " > " + shlex.quote(destination) + "; rm " + shlex.quote(temporary))


def click(request, position):
    x, y, width, height = position
    request("input-send-event", {"events": [
        {"type": "abs", "data": {"axis": "x", "value": x * 32767 // (width - 1)}},
        {"type": "abs", "data": {"axis": "y", "value": y * 32767 // (height - 1)}}]})
    time.sleep(0.2)
    request("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": True}}]})
    time.sleep(0.1)
    request("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": False}}]})


def live_sample(child):
    output = guest(child, "python3 /run/live-session-sample.py")
    match = re.search(r"UFLINUX_LIVE_SAMPLE:(\{[^\r\n]*\})", output)
    if not match:
        raise RuntimeError("Missing live session measurements")
    return json.loads(match.group(1))


def try_live_desktop(child, state, out, began):
    guest(child, """
        for i in $(seq 1 60); do
            test -f /run/user/$(id -u live)/uflinux-live.*/painted && exit 0
            sleep 1
        done
        echo 'The live installer never painted its welcome screen'
        exit 1
    """)
    ready = time.monotonic()
    transfer(child, ROOT / "tests/live-session-sample.py", "/run/live-session-sample.py")
    installer = live_sample(child)
    names = set(installer["processes"])
    if not {"uflinux-compositor", "uflinux-installer"} <= names or names & {
            "uflinux-desktop", "uflinux-settingsd", "wireplumber", "pipewire", "pipewire-pulse"}:
        raise RuntimeError(f"Unexpected installer session: {installer}")
    with qmp(state) as request:
        frame = out / "live-installer.ppm"
        request("screendump", {"filename": str(frame.resolve())})
        cards = live_choices(frame.read_bytes())
        if not cards:
            raise RuntimeError("Installer welcome choices are missing")
        start = time.monotonic()
        click(request, cards[0])
    guest(child, """
        for i in $(seq 1 60); do
            test -f /run/user/$(id -u live)/uflinux-panel-painted && exit 0
            sleep 1
        done
        echo 'Try UFlinux did not open the desktop'
        exit 1
    """)
    delay = time.monotonic() - start
    desktop = live_sample(child)
    names = set(desktop["processes"])
    if not {"uflinux-compositor", "uflinux-desktop"} <= names or names & {"uflinux-installer"}:
        raise RuntimeError(f"Unexpected desktop after Try UFlinux: {desktop}")
    if installer["pss_kib"] >= desktop["pss_kib"]:
        raise RuntimeError(f"Installer used as much memory as the desktop: {installer}, {desktop}")
    report = {"installer": installer, "desktop": desktop,
              "boot_to_installer_seconds": round(ready - began, 2),
              "try_to_panel_seconds": round(delay, 2)}
    (out / "live-session.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def collect_idle(child, destination):
    transfer(child, ROOT / "tests/session-idle-baseline.py", "/run/uflinux-session-idle.py")
    guest(child, "python3 /run/uflinux-session-idle.py --settle-seconds 30 --idle-seconds 120",
          timeout=210)
    idle = guest(child, "cat /run/uflinux-session-idle.json")
    baseline = re.search(r"UFLINUX_SESSION_METRICS:(\{[^\r\n]*\})", idle)
    if not baseline:
        raise RuntimeError("The session idle baseline was not recorded")
    destination.write_text(
        json.dumps(json.loads(baseline.group(1)), indent=2) + "\n")


def submit_focused_password(request, frame):
    """Wait for two painted frames before exercising the default entry focus."""
    previous = None
    for _ in range(120):
        request("screendump", {"filename": str(frame)})
        position = greeter_button(frame.read_bytes())
        if position and position == previous:
            break
        previous = position
        time.sleep(0.5)
    else:
        raise RuntimeError(f"UFlinux authentication UI did not appear in {frame.name}")
    for character in "uflinux-test-password":
        press_key(request, "minus" if character == "-" else character)
    start = time.monotonic()
    press_key(request, "ret")
    return start


def graphical_login(child, state):
    """Use the installed greeter's controls; leave autologin disabled."""
    with qmp(state) as request:
        login_start = submit_focused_password(request, state / "greeter.ppm")
    # Do not flood the serial console with the harness transfer while the new
    # graphical session is still authenticating or starting its compositor.
    guest(child, "for i in $(seq 1 90); do pgrep -u alice -f '^/usr/bin/uflinux-desktop --daemon' >/dev/null && exit 0; sleep 1; done; echo 'Installed graphical session did not start'; exit 1")
    guest(child, 'for i in $(seq 1 900); do test ! -s /run/user/$(id -u alice)/uflinux-panel-painted || exit 0; sleep 0.1; done; exit 1')
    return time.monotonic() - login_start


def graphical_unlock(child, state, out):
    """Lock through UFlinux Compositor and verify that PAM returns to the same desktop."""
    guest(child, 'test "$(stat -c %U:%G:%a /etc/shadow)" = root:shadow:640')
    guest(child, 'test ! -r /etc/shadow', admin=False)
    desktop = "pgrep -u alice -f '^/usr/bin/uflinux-desktop --daemon'"
    locker = "pgrep -u alice -f '^/usr/bin/uflinux-lockscreen --lock$'"
    marker = '/run/user/$(id -u alice)/uflinux-locked'
    guest(child, f'test "$(cat /var/lib/uflinux-lockscreen/last-user)" = alice; '
                 f'{desktop} > /run/desktop-before-lock; test -s /run/desktop-before-lock')
    with qmp(state) as request:
        request("send-key", {"keys": [{"type": "qcode", "data": key} for key in ("meta_l", "l")]})
    guest(child, f'for i in $(seq 1 60); do test -d {marker} && {locker} && exit 0; '
                 'sleep 1; done; echo "The UFlinux locker did not start"; exit 1')
    with qmp(state) as request:
        submit_focused_password(request, (out / "lock-screen.ppm").resolve())
    guest(child, f'for i in $(seq 1 60); do if test ! -e {marker} && ! {locker}; then '
                 f'{desktop} | cmp - /run/desktop-before-lock; exit 0; fi; '
                 'sleep 1; done; echo "The desktop did not unlock"; exit 1')


def keyring_login(child):
    guest(child, r"""
        pid=$(pgrep -u alice -f '^/usr/bin/uflinux-desktop --daemon')
        bus=$(tr '\000' '\n' < "/proc/$pid/environ" | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p')
        test -n "$bus"
        export DBUS_SESSION_BUS_ADDRESS="$bus"
        alias=$(gdbus call --session --timeout 30 --dest org.freedesktop.secrets \
            --object-path /org/freedesktop/secrets --method org.freedesktop.Secret.Service.ReadAlias default)
        path=$(printf '%s\n' "$alias" | sed -n "s/.*'\([^']*\)'.*/\1/p")
        test -n "$path" && test "$path" != /
        gdbus call --session --timeout 10 --dest org.freedesktop.secrets --object-path "$path" \
            --method org.freedesktop.DBus.Properties.Get org.freedesktop.Secret.Collection Locked | grep -qw false
    """, admin=False, timeout=60)


def start(args, state, log, installed=False, usb=False):
    cmd = command(args, state, installed, usb)
    log.write(shlex.join(cmd) + "\n")
    child = pexpect.spawn(cmd[0], cmd[1:], encoding="utf-8", codec_errors="replace", timeout=args.timeout)
    child.logfile = log
    child.themed_menu_state = state
    return child


def console_tail(log, limit=2000):
    """The console as the machine last wrote it, without the escapes and menu
    padding that make a boot log unreadable. A stage waiting for a screen that
    never appeared reports only a timeout, and the console is the one thing that
    says why."""
    log.flush()
    text = Path(log.name).read_text(errors="replace")
    text = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]|\x1b[()][A-Za-z0-9]|\x1b[=>]", "", text)
    text = re.sub(r"[^\S\n]+", " ", text)
    return "\n".join(line.strip() for line in text.strip().splitlines())[-limit:]


def choose_grub(child, key, previous=None):
    state = getattr(child, "themed_menu_state", None)
    if state is None:
        child.expect_exact("Try or install UFlinux")
        child.send(key)
        return
    # A full blue selection row plus the dark panel distinguish the menu
    # from both the firmware logo and the small Plymouth spinner.
    path = (state / "grub-screen.ppm").resolve()
    for _ in range(300):
        time.sleep(.1)
        if not (state / "qmp.sock").exists():
            continue
        with qmp(state) as request:
            request("screendump", {"filename": str(path)})
            frame = path.read_bytes().split(b"\n", 3)[-1]
            if frame.count(bytes.fromhex("3584e4")) < 9000 or frame.count(bytes.fromhex("222226")) < 50000:
                continue
            # Exclude the clock. Wait for the selected row to change before
            # sending an Advanced options shortcut on slow firmware.
            start = frame.index(bytes.fromhex("3584e4"))
            selection = frame[start:start + len(frame) // 16]
            if selection != previous:
                press_key(request, key)
                return selection
    raise RuntimeError("The graphical GRUB menu did not appear")


def grub_mode_smoke(args, state, log, installed, key, expected):
    child = start(args, state, log, installed=installed, usb=not installed)
    try:
        main_menu = choose_grub(child, "a") if installed and key in ("d", "t") else None
        choose_grub(child, key, previous=main_menu)
        login(child, "alice" if installed else "live",
              "uflinux-test-password" if installed else "live")
        if installed:
            child.sendline("doas true")
            child.expect(PASSWORD_PROMPT)
            child.sendline("uflinux-test-password")
            child.expect(SHELL_PROMPT)
        guest(child, "grep -qw plymouth.enable=0 /proc/cmdline; " + expected)
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)
    finally:
        child.close(force=True)


def serial_installer_session(child, serial, log, *, shut_down=True):
    """Drive the installer on a machine whose only console is a serial line.

    Every wait in it is for the installer's own screen, so a timeout means the
    console stayed blank, and the log is the only evidence of what the machine
    sent. It goes into the job report instead of only the artifact directory."""
    try:
        _serial_installer_session(child, serial, shut_down=shut_down)
    except (pexpect.TIMEOUT, pexpect.EOF):
        raise RuntimeError("The serial installer went silent. Console said:\n"
                           + console_tail(log)) from None


def _serial_installer_session(child, serial, *, shut_down):
    choose_grub(child, "t")
    # A program that repaints cells sends no whole screen, so the waits judge the
    # screen itself: the welcome screen's action is what proves the wizard started
    # rather than a login prompt, and the keyboard step what proves a key arrived.
    screen = ConsoleScreen()
    try:
        wait_for_screen(child, screen, "Open Live Shell")
    except RuntimeError:
        if screen.shows("login:"):
            raise RuntimeError("The serial console prompted for login before starting the installer") from None
        raise
    child.sendcontrol("n")
    wait_for_screen(child, screen, "Keyboard layout")
    child.sendcontrol("p")
    wait_for_screen(child, screen, "Open Live Shell")
    child.send("\x1b[B\r")
    child.expect(SHELL_PROMPT)
    guest(child, f'test "$(id -un)" = live; test "$(tty)" = /dev/{serial}', admin=False)
    child.sendline("exit")
    login(child, "live", "live")
    guest(child, f"test \"$(tty)\" = /dev/{serial}; "
                 "grep -qw uflinux.installer=both /proc/cmdline; "
                 "if rc-service greetd status; then exit 1; fi; "
                 "test -d /run/uflinux-text-installer-started-serial")
    if shut_down:
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)


def live_installer_console_smoke(args, state, log):
    with start(args, state, log, usb=True) as child:
        serial_installer_session(child, "ttyS0", log, shut_down=False)
        guest(child, "grep -qw uflinux.installer=both /proc/cmdline; if rc-service greetd status; then exit 1; fi; "
                     "for i in $(seq 1 30); do "
                     "pid=$(pgrep -u live -f '^/usr/bin/uflinux-installer-tui --boot-console$') || { sleep 1; continue; }; "
                     "[ \"$(readlink /proc/$pid/fd/0)\" = /dev/tty2 ] && "
                     "[ \"$(cat /sys/class/tty/tty0/active)\" = tty2 ] && exit 0; done; exit 1")
        with qmp(state) as request:
            press_key(request, "down")
            press_key(request, "ret")
        guest(child, "for i in $(seq 1 30); do "
                     "pid=$(pgrep -u live -f '^/bin/ash -l$') || { sleep 1; continue; }; "
                     '[ "$(readlink /proc/$pid/fd/0)" = /dev/tty2 ] && exit 0; done; exit 1')
        with qmp(state) as request:
            request("send-key", {"keys": [{"type": "qcode", "data": "ctrl"},
                                          {"type": "qcode", "data": "d"}]})
        guest(child, "for i in $(seq 1 30); do "
                     "! pgrep -u live -f '^/usr/bin/uflinux-installer-tui --boot-console$' && "
                     "pgrep -f '^/sbin/getty 38400 tty2 linux$' >/dev/null && exit 0; sleep 1; done; exit 1")
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)


def text_install_reboot_smoke(args, state, log):
    state = state / "text-installer"
    state.mkdir()
    with (state / "target.raw").open("wb") as disk:
        disk.truncate(12 * 1024**3)
    screen = ConsoleScreen()
    with start(args, state, log, usb=True) as child:
        choose_grub(child, "t")
        # The welcome screen's own action is what proves the wizard started rather
        # than a login prompt; from there every wait is for the page a key opens.
        wait_for_screen(child, screen, "Open Live Shell")
        wizard_next(child, screen, "Keyboard layout")
        wizard_next(child, screen, "Find a city or time zone")
        wizard_next(child, screen, "/dev/vda")
        # The page holds its cursor on the first disk that can be installed to, so
        # Enter here is the disk and not the media the machine was started from.
        press_for_screen(child, screen, "\r", "[x]", (60, 60, 60))
        wizard_next(child, screen, "Your name")
        # Enter opens a field, Ctrl-U clears what the wizard suggested, Tab commits it
        # and moves on. All three are one byte, and a field left open would swallow the
        # keystrokes of the pages that follow.
        for value in ("Alice", "alice", "uflinux-text", "uflinux-test-password",
                      "uflinux-test-password"):
            child.send("\r\x15" + value + "\t")
        wizard_next(child, screen, "Selected suites")
        wizard_next(child, screen, "Review disk changes")
        press_for_screen(child, screen, "\t", "I understand the listed disk changes", (30, 30))
        child.send(" ")
        # Storage preparation can finish between two console reads. The log
        # control stays visible through every phase of the running installer.
        wizard_next(child, screen, "Scroll log")
        wait_for_screen(child, screen, "Installation complete", "Restart now", timeout=1800)
        child.send("\r")
        if child.expect([pexpect.EOF, "Restart failed", "Interactive authentication required"]) != 0:
            raise RuntimeError("The terminal installer failed to reboot the live system")
    with start(args, state, log, installed=True) as child:
        login(child, "alice", "uflinux-test-password")
        guest(child, root_filesystem("xfs") + " && test -s /run/uflinux-pool" + '; test "$(hostname)" = uflinux-text', admin=False)


def oem_install_smoke(args, state, log):
    """Cover both halves of an OEM handoff and a subsequent ordinary boot."""
    state = state / "oem"
    state.mkdir()
    with (state / "target.raw").open("wb") as disk:
        disk.truncate(12 * 1024**3)
    screen = ConsoleScreen()
    with start(args, state, log, usb=True) as child:
        choose_grub(child, "t")
        wait_for_screen(child, screen, "OEM installation")
        press_for_screen(child, screen, "\t\t\t\r", "/dev/vda", (120,))
        press_for_screen(child, screen, "\r", "[x]", (60, 60, 60))
        wizard_next(child, screen, "Review disk changes")
        press_for_screen(child, screen, "\t", "I understand the listed disk changes", (30, 30))
        child.send(" ")
        wizard_next(child, screen, "Scroll log")
        wait_for_screen(child, screen, "Installation complete", "Shut Down", timeout=1800)
        child.send("\r")
        child.expect(pexpect.EOF)
    with start(args, state, log, installed=True) as child:
        complete_first_boot(child)
        guest(child, 'test "$(id -un)" = alice; test "$(hostname)" = uflinux-oem; '
                     'if id user || id live || apk info -e uflinux-install; then exit 1; fi; '
                     'test ! -f /var/lib/uflinux/oobe/pending; '
                     'test ! -f /etc/doas.d/uflinux-oobe.conf; '
                     'test -x /usr/bin/uflinux-oobe; test ! -e /usr/bin/uflinux-installer; '
                     'test ! -e /usr/libexec/uflinux-installer-backend; test ! -e /usr/sbin/uflinux-install; '
                     'grep -q "tty2::respawn:/sbin/getty " /etc/inittab', admin=False)
        guest(child, "true")
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)
    with start(args, state, log, installed=True) as child:
        login(child, "alice", "uflinux-test-password")
        guest(child, 'test "$(hostname)" = uflinux-oem', admin=False)


def prepare_thin(root, boot):
    return (f"vg=$(/usr/libexec/uflinux-storage create /dev/vda{root}); "
            "vgchange --deltag uflinux_managed $vg; mount /dev/$vg/root /mnt; "
            f"mkdir /mnt/home /mnt/boot; mount /dev/$vg/home /mnt/home; mount /dev/vda{boot} /mnt/boot")

def guided_install_smoke(args, state, log, filesystem, method):
    state = state / f"installer-{filesystem}-{method}"
    state.mkdir()
    completion = True
    with (state / "target.raw").open("wb") as disk:
        disk.truncate(12 * 1024**3)
    with start(args, state, log) as child:
        login(child, "live", "live")
        if method == "kiosk":
            transfer(child, ROOT / "tests/kiosk-install-smoke.py", "/run/kiosk-install-smoke.py")
            guest(child, "chmod 644 /run/kiosk-install-smoke.py")
            wizard = "python3 /run/kiosk-install-smoke.py"
            guest(child, wizard, admin=False)
            with qmp(state) as request:
                for _ in range(48):
                    status = guest(child, wizard + " focus", admin=False)
                    if "DISK_ACKNOWLEDGED" in status:
                        break
                    press_key(request, "spc" if "DISK_CONFIRM_FOCUSED" in status else "tab")
                else:
                    raise RuntimeError("Could not confirm the reviewed test disk")
            try:
                # The guest can spend 90 seconds reaching Install and 1,500
                # waiting for completion, plus up to one probe at each deadline.
                guest(child, wizard + " finish", admin=False, timeout=1710)
            except (RuntimeError, pexpect.TIMEOUT) as failure:
                with qmp(state) as request:
                    frame = Path(log.name).with_name("guided-install-failure.ppm")
                    request("screendump", {"filename": str(frame)})
                if isinstance(failure, pexpect.TIMEOUT):
                    raise RuntimeError(f"Graphical installer did not return. Screenshot saved at {frame}") from failure
                print("kiosk install reported no completion page:\n" + console_tail(log)[-1500:])
                completion = False
            guest(child, "pgrep -u live -f ^/usr/bin/uflinux-compositor")
        else:
            transfer(child, ROOT / "tests/gui-install-smoke.py", "/run/gui-install-smoke.py")
            guest(child, f"python3 /run/gui-install-smoke.py {args.mode} {filesystem} {method}")
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)
    with start(args, state, log, installed=True) as child:
        login(child, "alice", "uflinux-test-password")
        guest(child, root_filesystem(filesystem) + " && test -s /run/uflinux-pool" + '; test "$(hostname)" = uflinux-gui',
              admin=False)
    # Release the disposable disk before starting the next installation.
    shutil.rmtree(state)
    return completion


SPLASH_HANDOFF = """
state=/run/uflinux-splash
if [ ! -f "$state/completed" ] || [ ! -f "$state/shown" ] || pgrep -l -x plymouthd; then
    echo 'Expected a shown and completed splash with no Plymouth daemon remaining'
    ls -la "$state" || :
    cat "$state/daemon.log" || :
    ps -o pid,ppid,stat,comm | awk '$NF == "plymouthd"' || :
    # The handoff service is in the default runlevel, so anything that stopped the
    # boot runlevel shows up as a splash that never finished. The fstab the
    # installer left behind is what fsck acted on, and rc-status says how far the
    # boot actually got.
    echo 'installed fstab:'
    cat /etc/fstab || :
    echo 'boot runlevel:'
    rc-status boot || :
    exit 1
fi
"""


def wait_handoff(child, live=False, *, overlay=True, state=None, out=None):
    # The wait is a bound rather than an expectation: it leaves as soon as the handoff is
    # over. How long a machine may take to finish it is what the boot itself reports, and
    # a machine that is emulating its own processor to run this test is given the minutes
    # it is obviously spending rather than the seconds a real one needs.
    guest(child, """
        for i in $(seq 1 300); do
            if [ -f /run/uflinux-splash/completed ] && [ ! -e /run/uflinux-splash/started ] &&
                [ ! -e /run/uflinux-first-frame ] && [ ! -d /run/uflinux-handoff ]; then break; fi
            sleep 1
        done
    """ + SPLASH_HANDOFF)
    if not live:
        # Each check on its own is a file test that says nothing about why the
        # handoff was not the smooth one, so the state the daemon left behind is
        # printed rather than guessed at from the console recording.
        try:
            guest(child, """
                state=/run/uflinux-splash
                if grep -qw 'uflinux[.]smooth_boot=1' /proc/cmdline &&
                    grep -q '^Presented greeter crossfade$' "$state/daemon.log" &&
                    test ! -e "$state/released" && test ! -e /run/uflinux-first-frame &&
                    test ! -d /run/uflinux-handoff; then exit 0; fi
                echo 'Expected a smooth boot handed off to a crossfaded greeter'
                echo 'kernel command line:'
                cat /proc/cmdline
                echo 'splash state:'
                ls -la "$state" || :
                echo 'daemon log:'
                cat "$state/daemon.log" || :
                echo 'greeter log:'
                cat "$state/greeter.log" || :
                echo 'greeter processes:'
                ps www | grep -E 'greetd|uflinux-compositor|uflinux-lockscreen' | grep -v grep || :
                echo 'handoff directory:'
                ls -la /run/uflinux-handoff || :
                exit 1
            """)
        except RuntimeError:
            # Once the daemon has cleaned its state away the screen is the only
            # witness left, so record what the greeter actually drew. A guest that is
            # too busy to answer its monitor must not become the reason the handoff is
            # reported as failing, because the reason is already printed above.
            try:
                if state is not None and out is not None:
                    with qmp(state) as request:
                        request("screendump", {"filename": str(out / "handoff-failure.ppm")})
            except (OSError, RuntimeError) as error:
                print("Could not capture the screen of the failed handoff:", error, file=sys.stderr)
            raise
    else:
        check_live_root(child, overlay)


def check_live_root(child, overlay=True):
    if not overlay:
        # A failed SquashFS check still boots live, using the offline APKs.
        guest(child, "grep -q ' / tmpfs ' /proc/mounts && test -e /run/uflinux-live")
    else:
        guest(child, """
            grep -q ' / overlay ' /proc/mounts &&
            grep -q ' /run/desktop squashfs ro,' /proc/mounts &&
            grep -q ' /run/changes tmpfs ' /proc/mounts &&
            touch /etc/.overlay-test && test -f /run/changes/upper/etc/.overlay-test &&
            rm /etc/.overlay-test && df -ki / && df -k /
        """)


def splash_smoke(child, state, out):
    # Verify real boot handoff, then reopen only inside this disposable guest to
    # capture two frames without inserting any artificial production boot delay.
    #
    # The greeter session owns the DRM master on tty1, and it only hands the
    # console back when kiosk exits, which OpenRC does not wait for. Give the
    # compositor a moment to leave, otherwise plymouthd loses the VT and the
    # re-open below fails for a reason unrelated to the boot splash itself.
    guest(child, SPLASH_HANDOFF + "rc-service greetd stop; "
                 "for n in $(seq 1 15); do pgrep -f ^/usr/bin/uflinux-compositor >/dev/null || break; sleep 1; done; "
                 "chvt 1 || :")
    # Every probe is individually tolerated: guest() runs the script under sh -e, so a
    # single unsupported path would abort the trace before the daemon log is printed.
    diagnostics = ("cat /proc/cmdline || :; ls -l /dev/dri /dev/fb[0-9] 2>&1 || :; "
                   "grep -w drm /proc/devices || :; cat /sys/class/vtconsole/vtcon*/name 2>&1 || :; "
                   "loginctl list-sessions 2>&1 || :; pgrep -l -x plymouthd || :; pgrep -l -f ^/usr/bin/uflinux-compositor || :; "
                   "dmesg | tail -40 || :; ls -l /run/uflinux-splash || :; "
                   "plymouth --ping || :; echo uflinux-splash-daemon-log:; "
                   "cat /run/uflinux-splash/daemon.log 2>&1 || :")
    restart = "/usr/libexec/uflinux-bootsplash start; test -f /run/uflinux-splash/started; plymouth --ping"
    try:
        # uflinux-bootsplash never fails its own exit code, and it logs the reason it
        # gave up only into its private state directory, so a bare non-zero return
        # cannot say whether plymouthd or show-splash lost the VT. The greeter can
        # still be releasing tty1 when the first attempt runs, so retry once after a
        # longer settle before treating the re-open as broken.
        try:
            guest(child, restart)
        except RuntimeError:
            time.sleep(5)
            guest(child, restart)
        frames = []
        with qmp(state) as request:
            for number in (1, 2):
                time.sleep(0.4)
                path = out / f"bootsplash-{number}.ppm"
                request("screendump", {"filename": str(path)})
                frames.append(path.read_bytes())
        if frames[0] == frames[1]:
            raise RuntimeError("Boot spinner did not animate between captured frames")
        magic, dimensions, maximum, pixels = frames[0].split(b"\n", 3)
        if magic != b"P6" or maximum != b"255":
            raise RuntimeError("Unexpected QEMU splash screenshot format")
        blue = sum(b > 120 and g > 50 and r < 80 for r, g, b in zip(pixels[::3], pixels[1::3], pixels[2::3]))
        white = sum(min(r, g, b) > 200 for r, g, b in zip(pixels[::3], pixels[1::3], pixels[2::3]))
        if blue < 20 or white < 300:
            raise RuntimeError("Splash screenshot lacks the blue spinner or original white artwork")
    except RuntimeError as failure:
        context = guest(child, diagnostics)
        raise RuntimeError(str(failure) + "\n" + context) from None
    finally:
        try:
            guest(child, "/usr/libexec/uflinux-bootsplash stop\n" + SPLASH_HANDOFF)
        finally:
            guest(child, "rc-service greetd start")
    return {"animated_frames": True, "original_logo_visible": True, "handoff_without_daemon": True,
            "dimensions": dimensions.decode(), "blue_pixels": blue, "white_pixels": white}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=["x86_64"], required=True)
    parser.add_argument("--iso", required=True)
    parser.add_argument("--mode", choices=["bios", "uefi"], required=True)
    parser.add_argument("--outdir", default="out/vm")
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--network-tests", action="store_true", help="Run real hwsim Wi-Fi tests in the disposable x86_64 VM")
    args = parser.parse_args()
    source_iso=Path(args.iso).resolve()
    out = Path(args.outdir).resolve() / args.arch / args.mode
    out.mkdir(parents=True, exist_ok=True)
    (out / "verified.json").unlink(missing_ok=True)
    child = None
    settings_metrics = None
    installed_root_mib = None
    network_clock = None
    power_report = None
    performance_report = None
    splash_report = None
    try:
        with tempfile.TemporaryDirectory(prefix="uflinux-vm-") as temporary, (out / "console.log").open("w") as log:
            state = Path(temporary)
            snapshot=state/'boot.iso'
            try: os.link(source_iso,snapshot)
            except OSError: shutil.copyfile(source_iso,snapshot)
            iso_digest=sha(snapshot);iso_bytes=snapshot.stat().st_size
            args.iso=str(snapshot)
            with (state / "target.raw").open("wb") as disk:
                # Sparse, so this costs the runner only what the installation
                # writes. The root partition below is sized from the minimum
                # docs/installing.md tells a user to give an installed machine:
                # a desktop that does not fit in less than that is a real install
                # failure rather than a fixture detail, and on the architectures
                # with the largest binaries it is a close one.
                disk.truncate(12 * 1024**3)
            began = time.monotonic()
            child = start(args, state, log)
            with trace(state, out, "live", require_animation=True):
                login(child, "live", "live")
                boot_seconds = time.monotonic() - began
                wait_handoff(child, live=True)
            live_report = try_live_desktop(child, state, out, began)
            log.flush()
            check_boot_errors(Path(log.name).read_text())
            guest(child, "df -h /; df -i /")
            guest(child, "test -e /run/uflinux-live; test $(id -un) = root; ! rc-service sshd status")
            guest(child, "! apk info -e uflinux-ananicy && test ! -e /etc/init.d/ananicy-cpp")
            if args.mode == "uefi":
                guest(child, "rc-service hwclock status; hwclock --show")
            musl = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
            guest(child, f"apk info -e musl={musl} musl-utils={musl}")
            guest(child, "apk info -e uflinux-install " + shlex.join(DESKTOP_PACKAGES))
            guest(child, "! apk info -e hylki")
            guest(child, '. /etc/rc.conf.d/uflinux.conf; test "$rc_parallel" = YES; apk info -e linux-firmware-i915 linux-firmware-amdgpu linux-firmware-ath11k')
            guest(child, "test -x /usr/bin/uflinux-desktop")
            guest(child, "connmanctl state; connmanctl services")
            guest(child, "for name in ntpd NetworkManager chronyd openntpd wpa_supplicant; do "
                         "if pgrep -x \"$name\"; then echo \"Unexpected service: $name\"; exit 1; fi; done")
            guest(child, "for n in $(seq 1 30); do pgrep -f '^/usr/bin/uflinux-compositor .*--role=desktop' >/dev/null && pgrep -f '[u]flinux-desktop --daemon' >/dev/null && break; sleep 1; done; if ! pgrep -f '^/usr/bin/uflinux-compositor .*--role=desktop' || ! pgrep -f '[u]flinux-desktop --daemon'; then "
                         "rc-status; cat /var/log/messages; "
                         "find /var/log -type f \\( -name '*greet*' \\) "
                         "-exec tail -80 {} ';'; dmesg | tail -100; exit 1; fi")
            # The serial login does not inherit the graphical session's private
            # bus. The process can appear before it has registered Settings.
            guest(child, r"""
                for n in $(seq 1 30); do
                    if pid=$(pgrep -u live -f '^/usr/bin/uflinux-desktop --daemon'); then
                        bus=$(tr '\000' '\n' < "/proc/$pid/environ" | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p')
                        if [ -n "$bus" ] && DBUS_SESSION_BUS_ADDRESS="$bus" uflinux-settingsctl status >/dev/null; then
                            exit 0
                        fi
                    fi
                    sleep 1
                done
                echo 'Live Settings service did not answer on the desktop session bus'
                exit 1
            """, admin=False)
            if args.network_tests:
                guest(child, "touch /run/uflinux-test-vm; apk add hostapd dnsmasq iw py3-gobject3")
                transfer(child, ROOT / "tests/settings-network-vm.py", "/run/uflinux-settings-network.py")
                radio = guest(child, "python3 /run/uflinux-settings-network.py")
                transfer(child, ROOT / "tests/settings-clock-vm.py", "/run/uflinux-settings-clock.py")
                clock = guest(child, "python3 /run/uflinux-settings-clock.py")
                network_clock = {"network": json.loads(re.search(r"UFLINUX_NETWORK_VM:(\{[^\r\n]*\})", radio).group(1)),
                                 "clock": json.loads(re.search(r"UFLINUX_CLOCK_VM:(\{[^\r\n]*\})", clock).group(1))}
                (out / "network-clock.json").write_text(json.dumps(network_clock, indent=2) + "\n")
            # The boot splash test takes the console away from whatever session is
            # logged in on tty1. The installer-to-UFlinux Compositor handoff is one greetd
            # initial session. Restarting greetd returns to the greeter, so all
            # checks that require the desktop session must run before this.
            splash_report = splash_smoke(child, state, out)
            if args.mode == "uefi":
                layout = ["size=512M,type=U", "size=1G,type=L", "size=8G,type=L", "size=64M,type=L"]
                root_part, boot_part, keep_part = 3, 2, 4
            else:
                layout = ["size=1M,type=21686148-6449-6e6f-744e-656564454649", "size=1G,type=L",
                          "size=8G,type=L", "size=64M,type=L"]
                root_part, boot_part, keep_part = 3, 2, 4
            guest(child, "test -b /dev/vda; printf '%s\\n' " + " ".join(shlex.quote(x) for x in ["label: gpt", *layout]) + " | sfdisk /dev/vda")
            boot_part = 1 if args.mode == "uefi" else boot_part
            guest(child, f"mkfs.vfat -F32 /dev/vda{boot_part}; " + prepare_thin(root_part, boot_part))
            guest(child, f"printf UFLINUX_PRESERVE_PARTITION | dd of=/dev/vda{keep_part} conv=notrunc status=none")
            hash_output = guest(child, f"sha256sum /dev/vda{keep_part} | tee /tmp/preserved.sha256; sfdisk --dump /dev/vda > /tmp/table.before")
            preserved_hash = re.search(r"([0-9a-f]{64})\s+/dev/vda" + str(keep_part), hash_output).group(1)
            guest(child, f"! uflinux-install --target /mnt --user live --dry-run; uflinux-install --target /mnt --user alice --boot-mode {args.mode} --boot-disk /dev/vda --dry-run")
            install_to_mounted_target(child, args.mode)
            guest(child, "test $(findmnt -n -o FSTYPE /mnt) = xfs; ! grep -q '^live:' /mnt/etc/passwd; ! grep -q initial_session /mnt/etc/greetd/config.toml; sha256sum -c /tmp/preserved.sha256; sfdisk --dump /dev/vda > /tmp/table.after; cmp /tmp/table.before /tmp/table.after")
            # New target package accounts must be reserved before disk erasure.
            guest(child, """awk -F: 'NR==FNR {reserved[$1]=1; next}
                $1 != "alice" && !($1 in reserved) {print "Unreserved account", $1; exit 1}' """
                "/usr/share/uflinux/reserved-logins /mnt/etc/passwd")
            # The measurement arch-boot-smoke.py records on the other
            # architectures, so the two can be compared against the size the
            # installer documents. Read back from a file: the console is 80
            # columns wide and wraps a long line wherever it happens to fall.
            guest(child, "df -Pm /mnt | awk 'NR == 2 { print $3 }' > /tmp/used-mib")
            installed_root_mib = int(guest(child, "cat /tmp/used-mib").strip().splitlines()[-1])
            if args.mode == "uefi":
                guest(child, "test -s /mnt/boot/EFI/BOOT/BOOT*.EFI; test -s /mnt/boot/grub/grub.cfg; ls -lh /mnt/boot/initramfs-uflinux-x86_64; efibootmgr -v")
            guest(child, "grep -q uflinux-debug /mnt/boot/grub/grub.cfg; grep -q rc_runlevel=tty /mnt/boot/grub/grub.cfg; test -s /mnt/boot/grub/themes/uflinux/Ubuntu-Regular-18.pf2; test -s /mnt/boot/grub/themes/uflinux/normal-advanced-2.txt")
            # A machine that has just been installed boots straight through the
            # boot loader, and the memory tester belongs to the media it came
            # from rather than to the disk it was written to: the installer never
            # copies the payload over, and it drops one an earlier release left
            # behind. The generator still writes the entry, behind a GRUB-side
            # `if [ -f ]` on the payload, so what is checked here is that no entry
            # is offered unconditionally rather than that the word is absent.
            # One check per call, because four ways to fail in one command is one
            # message about four different things, and what the machine will
            # actually do at its next boot is worth having in the log either way.
            guest(child, "cat /mnt/etc/uflinux/boot.conf; ls -l /mnt/boot/grub")
            guest(child, "grep -q '^set timeout_style=hidden$' /mnt/boot/grub/grub.cfg")
            guest(child, "grep -q '^set uflinux_menu=0$' /mnt/boot/grub/grub.cfg")
            guest(child, "grep -q '^boot_menu=hidden$' /mnt/etc/uflinux/boot.conf")
            guest(child, "! grep -q '^menuentry.*[Mm]emtest' /mnt/boot/grub/grub.cfg")
            guest(child, "test ! -e /mnt/boot/grub/memtest86plus")
            # Install only the measurement harness interpreter from the signed
            # media. Opening the complete online index can pull kernel firmware
            # recommendations unrelated to this controlled memory test.
            guest(child, 'repo=; for marker in /media/*/apks/.boot_repository; do [ ! -f "$marker" ] || repo=${marker%/.boot_repository}; done; test -n "$repo"; apk --root /mnt --no-network --repositories-file /dev/null --repository "$repo" add python3')
            guest(child, "sync; umount -R /mnt")
            child.sendline("doas poweroff")
            child.expect(pexpect.EOF)
            child.close()
            installed_start = time.monotonic()
            child = start(args, state, log, installed=True)
            with trace(state, out, "installed", require_animation=True):
                login(child, "alice", "uflinux-test-password")
                guest(child, 'case "$(uname -r)" in *-uflinux-x86_64) ;; *) exit 1 ;; esac', admin=False)
                # No key was sent on the way in, so this shell being on the default
                # entry is the fast path: the boot loader drew no menu and the machine
                # never stopped between the firmware and the startup animation.
                guest(child, "grep -qw splash /proc/cmdline; ! grep -qw loglevel=7 /proc/cmdline",
                      admin=False)
                guest(child, f"apk info -e musl={musl} musl-utils={musl}", admin=False)
                guest(child, root_filesystem("xfs") + " && test -s /run/uflinux-pool" + "; test ! -e /run/uflinux-live; ! id live; apk info -e "
                      + shlex.join(DESKTOP_PACKAGES) + " linux-firmware-i915 linux-firmware-amdgpu linux-firmware-ath11k",
                      admin=False)
                guest(child, "! apk info -e uflinux-install", admin=False)
                guest(child, "! apk info -e hylki", admin=False)
                # Authenticate doas normally before invoking the root-only test harness.
                guest(child, '. /etc/rc.conf.d/uflinux.conf; test "$rc_parallel" = YES', admin=False)
                child.sendline("doas true")
                child.expect(PASSWORD_PROMPT)
                child.sendline("uflinux-test-password")
                child.expect(SHELL_PROMPT)
                wait_handoff(child, state=state, out=out)
            splash_report["installed_handoff_without_daemon"] = True
            try:
                handoff_seconds = time.monotonic() - installed_start
                panel_seconds = graphical_login(child, state)
                keyring_login(child)
                collect_idle(child, out / "session-idle-512m.json")
                transfer(child, ROOT / "tests/scheduling-vm.py", "/run/uflinux-scheduling-test.py")
                guest(child, "python3 /run/uflinux-scheduling-test.py", timeout=60)
                graphical_unlock(child, state, out)
                transfer(child, ROOT / "tests/settings-installed.py", "/run/uflinux-settings-installed.py")
                guest(child, "python3 /run/uflinux-settings-installed.py")
            except RuntimeError:
                # Preserve the greeter/session state before the temporary VM
                # is removed, so login failures can be diagnosed directly.
                try:
                    with qmp(state) as request:
                        request("screendump", {"filename": str(out / "installed-failure.ppm")})
                    diagnostics = guest(child, "ps -o pid,user,comm,args; ls -al /run/user/1000 || true; tail -80 /var/log/messages")
                    (out / "installed-failure.txt").write_text(diagnostics)
                except (OSError, RuntimeError, pexpect.ExceptionPexpect) as error:
                    print("Could not collect installed-session diagnostics:", error, file=sys.stderr)
                raise
            metrics = guest(child, "cat /run/uflinux-settings-installed.json")
            records = re.search(r"UFLINUX_INSTALLED_METRICS:(\{[^\r\n]*\})", metrics)
            if not records:
                raise RuntimeError("Installed Settings metrics were not recorded")
            settings_metrics = json.loads(records.group(1))
            (out / "settings-512m.json").write_text(json.dumps(settings_metrics, indent=2) + "\n")
            collect_idle(child, out / "session-warmed-512m.json")
            # A real modifier-release opens the installed launcher on the
            # compositor-selected monitor; preserve a clean desktop screenshot.
            with qmp(state) as request:
                request("send-key", {"keys":[{"type":"qcode","data":"meta_l"}],"hold-time":100})
            time.sleep(3)
            with qmp(state) as request:
                request("screendump", {"filename":str(out / "start-menu.ppm")})
                request("send-key", {"keys":[{"type":"qcode","data":"meta_l"}],"hold-time":100})
            time.sleep(1)
            # The resident desktop registers polkit after its first panel frame.
            # Opening Settings here races its window against the modal prompt.
            transfer(child, ROOT / "tests/settings-auth-vm.py", "/run/uflinux-settings-auth.py")
            for action in ("cancel", "grant"):
                command_line = "python3 /run/uflinux-settings-auth.py "
                reply = guest(child, command_line + "start-" + action)
                dialog = json.loads(re.search(r"AUTH_DIALOG:(\{[^\r\n]*\})", reply).group(1))
                frame = (out / f"authorization-{action}.ppm").resolve()
                with qmp(state) as request:
                    for _ in range(72):
                        request("screendump", {"filename": str(frame)})
                        controls = auth_controls(frame.read_bytes(), dialog)
                        if controls:
                            break
                        time.sleep(0.5)
                    else:
                        raise RuntimeError(f"Authenticate button did not paint in {dialog}")
                    entry, authenticate = controls
                    if action == "cancel":
                        # Click the first button in the same row, without a global shortcut.
                        click(request, (dialog["x"] + 60, *authenticate[1:]))
                    else:
                        # The agent explicitly focuses the password entry. Use
                        # its default widget just like the greeter and locker.
                        password = "uflinux-test-password"
                        private = (state / "input.ppm").resolve()
                        lengths = []
                        for i, character in enumerate(password, 1):
                            key = "minus" if character == "-" else character
                            # Queue both edges together so a stalled runner
                            # cannot leave the key down past auto-repeat.
                            request("input-send-event", {"events": [
                                {"type": "key", "data": {"down": down,
                                 "key": {"type": "qcode", "data": key}}}
                                for down in (True, False)]})
                            for _ in range(5):
                                time.sleep(0.15)
                                request("screendump", {"filename": str(private)})
                                length = masked_length(private.read_bytes(), dialog, entry)
                                private.unlink()
                                if length >= i:
                                    break
                            lengths.append(length)
                        print("GTK masked character counts:", lengths, flush=True)
                        press_key(request, "ret")
                guest(child, command_line + "check-" + action)
            transfer(child, ROOT / "tests/service-recovery-vm.py", "/run/service-recovery-vm.py")
            guest(child, "touch /run/uflinux-test-vm; python3 /run/service-recovery-vm.py")
            transfer(child, ROOT / "tests/settings-power-vm.py", "/run/uflinux-settings-power.py")
            power = guest(child, "python3 /run/uflinux-settings-power.py")
            power_report = json.loads(re.search(r"UFLINUX_POWER_VM:(\{[^\r\n]*\})", power).group(1))
            transfer(child, ROOT / "tests/settings-performance-vm.py", "/run/uflinux-settings-performance.py")
            performance = guest(child, "python3 /run/uflinux-settings-performance.py")
            performance_report = json.loads(re.search(r"UFLINUX_PERFORMANCE_VM:(\{[^\r\n]*\})", performance).group(1))
            with qmp(state) as request:
                request("system_powerdown")
            time.sleep(3)
            guest(child, "test -e /run/uflinux-acpid.pid; python3 /run/uflinux-settings-power.py --restore-buttons")
            power_report["physical_key_do_nothing"] = True
            power_report["gtk_authorization_cancel_and_grant"] = True
            # Password-authenticated doas is exercised after installation.
            guest(child, f"test $(id -un) = root; printf '%s\\n' '{preserved_hash}  /dev/vda{keep_part}' | sha256sum -c -")
            # The command line verb is the other way back to the menu, and the hotkey
            # the next boot presses is what proves the entries offer it again.
            guest(child, "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/uflinux-no-session-bus "
                         "uflinux-settingsctl boot-menu show; grep -qx boot_menu=menu /etc/uflinux/boot.conf")
            with qmp(state) as request:
                request("system_powerdown")
            child.expect(pexpect.EOF)
            if power_report is not None:
                power_report["physical_key_poweroff"] = True
                (out / "power.json").write_text(json.dumps(power_report, indent=2) + "\n")
            if performance_report is not None:
                (out / "performance.json").write_text(json.dumps(performance_report, indent=2) + "\n")
            child.close()
            child = None
            live_installer_console_smoke(args, state, log)
            grub_mode_smoke(args, state, log, installed=True, key="d",
                            expected="grep -qw debug_init /proc/cmdline; rc-service greetd status")
            kiosk_completed = False
            if args.mode == "uefi":
                kiosk_completed = guided_install_smoke(args, state, log, "xfs", "kiosk")
                guided_install_smoke(args, state, log, "xfs", "erase")
                text_install_reboot_smoke(args, state, log)
                oem_install_smoke(args, state, log)
            else:
                guided_install_smoke(args, state, log, "xfs", "erase")
            if sha(snapshot)!=iso_digest:
                raise RuntimeError("The ISO changed while the VM was being tested")
        (out / "verified.json").write_text(json.dumps({"arch": args.arch, "mode": args.mode,
            "installed_launch_to_handoff_seconds": round(handoff_seconds, 2),
            "login_to_panel_seconds": round(panel_seconds, 2),
            "boot_seconds": round(boot_seconds, 2), "iso_bytes": iso_bytes,
            "installed_root_used_mib": installed_root_mib,
            "iso_sha256": iso_digest,
            "live_memory_mib": memory_mib(), "live_session": live_report,
            "installed_memory_mib": memory_mib(installed=True),
            "musl": musl,
            "iso_boot": True, "grub_usb_tty": True, "grub_installed_debug": True, "gui_install_reboot": True, "xfs_thin_install_reboot": True, "unrelated_partition_preserved": True,
            "text_installer_reboot": args.mode == "uefi",
            "oem_first_boot": args.mode == "uefi",
            "kiosk_install_reboot": kiosk_completed,
            "boot_menu_hidden_on_install": True, "boot_menu_restored_by_cli": True,
            "bootsplash": splash_report,
            "settings_512m": settings_metrics, "network_clock": network_clock, "power": power_report,
            "performance": performance_report}, indent=2) + "\n")
        return 0
    except (OSError, RuntimeError, subprocess.CalledProcessError, pexpect.ExceptionPexpect) as exc:
        print(f"VM validation failed: {exc}; see {out / 'console.log'}", file=sys.stderr)
        return 1
    finally:
        if child is not None and child.isalive():
            child.close(force=True)


if __name__ == "__main__":
    sys.exit(main())
