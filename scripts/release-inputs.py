#!/usr/bin/env python3
"""Stage one architecture's rebuild inputs without collecting all targets on one runner."""
import argparse
import json
from pathlib import Path

from builder import ARCHES, CARGO_ORIGINS, CLANG_APORT_PROFILES, CLANG_APORTS, MUSL_BOLT_ARCHES, check_asset_size, link_or_copy, origins_for, sha

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--arch", choices=ARCHES, required=True)
parser.add_argument("--version", required=True)
args = parser.parse_args()
out = Path("out")
directory = out / "inputs" / args.arch
inputs = sorted(directory.rglob("*.tar.gz"))
if (directory / "build-apks.tar.gz").exists():
    expected = {"build-apks.tar.gz", "image-apks.tar.gz", "cargo-sources.tar.gz", "sources.tar.gz", CLANG_APORT_PROFILES}
else:
    expected = {"image-apks.tar.gz"}
    for origin in origins_for(args.arch):
        expected.update({origin + "/build-apks.tar.gz", origin + "/sources.tar.gz"})
        if origin in CARGO_ORIGINS:
            expected.add(origin + "/cargo-sources.tar.gz")
        if origin in CLANG_APORTS:
            expected.add(origin + "/" + CLANG_APORT_PROFILES)
    # Non-Rust jobs may retain an existing Cargo cache during local builds.
    expected.update(str(p.relative_to(directory)) for p in inputs
                    if p.name == "cargo-sources.tar.gz" and p.parent.name in origins_for(args.arch))
if args.arch in MUSL_BOLT_ARCHES:
    expected.add("musl-bolt-profiles.tar.gz" if (directory / "build-apks.tar.gz").exists()
                 else "musl/musl-bolt-profiles.tar.gz")
record = out / "metadata" / args.arch / "package-shards" / "uflinux-settings" / "compile.json"
if record.is_file() and json.loads(record.read_text()).get("settings_pgo"):
    expected.add("uflinux-settings/settings-pgo-profiles.tar.gz")
record = out / "metadata" / args.arch / "package-shards" / "uflinux-rds" / "compile.json"
if record.is_file() and json.loads(record.read_text()).get("rds_pgo"):
    expected.add("uflinux-rds/rds-pgo-profiles.tar.gz")
if {str(p.relative_to(directory)) for p in inputs} != expected:
    raise RuntimeError("The complete rebuild input set is required")
checksums = []
for source in inputs:
    # Rebuild inputs travel as workflow artifacts, where the 2 GiB limit is
    # GitHub's upload cap rather than a release-asset one, so no warning applies.
    check_asset_size(source, "Rebuild input", warn=False)
    name = "-".join(source.relative_to(directory).parts)
    target = out / f"uflinux-{args.version}-{args.arch}-{name}"
    link_or_copy(source, target)
    checksums.append(sha(target) + "  " + target.name + "\n")
(out / f"SHA256SUMS-{args.arch}-inputs").write_text("".join(checksums))
