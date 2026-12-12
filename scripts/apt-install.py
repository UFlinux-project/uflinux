#!/usr/bin/env python3
"""Install runner packages, asking the mirror again before believing a failure.

The runner image preinstalls third-party apt sources whose availability is not
this project's to control, and one of them answered 403 for a single moment and
took a supported device image down with it: apt-get update exits non-zero when
any one source refuses, so a step written as `apt-get update && apt-get install`
fails over a source whose packages it never asked for. A mirror that answers
with nothing is the other shape of the same accident, and the worse one, because
update then succeeds with no lists at all and the step reports a package that
does not exist. Both pass on a second ask, and no leg of a release can afford a
cycle lost to either.
"""
import argparse
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", nargs="+", help="apt package names to install")
    parser.add_argument("--attempts", type=int, default=3, help="how often to ask before giving up")
    parser.add_argument("--wait", type=int, default=20, help="seconds to leave between attempts")
    args = parser.parse_args()
    for attempt in range(1, args.attempts + 1):
        # Only the install's own exit code decides. A source that will not refresh
        # need not stop packages the already-read lists do carry, and the next
        # attempt reads every source again regardless.
        subprocess.run(["apt-get", "update"], check=False)
        result = subprocess.run(["apt-get", "install", "--no-install-recommends", "-y", *args.packages],
                                check=False)
        if result.returncode == 0:
            return 0
        if attempt < args.attempts:
            print(f"apt-get install exited {result.returncode}; asking the mirror again in {args.wait}s",
                  flush=True)
            time.sleep(args.wait)
    return 1


if __name__ == "__main__":
    sys.exit(main())
