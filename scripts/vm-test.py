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
from vm_control import (qmp, memory_mib, check_boot_errors, expect_login_prompt, ConsoleScreen,
                        greeter_button, press_key, DOAS_PROMPT, PASSWORD_PROMPT, SHELL_PROMPT,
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
    memory = str(memory_mib(installed))
    cmd = [emulator, "-machine", ARCHES["x86_64"]["machine"], "-m", memory, "-smp", "2",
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


def guest(child, script, admin=True):
    prefix = "doas sh -ec " if admin else "sh -ec "
    child.sendline(prefix + shlex.quote(script) + "; printf '\\nUFLINUX_RC:%s\\n' $?")
    # The persist ticket expires while the long installed test runs, so an
    # administrative command can ask again. Answering here keeps a diagnostic
    # call from waiting out the whole pexpect timeout on the prompt.
    while child.expect([DOAS_PROMPT, GUEST_STATUS]) == 0:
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


def graphical_login(child, state):
    """Use the installed greeter's controls; leave autologin disabled."""
    # The initial frame can appear before ReGreet finishes populating users and
    # fullscreen layout. Its pinned-version log confirms the selected test user.
    guest(child, "for i in $(seq 1 90); do grep -Fq 'user_id: Some(\"alice\")' /var/log/regreet/log 2>/dev/null && exit 0; sleep 1; done; echo 'ReGreet did not select alice'; exit 1")
    guest(child, "wc -l < /var/log/regreet/log > /run/uflinux-greeter-log-line")
    with qmp(state) as request:
        def wait_for_login_button(minimum_y=0):
            # ReGreet's configured adw-gtk3 theme has a blue Login button. Wait
            # for the actual frame, rather than sending keys during GTK startup.
            # The button moves down when PAM's password entry becomes visible.
            frame = state / "greeter.ppm"
            previous = None
            for _ in range(120):
                request("screendump", {"filename": str(frame)})
                position = greeter_button(frame.read_bytes())
                if position is not None and position[1] >= minimum_y and position == previous:
                    return position
                previous = position
                time.sleep(0.5)
            raise RuntimeError("ReGreet did not display its login/password controls")

        def click(position):
            x, y, width, height = position
            request("input-send-event", {"events": [
                {"type": "abs", "data": {"axis": "x", "value": x * 32767 // (width - 1)}},
                {"type": "abs", "data": {"axis": "y", "value": y * 32767 // (height - 1)}}]})
            time.sleep(0.2)
            request("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": True}}]})
            time.sleep(0.1)
            request("input-send-event", {"events": [{"type": "btn", "data": {"button": "left", "down": False}}]})

        initial = wait_for_login_button()
        click(initial)
        guest(child, "first=$(($(cat /run/uflinux-greeter-log-line) + 1)); for i in $(seq 1 90); do tail -n +\"$first\" /var/log/regreet/log | grep -Fq 'greetd asks for a secret auth input' && exit 0; sleep 1; done; echo 'ReGreet did not request a password'; exit 1")
        password = wait_for_login_button(initial[1] + 10)
        for character in "uflinux-test-password":
            press_key(request, "minus" if character == "-" else character)
        click(password)
    # Do not flood the serial console with the harness transfer while the new
    # graphical session is still authenticating or starting its compositor.
    guest(child, "for i in $(seq 1 90); do pgrep -u alice -f '^/usr/bin/uflinux-desktop --daemon' >/dev/null && exit 0; sleep 1; done; echo 'Installed graphical session did not start'; exit 1")


def start(args, state, log, installed=False, usb=False):
    cmd = command(args, state, installed, usb)
    log.write(shlex.join(cmd) + "\n")
    child = pexpect.spawn(cmd[0], cmd[1:], encoding="utf-8", codec_errors="replace", timeout=args.timeout)
    child.logfile = log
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


def grub_mode_smoke(args, state, log, installed, key, expected):
    child = start(args, state, log, installed=installed, usb=not installed)
    try:
        child.expect_exact("UFLinux (Standard)")
        child.send(key)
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


def wait_for_screen(child, screen, *needles, timeout=None):
    """Read the console until the screen holds every word asked for.

    A program that repaints cells is only understood together with the screen it
    left behind, so a test's words are looked for in the grid, not in the bytes
    the program happened to write."""
    deadline = time.monotonic() + (child.timeout if timeout is None else timeout)
    while not screen.shows(*needles):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise RuntimeError("The console screen never showed "
                               + " and ".join(repr(needle) for needle in needles)
                               + ". It said:\n" + screen.text())
        if child.expect([pexpect.TIMEOUT, pexpect.EOF], timeout=min(2.0, remaining)) == 1:
            raise pexpect.EOF(None)
        screen.feed(child.before or "")


def _serial_installer_session(child, serial, *, shut_down):
    child.expect_exact("UFLinux (Standard)")
    child.send("t")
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


NEXT_KEY = "\x0e"  # Ctrl-N, the wizard's own Next control


def press_for_screen(child, screen, key, marker, waits):
    """Press one control until the screen shows what it is meant to produce.

    The wizard repaints cells rather than whole screens, so the waits judge the
    grid, and the last run showed why: it counted five arrow keys to reach the
    last control of a page, four arrived, and the Enter that followed pressed Back
    instead, leaving the job an hour on a page it had been told to leave. Asking
    for the page instead of for a number of keys also keeps this independent of how
    many controls a page happens to carry. A key that changes nothing is pressed
    again, which is what a person does when nothing appears to happen, and the
    screen the wizard left behind is what the failure reports.
    """
    stalled = None
    for wait in waits:
        child.send(key)
        try:
            wait_for_screen(child, screen, marker, timeout=wait)
            return
        except RuntimeError as stuck:
            stalled = stuck
    raise RuntimeError(f"The installer showed no {marker!r} for {key!r}") from stalled


def wizard_next(child, screen, marker):
    """Move the wizard on, and name the page that proves it happened.

    Ctrl-N is Next wherever the focus is, so nothing here depends on a page's
    layout, and being one byte, it cannot arrive as half an escape sequence."""
    press_for_screen(child, screen, NEXT_KEY, marker, (120, 600, 600))


def text_install_reboot_smoke(args, state, log):
    state = state / "text-installer"
    state.mkdir()
    with (state / "target.raw").open("wb") as disk:
        disk.truncate(12 * 1024**3)
    screen = ConsoleScreen()
    with start(args, state, log, usb=True) as child:
        child.expect_exact("UFLinux (Standard)")
        child.send("t")
        # The welcome screen's own action is what proves the wizard started rather
        # than a login prompt; from there every wait is for the page a key opens.
        wait_for_screen(child, screen, "Open Live Shell")
        wizard_next(child, screen, "Keyboard layout")
        wizard_next(child, screen, "Signed installation media")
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
        wizard_next(child, screen, "I understand the listed disk changes")
        child.send("\t ")  # the acknowledgement is the control after the summary
        # The progress page is what proves the install started. The page it ends on
        # says both that it finished and how to leave it, so one wait covers both.
        wizard_next(child, screen, "Preparing storage")
        wait_for_screen(child, screen, "Installation complete", "Restart now", timeout=1800)
        child.send("\r")
        if child.expect([pexpect.EOF, "Restart failed", "Interactive authentication required"]) != 0:
            raise RuntimeError("The terminal installer failed to reboot the live system")
    with start(args, state, log, installed=True) as child:
        login(child, "alice", "uflinux-test-password")
        guest(child, root_filesystem("xfs") + '; test "$(hostname)" = uflinux-text', admin=False)


def guided_install_smoke(args, state, log, filesystem, method):
    state = state / f"installer-{filesystem}-{method}"
    state.mkdir()
    with (state / "target.raw").open("wb") as disk:
        disk.truncate(12 * 1024**3)
    with start(args, state, log) as child:
        login(child, "live", "live")
        transfer(child, ROOT / "tests/gui-install-smoke.py", "/run/gui-install-smoke.py")
        guest(child, f"python3 /run/gui-install-smoke.py {args.mode} {filesystem} {method}")
        child.sendline("doas poweroff")
        child.expect(pexpect.EOF)
    with start(args, state, log, installed=True) as child:
        login(child, "alice", "uflinux-test-password")
        guest(child, root_filesystem(filesystem) + '; test "$(hostname)" = uflinux-gui',
              admin=False)


def splash_smoke(child, state, out):
    # Verify real boot handoff, then reopen only inside this disposable guest to
    # capture two frames without inserting any artificial production boot delay.
    #
    # The greeter session owns the DRM master on tty1, and it only hands the
    # console back when cage exits, which OpenRC does not wait for. Give the
    # compositor a moment to leave, otherwise plymouthd loses the VT and the
    # re-open below fails for a reason unrelated to the boot splash itself.
    guest(child, "test -f /run/uflinux-splash/completed; ! pgrep -x plymouthd; rc-service greetd stop; "
                 "for n in $(seq 1 15); do pgrep -x cage >/dev/null || pgrep -x labwc >/dev/null || break; sleep 1; done; "
                 "chvt 1 || :")
    # Every probe is individually tolerated: guest() runs the script under sh -e, so a
    # single unsupported path would abort the trace before the daemon log is printed.
    diagnostics = ("cat /proc/cmdline || :; ls -l /dev/dri /dev/fb[0-9] 2>&1 || :; "
                   "grep -w drm /proc/devices || :; cat /sys/class/vtconsole/vtcon*/name 2>&1 || :; "
                   "loginctl list-sessions 2>&1 || :; pgrep -l -x plymouthd || :; pgrep -l -x cage || :; "
                   "pgrep -l -x labwc || :; dmesg | tail -40 || :; ls -l /run/uflinux-splash || :; "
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
        guest(child, "/usr/libexec/uflinux-bootsplash stop; ! pgrep -x plymouthd; rc-service greetd start")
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
    began = time.monotonic()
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
            child = start(args, state, log)
            login(child, "live", "live")
            boot_seconds = time.monotonic() - began
            log.flush()
            check_boot_errors(Path(log.name).read_text())
            guest(child, "df -h /; df -i /")
            guest(child, "test -e /run/uflinux-live; test $(id -un) = root; ! rc-service sshd status")
            musl = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
            guest(child, f"apk info -e musl={musl} musl-utils={musl}")
            guest(child, "apk info -e uflinux uflinux-desktop labwc")
            guest(child, '. /etc/rc.conf.d/uflinux.conf; test "$rc_parallel" = YES; apk info -e linux-firmware-i915 linux-firmware-amdgpu linux-firmware-ath11k')
            guest(child, "test -x /usr/bin/uflinux-desktop")
            guest(child, "apk info -e connman iwd busybox-openrc uflinux-settings uflinux-settings-daemon uflinux-settings-system; connmanctl state; connmanctl services; ! pgrep -x ntpd; ! pgrep -x NetworkManager; ! pgrep -x chronyd; ! pgrep -x openntpd; ! pgrep -x wpa_supplicant")
            guest(child, "for n in $(seq 1 30); do pgrep -x labwc >/dev/null && pgrep -f '[u]flinux-desktop --daemon' >/dev/null && break; sleep 1; done; if ! pgrep -x labwc || ! pgrep -f '[u]flinux-desktop --daemon'; then "
                         "rc-status; cat /var/log/messages; "
                         "find /var/log -type f \\( -name '*greet*' -o -path '*/regreet/*' \\) "
                         "-exec tail -80 {} ';'; dmesg | tail -100; exit 1; fi")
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
            # logged in on tty1, and on live media that session *is* the desktop:
            # greetd runs it as its initial session, and an initial session runs
            # once, so restarting the service afterwards brings the greeter back
            # rather than the desktop. Every check that needs a live Settings
            # session therefore belongs before this one.
            splash_report = splash_smoke(child, state, out)
            if args.mode == "uefi":
                layout = ["size=512M,type=U", "size=1G,type=L", "size=8G,type=L", "size=64M,type=L"]
                root_part, boot_part, keep_part = 3, 2, 4
            else:
                layout = ["size=1M,type=21686148-6449-6e6f-744e-656564454649", "size=1G,type=L",
                          "size=8G,type=L", "size=64M,type=L"]
                root_part, boot_part, keep_part = 3, 2, 4
            guest(child, "test -b /dev/vda; printf '%s\\n' " + " ".join(shlex.quote(x) for x in ["label: gpt", *layout]) + " | sfdisk /dev/vda")
            if args.mode == "uefi":
                guest(child, f"mkfs.xfs -f /dev/vda{root_part}; mkfs.vfat -F32 /dev/vda1; mount /dev/vda{root_part} /mnt; mkdir /mnt/boot; mount /dev/vda1 /mnt/boot")
            else:
                guest(child, f"mkfs.xfs -f /dev/vda{root_part}; mkfs.vfat -F32 /dev/vda{boot_part}; mount /dev/vda{root_part} /mnt; mkdir /mnt/boot; mount /dev/vda{boot_part} /mnt/boot")
            guest(child, f"printf UFLINUX_PRESERVE_PARTITION | dd of=/dev/vda{keep_part} conv=notrunc status=none")
            hash_output = guest(child, f"sha256sum /dev/vda{keep_part} | tee /tmp/preserved.sha256; sfdisk --dump /dev/vda > /tmp/table.before")
            preserved_hash = re.search(r"([0-9a-f]{64})\s+/dev/vda" + str(keep_part), hash_output).group(1)
            guest(child, f"! uflinux-install --target /mnt --user live --dry-run; uflinux-install --target /mnt --user alice --boot-mode {args.mode} --boot-disk /dev/vda --dry-run")
            install_to_mounted_target(child, args.mode)
            guest(child, "test $(findmnt -n -o FSTYPE /mnt) = xfs; ! grep -q '^live:' /mnt/etc/passwd; ! grep -q initial_session /mnt/etc/greetd/config.toml; sha256sum -c /tmp/preserved.sha256; sfdisk --dump /dev/vda > /tmp/table.after; cmp /tmp/table.before /tmp/table.after")
            # The measurement arch-boot-smoke.py records on the other
            # architectures, so the two can be compared against the size the
            # installer documents. Read back from a file: the console is 80
            # columns wide and wraps a long line wherever it happens to fall.
            guest(child, "df -m /mnt | awk 'NR == 2 { print $3 }' > /tmp/used-mib")
            installed_root_mib = int(guest(child, "cat /tmp/used-mib").strip().splitlines()[-1])
            if args.mode == "uefi":
                guest(child, "test -s /mnt/boot/EFI/BOOT/BOOT*.EFI; test -s /mnt/boot/grub/grub.cfg; ls -lh /mnt/boot/initramfs-uflinux-x86_64; efibootmgr -v")
            guest(child, "grep -q uflinux-debug /mnt/boot/grub/grub.cfg; grep -q rc_runlevel=tty /mnt/boot/grub/grub.cfg; test -s /mnt/boot/grub/themes/uflinux/splash.png")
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
            child = start(args, state, log, installed=True)
            login(child, "alice", "uflinux-test-password")
            guest(child, 'case "$(uname -r)" in *-uflinux-x86_64) ;; *) exit 1 ;; esac', admin=False)
            # No key was sent on the way in, so this shell being on the default
            # entry is the fast path: the boot loader drew no menu and the machine
            # never stopped between the firmware and the startup animation.
            guest(child, "grep -qw splash /proc/cmdline; ! grep -qw loglevel=7 /proc/cmdline",
                  admin=False)
            guest(child, f"apk info -e musl={musl} musl-utils={musl}", admin=False)
            guest(child, root_filesystem("xfs") + "; test ! -e /run/uflinux-live; ! id live; apk info -e uflinux uflinux-desktop labwc linux-firmware-i915 linux-firmware-amdgpu linux-firmware-ath11k", admin=False)
            # Authenticate doas normally before invoking the root-only test harness.
            guest(child, '. /etc/rc.conf.d/uflinux.conf; test "$rc_parallel" = YES', admin=False)
            child.sendline("doas true")
            child.expect(PASSWORD_PROMPT)
            child.sendline("uflinux-test-password")
            child.expect(SHELL_PROMPT)
            guest(child, "test -f /run/uflinux-splash/completed; ! pgrep -x plymouthd")
            splash_report["installed_handoff_without_daemon"] = True
            try:
                graphical_login(child, state)
                transfer(child, ROOT / "tests/settings-installed.py", "/run/uflinux-settings-installed.py")
                guest(child, "python3 /run/uflinux-settings-installed.py")
            except RuntimeError:
                # Preserve the greeter/session state before the temporary VM
                # is removed, so login failures can be diagnosed directly.
                try:
                    with qmp(state) as request:
                        request("screendump", {"filename": str(out / "installed-failure.ppm")})
                    diagnostics = guest(child, "ps -o pid,user,comm,args; ls -al /run/user/1000 || true; tail -80 /var/log/messages; cat /var/lib/regreet/state.toml 2>/dev/null || true; find /var/log/regreet -type f -exec tail -80 '{}' ';'")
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
            # The whole-session baseline runs here, before the interactive launcher,
            # authorization and power tests perturb the session. The settle window
            # absorbs the Settings harness that has just closed its windows.
            transfer(child, ROOT / "tests/session-idle-baseline.py", "/run/uflinux-session-idle.py")
            guest(child, "python3 /run/uflinux-session-idle.py --settle-seconds 30")
            idle = guest(child, "cat /run/uflinux-session-idle.json")
            baseline = re.search(r"UFLINUX_SESSION_METRICS:(\{[^\r\n]*\})", idle)
            if not baseline:
                raise RuntimeError("The session idle baseline was not recorded")
            (out / "session-idle-512m.json").write_text(
                json.dumps(json.loads(baseline.group(1)), indent=2) + "\n")
            # A real modifier-release opens the installed launcher on the
            # compositor-selected monitor; preserve a clean desktop screenshot.
            with qmp(state) as request:
                request("send-key", {"keys":[{"type":"qcode","data":"meta_l"}],"hold-time":100})
            time.sleep(3)
            with qmp(state) as request:
                request("screendump", {"filename":str(out / "start-menu.ppm")})
                request("send-key", {"keys":[{"type":"qcode","data":"meta_l"}],"hold-time":100})
            time.sleep(1)
            # Launch from labwc so the agent belongs to the actual graphical session.
            with qmp(state) as request:
                request("send-key", {"keys":[{"type":"qcode","data":"meta_l"},{"type":"qcode","data":"i"}]})
            time.sleep(2)
            transfer(child, ROOT / "tests/settings-auth-vm.py", "/run/uflinux-settings-auth.py")
            guest(child,"python3 /run/uflinux-settings-auth.py start-cancel")
            # The modal prompt maps asynchronously after polkit activates the
            # lazily registered agent, and labwc only routes Alt+F4 to the
            # focused window. Re-send the key until the agent records the
            # cancellation instead of racing the prompt's first frame.
            for _ in range(30):
                with qmp(state) as request:
                    request("send-key", {"keys":[{"type":"qcode","data":"alt"},{"type":"qcode","data":"f4"}]})
                time.sleep(1)
                if "cancel-finished" in guest(child, "python3 /run/uflinux-settings-auth.py probe-cancel"):
                    break
            guest(child,"python3 /run/uflinux-settings-auth.py check-cancel")
            guest(child,"python3 /run/uflinux-settings-auth.py start-grant")
            # The warm agent reuses its registration, but keys typed before the
            # password entry grabs focus are lost, so let the prompt settle.
            time.sleep(3)
            with qmp(state) as request:
                for character in "uflinux-test-password\n":
                    key={"\n":"ret","-":"minus"}.get(character,character)
                    press_key(request, key)
            guest(child,"python3 /run/uflinux-settings-auth.py check-grant")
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
            if args.mode == "uefi":
                guided_install_smoke(args, state, log, "xfs", "prepared")
                guided_install_smoke(args, state, log, "f2fs", "erase")
                text_install_reboot_smoke(args, state, log)
            else:
                guided_install_smoke(args, state, log, "xfs", "erase")
            if sha(snapshot)!=iso_digest:
                raise RuntimeError("The ISO changed while the VM was being tested")
        (out / "verified.json").write_text(json.dumps({"arch": args.arch, "mode": args.mode,
            "boot_seconds": round(boot_seconds, 2), "iso_bytes": iso_bytes,
            "installed_root_used_mib": installed_root_mib,
            "iso_sha256": iso_digest,
            "live_memory_mib": memory_mib(),
            "installed_memory_mib": memory_mib(installed=True),
            "musl": musl,
            "iso_boot": True, "grub_usb_tty": True, "grub_installed_debug": True, "gui_install_reboot": True, "xfs_install_reboot": True, "unrelated_partition_preserved": True,
            "text_installer_reboot": args.mode == "uefi",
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
