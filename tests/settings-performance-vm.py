#!/usr/bin/env python3
"""Verify the two boot-time decisions against the real boot entries.

The Performance page owns both of them: whether the kernel applies its CPU
vulnerability workarounds, and whether the entries are drawn at all. Each is
changed, read back from the boot partition, and restored, so a page can never
report a choice the boot loader does not carry.
"""
import json
import os
from pathlib import Path
import pwd
import re
import subprocess
import time

assert os.geteuid() == 0 and "QEMU" in Path("/sys/class/dmi/id/sys_vendor").read_text()
user = pwd.getpwnam("alice")
FAT = ("vfat", "fat32", "msdos")
MOUNT_POINT = "/mnt"
POLICY = Path("/etc/uflinux/boot.conf")


def operation(value):
    reply = subprocess.run(
        ["uflinux-settingsctl", "system-request"],
        input=json.dumps(value),
        text=True,
        capture_output=True,
        timeout=60,
    )
    assert reply.returncode == 0, reply.stderr
    return json.loads(reply.stdout)


def environment():
    for path in Path("/proc").glob("[0-9]*/exe"):
        try:
            if (
                path.resolve().name == "uflinux-desktop"
                and b"--daemon" in (path.parent / "cmdline").read_bytes().split(b"\0")
                and path.parent.stat().st_uid == user.pw_uid
            ):
                return dict(
                    item.split("=", 1)
                    for item in (path.parent / "environ").read_bytes().decode().split("\0")
                    if "=" in item
                )
        except OSError:
            pass
    raise AssertionError("Graphical Settings service is missing")


def demote():
    os.initgroups(user.pw_name, user.pw_gid)
    os.setgid(user.pw_gid)
    os.setuid(user.pw_uid)


def shared_boot():
    """The page's value, as the signed-in user's service sees it."""
    return json.loads(
        subprocess.check_output(
            ["uflinux-settingsctl", "status"],
            env=environment(),
            preexec_fn=demote,
            text=True,
            timeout=10,
        )
    )["boot"]


def grub_entry(root):
    for relative in ("boot/grub/grub.cfg", "grub/grub.cfg", "EFI/uflinux/grub.cfg"):
        path = Path(root, relative)
        if path.is_file():
            return path
    return None


def boot_partition():
    """The boot partition holding the GRUB entries, mounted here if needed."""
    for line in Path("/proc/mounts").read_text().splitlines():
        fields = line.split()
        if len(fields) > 3 and fields[2] in FAT and grub_entry(fields[1]):
            return fields[1], False
    listing = json.loads(
        subprocess.run(
            ["lsblk", "--json", "--nodeps", "--paths", "--output", "PATH,FSTYPE"],
            capture_output=True,
            text=True,
            timeout=30,
        ).stdout
    )
    for device in listing.get("blockdevices", []):
        if device.get("fstype") not in FAT:
            continue
        subprocess.run(["mount", device["path"], MOUNT_POINT], check=True, timeout=30)
        if grub_entry(MOUNT_POINT):
            return MOUNT_POINT, True
        subprocess.run(["umount", MOUNT_POINT], timeout=30)
    return None, False


def tokens(path):
    found = set()
    for line in path.read_text().splitlines():
        found.update(re.findall(r"(?:^|\s)mitigations=(\S+)", line))
    return found


def menu_lines(path):
    """The digits the configuration records its menu choice as."""
    return re.findall(r"^set uflinux_menu=(\S+)$", path.read_text(), re.M)


def assigned(key):
    """Values assigned to one key of the boot policy, ignoring the comments.

    Both the shipped file and the one Settings writes explain the two tokens in
    comments, so a plain substring count cannot tell a policy line from prose.
    """
    values = []
    for line in POLICY.read_text().splitlines():
        key_name, separator, value = line.partition("=")
        if separator and key_name.strip() == key:
            values.append(value.strip())
    return values


def wait_for(key, wanted):
    """Waits for the signed-in user's service to see a rewritten policy."""
    for _ in range(100):
        page = shared_boot()
        if key == "configured" and page.get(key) == wanted:
            return
        if key == "menu" and page["menu"].get("configured") == wanted:
            return
        time.sleep(0.1)
    raise AssertionError(f"The running service still reports the old {key} policy")


root, temporary = boot_partition()
assert root, "No boot partition with GRUB entries was found"
entry = grub_entry(root)
original = operation({"operation": "boot-status"})
try:
    assert original["available"], original
    assert original["configured"] == "off", original
    assert original["applied"] == "off", original
    assert original["reboot_required"] is False, original
    assert tokens(entry) == {"off"}, entry
    assert assigned("mitigations") == ["off"], POLICY.read_text()

    enabled = operation({"operation": "set-mitigations", "enabled": True})
    assert enabled["configured"] == "auto", enabled
    assert enabled["applied"] == "off", enabled
    assert enabled["reboot_required"] is True, enabled
    assert assigned("mitigations") == ["auto"], POLICY.read_text()
    assert tokens(entry) == {"auto"}, entry
    wait_for("configured", "auto")

    operation({"operation": "set-mitigations", "enabled": False})
    assert tokens(entry) == {"off"}, entry
    assert operation({"operation": "boot-status"}) == original
    wait_for("configured", "off")

    # The menu half. An installed machine reaches this point having booted
    # straight through the boot loader, which is what its entries record.
    hidden = {"available": True, "configured": "hidden", "reason": ""}
    assert original["menu"] == hidden, original
    assert menu_lines(entry) == ["0"], entry
    assert assigned("boot_menu") == ["hidden"], POLICY.read_text()

    shown = operation({"operation": "set-boot-menu", "visible": True})
    assert shown["menu"]["configured"] == "menu", shown
    assert menu_lines(entry) == ["1"], entry
    assert assigned("boot_menu") == ["menu"], POLICY.read_text()
    # The entries the other switch owns are left alone, so a machine is never
    # asked to pay for a workaround it did not ask for.
    assert tokens(entry) == {"off"}, entry
    wait_for("menu", "menu")

    operation({"operation": "set-boot-menu", "visible": False})
    assert menu_lines(entry) == ["0"], entry
    assert assigned("boot_menu") == ["hidden"], POLICY.read_text()
    assert operation({"operation": "boot-status"}) == original
    wait_for("menu", "hidden")
    print(
        "UFLINUX_PERFORMANCE_VM:"
        + json.dumps(
            {
                "default_policy": "off",
                "boot_entries_rewritten": str(entry),
                "reboot_required_reported": True,
                "menu_hidden_by_default": True,
                "menu_line_rewritten": True,
                "settings_service_synchronized": True,
            }
        ),
        flush=True,
    )
finally:
    if temporary:
        subprocess.run(["umount", MOUNT_POINT], timeout=30)
