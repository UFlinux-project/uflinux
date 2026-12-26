#!/usr/bin/env python3
"""Check priority application and inheritance in a booted desktop guest."""
import os
from contextlib import ExitStack
from pathlib import Path
import subprocess
import sys
import time


def wait_for_priority(pids, expected):
    until = time.monotonic() + 15
    while time.monotonic() < until:
        for pid in pids():
            try:
                if os.getpriority(os.PRIO_PROCESS, pid) == expected:
                    return
            except ProcessLookupError:
                pass
        time.sleep(0.1)
    raise AssertionError(f"Expected nice {expected} for processes {list(pids())}")


def desktop_pids(name):
    # comm truncates uflinux-compositor to 15 bytes, the same prefix as
    # its shell wrapper. Check the actual executable for the desktop rules.
    for path in Path("/proc").glob("[0-9]*/exe"):
        try:
            if path.readlink().name == name:
                yield int(path.parent.name)
        except (FileNotFoundError, ProcessLookupError):
            pass


def worker_priorities():
    # Use distinct argv[0] values like the real launchers, including labels
    # longer than the kernel's process comm field.
    expected = {"uflinux-search-index-worker": 5, "uflinux-software-refresh": 5,
                "uflinux-rdp-session": -2, "uflinux-rds-wolf.bin": -2,
                "uflinux-rds-vaapi-encoder": -2}
    with ExitStack() as cleanup:
        jobs = {}
        for name in expected:
            process = subprocess.Popen([name, "-c", "import time; time.sleep(60)"],
                                       executable=sys.executable)
            cleanup.enter_context(process)
            cleanup.callback(process.terminate)
            jobs[name] = process.pid
        for name, value in expected.items():
            wait_for_priority(lambda: [jobs[name]], value)


def main():
    subprocess.run(["rc-service", "ananicy-cpp", "status"], check=True)
    wait_for_priority(lambda: desktop_pids("uflinux-compositor"), -5)
    wait_for_priority(lambda: desktop_pids("uflinux-desktop"), -3)
    worker_priorities()

    # The probe uses the same argv[0] that Ananicy matches for the shell. Wait
    # until its rule applies before asking it to exec an unrelated child.
    launcher = ("import os, subprocess, sys; sys.stdin.readline(); "
                "subprocess.run(['uflinux-ananicy-test-child', '-c', "
                "'import os; print(os.getpriority(os.PRIO_PROCESS, 0))'], "
                "executable=os.readlink('/proc/self/exe'), check=True)")
    with subprocess.Popen(["uflinux-desktop", "-c", launcher], executable=sys.executable,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as probe:
        try:
            wait_for_priority(lambda: [probe.pid], -3)
            result, _ = probe.communicate("launch\n", timeout=10)
            if probe.returncode or result.strip() != "0":
                raise AssertionError(f"An unrelated child inherited desktop niceness: {result!r}")
        finally:
            if probe.poll() is None:
                probe.kill()


if __name__ == "__main__":
    main()
