#!/usr/bin/env python3
"""Track Overview resource use in a dedicated, initially closed test session.

The harness supplies DESKTOP_PID and UFLINUX_COMPOSITOR_PID. Output is JSON
Lines with memory in KiB. Aborts if a requested transition did not happen.
"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import subprocess
import time

from compositor_control import state


def account(pid):
    proc = Path("/proc", str(pid))
    names = Counter()
    for task in (proc / "task").glob("*/comm"):
        try:
            names[task.read_text().strip()] += 1
        except FileNotFoundError:
            continue  # The worker retired during enumeration.
    memory = {}
    for line in (proc / "smaps_rollup").read_text().splitlines():
        key, _, value = line.partition(":")
        if key.startswith(("Pss", "Swap")):
            memory[key] = int(value.split()[0])
    times = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    return dict(threads=names, fds=len(list((proc / "fd").iterdir())),
                ticks=sum(map(int, times[11:13])), **memory)


def panel(action, delay, opened):
    subprocess.run([os.environ.get("UFLINUX_DESKTOP_BIN", "uflinux-desktop"),
                    action, "--output", "Meta-0"], timeout=5, check=True)
    time.sleep(delay)
    if state()["overview"]["open"] != opened:
        raise AssertionError(f"Unexpected Overview state after {action}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", default=100, type=int)
    parser.add_argument("--settle", nargs="+", type=int, default=[5, 30, 120, 300])
    args = parser.parse_args()
    if args.rounds < 1 or min(args.settle) < 0:
        parser.error("Use positive rounds and nonnegative settle times")
    pids = {key: int(os.environ[key]) for key in ("DESKTOP_PID", "UFLINUX_COMPOSITOR_PID")}

    def sample(mark):
        row = {key: account(pid) for key, pid in pids.items()}
        print(json.dumps(dict(row, sample=mark)), flush=True)

    time.sleep(3)
    if state()["overview"]["open"]:
        parser.error("Close Overview before measuring")
    sample("start")
    try:
        for i in range(1, args.rounds + 1):
            panel("--overview", .14, True)
            panel("--applications", .20, True)
            panel("--hide", .15, False)
            if i in (5, 20, 50, args.rounds):
                time.sleep(1)
                sample(i)
    finally:
        if state()["overview"]["open"]:
            panel("--hide", .15, False)
    start = time.monotonic()
    for seconds in sorted(set(args.settle)):
        time.sleep(max(0, start + seconds - time.monotonic()))
        sample(f"settle{seconds}")


if __name__ == "__main__":
    main()
