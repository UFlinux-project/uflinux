"""Measure the live user's foreground session inside a disposable VM."""
import json
import os
from pathlib import Path
import pwd
import time

uid = pwd.getpwnam("live").pw_uid
ticks = os.sysconf("SC_CLK_TCK")


def sample():
    processes = {}
    for entry in Path("/proc").glob("[0-9]*"):
        try:
            if entry.stat().st_uid != uid:
                continue
            args = (entry / "cmdline").read_bytes().split(b"\0")
            name = Path(os.fsdecode(args[0])).name
            # Exclude the serial test driver and measurement transport.
            if name in ("ash", "doas", "login", "su"):
                continue
            stat = (entry / "stat").read_text().rsplit(")", 1)[1].split()
            pss = next(int(line.split()[1]) for line in
                       (entry / "smaps_rollup").read_text().splitlines() if line.startswith("Pss:"))
            processes[(entry.name, stat[19])] = (name, int(stat[11]) + int(stat[12]), pss)
        except (OSError, StopIteration, IndexError):
            continue
    return processes


time.sleep(3)
start = time.monotonic()
before = sample()
time.sleep(3)
after = sample()
elapsed = time.monotonic() - start
cpu = sum(after[p][1] - before[p][1] for p in before.keys() & after.keys())
print("UFLINUX_LIVE_SAMPLE:" + json.dumps({
    "process_pss_kib": sorted((row[0], row[2]) for row in after.values()),
    "pss_kib": sum(row[2] for row in after.values()),
    "cpu_percent_of_one_core": round(100 * cpu / (ticks * elapsed), 2),
    "processes": sorted(row[0] for row in after.values()),
}))
