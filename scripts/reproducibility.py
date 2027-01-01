#!/usr/bin/env python3
"""Compare APK payloads against a second build with a fresh compiler target cache."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

import ananicy_sources
import apk3
from builder import ARCHES, CLANG_APORT_PROFILES, CLANG_APORTS, PROFILE_ARCHES, PROJECT, unsigned_digest, remove_tree, PACKAGE_NAMES, package_output


def file_records(package):
    data = json.loads(subprocess.check_output(
        [apk3.binary(), "--allow-untrusted", "adbdump", "--format", "json", package]))
    return {str(Path(directory.get("name", "")) / entry["name"]): entry
            for directory in data.get("paths", []) for entry in directory.get("files", [])}


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--arch", choices=ARCHES, required=True)
parser.add_argument("--version", required=True)
parser.add_argument("--outdir", default="out")
parser.add_argument("--package", choices=PACKAGE_NAMES)
parser.add_argument("--ananicy-inputs", type=Path)
args = parser.parse_args()
if os.geteuid() != 0:
    parser.error("Run as root on the disposable build host")
out = package_output(args.outdir, args.arch, args.package)
baseline = {p.name: unsigned_digest(p) for p in (out / "packages" / args.arch).glob("*.apk")}
if not baseline:
    raise RuntimeError("The baseline packages stage must complete first")
training = out / "inputs" / args.arch / "settings-pgo-profiles.tar.gz"
compile_record = json.loads((out / "metadata" / args.arch / "compile.json").read_text())
optimization_args = []
if compile_record.get("settings_pgo"):
    if not training.is_file():
        raise RuntimeError("Settings optimization profiles are missing")
    optimization_args += ["--settings-pgo", "--settings-pgo-profiles", str(training)]
musl_training = out / "inputs" / args.arch / "musl-bolt-profiles.tar.gz"
if args.arch in PROFILE_ARCHES and musl_training.is_file():
    optimization_args += ["--musl-bolt-profiles", str(musl_training)]
if args.arch in PROFILE_ARCHES and (args.package is None or args.package in CLANG_APORTS):
    clang_training = out / "inputs" / args.arch / CLANG_APORT_PROFILES
    if not clang_training.is_file():
        raise RuntimeError("Clang aport optimization profiles are missing")
    optimization_args += ["--clang-aport-profiles", str(clang_training)]
suffix = args.package or "all"
cache = PROJECT / ".cache/reproducibility" / suffix
if cache.exists():
    remove_tree(cache)
cache.mkdir(parents=True)
original = PROJECT / ".cache/build"
if args.package:
    original /= args.package
source_args = []
if "ananicy_sources" in compile_record:
    bundle = args.ananicy_inputs or os.environ.get("UFLINUX_ANANICY_INPUTS") or original / "ananicy-sources"
    bundle = Path(bundle).resolve()
    if ananicy_sources.read_bundle(bundle) != compile_record["ananicy_sources"]:
        raise ValueError("Ananicy source bundle differs from the original build")
    source_args = ["--ananicy-inputs", str(bundle)]
for name in ("downloads", args.arch + "/apk", args.arch + "/cargo"):
    if (original / name).exists():
        shutil.copytree(original / name, cache / name)
work = PROJECT / ".state/reproducibility" / suffix
if work.exists():
    remove_tree(work)
repeat = PROJECT / ".cache/reproducibility-output" / suffix
if repeat.exists():
    remove_tree(repeat)
try:
    subprocess.run([sys.executable, str(PROJECT / "scripts/builder.py"), "--arch", args.arch,
                    "--version", args.version, "--outdir", str(repeat), "--cache", str(cache),
                    "--workdir", str(work), "--stage", "packages",
                    *(["--package", args.package] if args.package else []), *optimization_args, *source_args], check=True)
    rebuilt_dir = package_output(repeat, args.arch, args.package) / "packages" / args.arch
    rebuilt = {p.name: unsigned_digest(p) for p in rebuilt_dir.glob("*.apk")}
    report = {"arch": args.arch, "version": args.version, "fresh_compiler_target": True,
              "signature_streams_excluded": True, "baseline": baseline, "rebuilt": rebuilt,
              "matched": baseline == rebuilt}
    (out / "metadata" / args.arch / "reproducibility.json").write_text(json.dumps(report, indent=2) + "\n")
    if baseline != rebuilt:
        # The repeat tree is removed below even on failure. Leave the actual
        # differences in the job log so a failed shard can be diagnosed.
        for name in sorted(baseline.keys() | rebuilt.keys()):
            if baseline.get(name) == rebuilt.get(name):
                continue
            print(f"{name}: {baseline.get(name)} -> {rebuilt.get(name)}", flush=True)
            if name in baseline and name in rebuilt:
                before = file_records(out / "packages" / args.arch / name)
                after = file_records(rebuilt_dir / name)
                changes = sorted(p for p in before.keys() | after.keys() if before.get(p) != after.get(p))
                print("Changed files:", ", ".join(changes[:30]) or "none (metadata only)", flush=True)
        raise RuntimeError("Clean compiler rebuild changed unsigned APK contents; inspect reproducibility.json")
finally:
    # No child builds remain when builder.py returns, and its mounts are released.
    for path in (work, repeat, cache):
        if path.exists():
            remove_tree(path)
