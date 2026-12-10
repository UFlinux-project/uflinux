#!/usr/bin/env python3
"""Run the shared installer backend inside its disposable QEMU guest."""
import json
from pathlib import Path
import subprocess
import sys
import time

BACKEND = "/usr/libexec/uflinux-installer-backend"
DISK = "/dev/vda"
FALLBACK = Path("/mnt/EFI/BOOT/BOOTX64.EFI")
MARKER = b"UFLinux shared ESP preservation test"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def main(mode, filesystem, prepared):
    if prepared:
        run("sfdisk", DISK, input="label: gpt\nsize=1G,type=U\ntype=L\n", text=True)
        run("udevadm", "settle")
        run("mkfs.vfat", "-F32", DISK + "1")
        run("mkfs." + filesystem, "-f", DISK + "2")
        run("mount", DISK + "1", "/mnt")
        try:
            FALLBACK.parent.mkdir(parents=True)
            FALLBACK.write_bytes(MARKER)
        finally:
            run("umount", "/mnt")
    else:
        # Seed old filesystem signatures to exercise the guided clearing path.
        run("sfdisk", DISK, input="label: gpt\nsize=256M,type=L\ntype=L\n", text=True)
        run("udevadm", "settle")
        run("mkfs.ext4", "-F", DISK + "1")
    # The review below has to describe the disk as the backend will find it, and
    # udev is still writing the records of the partitions and filesystems that
    # were just created. Settling here is what the live session's own installer
    # gets for free from a person taking a few seconds to read the review.
    run("udevadm", "settle")
    discovery = json.loads(subprocess.check_output(["su", "-s", "/bin/sh", "live", "-c", BACKEND + " --discover"]))
    entry = next(item for item in discovery["disks"] if item["device"]["path"] == DISK)
    request = {
        "version": 2,
        "storage": {"mode": "prepared" if prepared else "erase", "disk": DISK,
                    "fingerprint": entry["fingerprint"], "filesystem": filesystem, "boot": DISK + "1" if prepared else "",
                    "root": DISK + "2" if prepared else ""},
        "account": {"name": "Alice", "user": "alice", "hostname": "uflinux-gui",
                    "password": "uflinux-test-password"},
        "locale": "en_US.UTF-8", "keyboard": "us", "timezone": "Etc/UTC", "online": False,
    }
    started = time.monotonic()
    phases = {}
    events = []
    with subprocess.Popen([BACKEND, "--install"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True) as backend:
        with backend.stdin as request_stream:
            request_stream.write(json.dumps(request))
        for line in backend.stdout:
            assert request["account"]["password"] not in line
            event = json.loads(line)
            events.append(event)
            if event["event"] == "phase":
                phases[event["message"]] = time.monotonic() - started
        assert backend.wait() == 0, events[-25:]
    assert events[-1]["event"] == "complete", events[-25:]
    print("UFLINUX_INSTALL_TIMING:" + json.dumps({
        "method": "prepared" if prepared else "erase",
        "filesystem": filesystem,
        "firmware": mode,
        "storage_seconds": phases["Installing system packages and bootloader"] - phases["Preparing storage"],
        "total_seconds": time.monotonic() - started,
    }))
    run("mount", DISK + ("1" if mode == "uefi" else "2"), "/mnt")
    try:
        assert (Path("/mnt/grub/grub.cfg")).is_file()
        if prepared and FALLBACK.read_bytes() != MARKER:
            raise RuntimeError("GRUB replaced the existing UEFI fallback file")
    finally:
        run("umount", "/mnt")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3] == "prepared")
