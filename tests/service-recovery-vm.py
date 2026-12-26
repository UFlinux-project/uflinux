#!/usr/bin/env python3
"""Exercise real OpenRC respawns on a disposable installed QEMU system."""
import json
import os
from pathlib import Path
import pwd
import signal
import subprocess
import time

if (os.geteuid() or not Path("/run/uflinux-test-vm").exists()
        or "QEMU" not in Path("/sys/class/dmi/id/sys_vendor").read_text()
        or Path("/run/uflinux-live").exists()):
    raise SystemExit("Requires the installed disposable QEMU guest")

user = pwd.getpwnam("alice")
desktop = subprocess.check_output(["pgrep", "-u", "alice", "-f",
                                   "^/usr/bin/uflinux-desktop --daemon"], text=True).strip()
environment = dict(pair.split("=", 1) for pair in Path(f"/proc/{desktop}/environ")
                   .read_text().split("\0") if "=" in pair)


def network():
    status = subprocess.check_output(["uflinux-settingsctl", "status"], env=environment,
                                     user=user.pw_uid, group=user.pw_gid,
                                     extra_groups=os.getgrouplist("alice", user.pw_gid), timeout=10)
    return json.loads(status)["network"]


def wait_for(predicate, seconds=15):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if result := predicate():
            return result
        time.sleep(0.2)
    raise AssertionError(f"Timed out waiting for {predicate}")


def owner(name):
    result = subprocess.run(["gdbus", "call", "--system", "--dest", "org.freedesktop.DBus",
                             "--object-path", "/org/freedesktop/DBus", "--method",
                             "org.freedesktop.DBus.GetConnectionUnixProcessID", name],
                            capture_output=True, text=True, timeout=5)
    return int(result.stdout.split()[1].rstrip(",)")) if not result.returncode else None


def child(service, executable):
    name = service + "-supervisor" if service == "uflinux-acpid" else service
    pid = int(Path(f"/run/{name}.pid").read_text())
    supervisor = Path(f"/proc/{pid}")
    assert supervisor.joinpath("cmdline").read_bytes().split(b"\0")[1] == service.encode()
    for entry in supervisor.joinpath(f"task/{pid}/children").read_text().split():
        if Path(f"/proc/{entry}/exe").resolve().name == executable:
            return int(entry)


def crash(service, executable, bus=None):
    original = child(service, executable)
    assert original and (not bus or owner(bus) == original)
    os.kill(original, signal.SIGKILL)
    if service == "connman":
        wait_for(lambda: not network()["available"])

    def new_child():
        pid = child(service, executable)
        return pid if pid != original else None

    replacement = wait_for(new_child)
    if bus:
        wait_for(lambda: owner(bus) == replacement)
    subprocess.run(["rc-service", service, "status"], check=True)
    return replacement


def ready():
    return network()["state"] in ("ready", "online")


wait_for(ready)
crash("iwd", "iwd", "net.connman.iwd")
crash("connman", "connmand", "net.connman")
wait_for(ready, 45)
sample = Path("/run/uflinux-pool")
before = sample.stat().st_mtime_ns
crash("uflinux-device", "uflinux-storage-monitor")
wait_for(lambda: sample.stat().st_mtime_ns > before)
handler = crash("uflinux-acpid", "busybox")
wait_for(lambda: int(Path("/run/uflinux-acpid.pid").read_text()) == handler)
assert Path(f"/proc/{handler}/cmdline").read_bytes().split(b"\0")[1] == b"acpid"

subprocess.run(["rc-service", "connman", "stop"], check=True)
time.sleep(5)
assert not owner("net.connman") and not network()["available"]
subprocess.run(["rc-service", "connman", "start"], check=True)
wait_for(ready, 45)
# The manual start reset the budget. The sixth crash must stop the service.
for _ in range(5):
    crash("connman", "connmand", "net.connman")
os.kill(child("connman", "connmand"), signal.SIGKILL)
time.sleep(5)
assert not owner("net.connman")
assert subprocess.run(["rc-service", "connman", "status"]).returncode != 0
subprocess.run(["rc-service", "connman", "start"], check=True)
wait_for(ready, 45)
print("OpenRC recovery, restart limits and Settings reconnection passed")
