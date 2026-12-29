#!/usr/bin/env python3
"""Refresh checksums for UFlinux sources whose hashes are known before staging."""
import hashlib
import json
from pathlib import Path
import re
import shlex
import sys
from urllib.parse import urlsplit

root = Path(__file__).resolve().parents[1]
lock = json.loads((root / "config/sources.lock.json").read_text())


def refresh(path):
    text = path.read_text()
    sources = shlex.split(re.search(r'^source="([^"]+)"', text, re.M).group(1))
    # The builder supplies and hashes these sources when staging the recipes.
    staged_sources = {"uflinux-settings-$_workspace_version.tar"}
    if path.parent.name == "uflinux-ananicy":
        staged_sources.update({
            "ananicy-cpp-$_daemonver.tar.gz",
            "cachyos-ananicy-rules-$_rulesver.tar.gz",
            "upstream.json",
        })
    checksums = []
    for source in sources:
        if source in staged_sources:
            continue
        alias, separator, url = source.partition("::")
        if not separator:
            url = source
        if url.startswith("https://"):
            spec = next((spec for spec in lock["sources"].values() if spec.get("url") == url), None)
            if not spec or "sha512" not in spec:
                raise SystemExit("Remote package sources require a locked SHA-512: " + source)
            name, digest = (alias if separator else Path(urlsplit(url).path).name), spec["sha512"]
        else:
            name = source
            digest = hashlib.sha512((path.parent / name).read_bytes()).hexdigest()
        checksums.append(digest + "  " + name)
    sums = "\n" + "\n".join(checksums) + "\n"
    updated = re.sub(r'^sha512sums="[^"]*"', lambda _: 'sha512sums="' + sums + '"', text, flags=re.M)
    if "--check" in sys.argv:
        if text != updated:
            sys.exit(f"{path} checksums changed; run python3 scripts/update-checksums.py")
    elif text != updated:
        path.write_text(updated)


for origin in ("uflinux", "oo7", "key-rack", "uflinux-ananicy", "uflinux-grub", "uflinux-install", "uflinux-compositor",
               "uflinux-ai-local", "uflinux-rv2-powervr"):
    refresh(root / "aports" / origin / "APKBUILD")
