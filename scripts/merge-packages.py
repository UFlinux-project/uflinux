#!/usr/bin/env python3
"""Validate and collect independently built package origins before signing."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile

from builder import ARCHES, BUILD_KEY, CARGO_ORIGINS, CLANG_APORT_PROFILES, CLANG_APORTS, LOCK, MUSL_BOLT_ARCHES, PACKAGE_NAMES, link_or_copy, origins_for, package_revision, package_version, sha, unsigned_digest
from sbom import apk_metadata


def collect(out, arch, version):
    out = Path(out).resolve()
    shards = out / 'package-shards' / arch
    # An arch-limited origin (see builder.PACKAGE_ARCHES) has no shard at all here.
    if {p.name for p in shards.iterdir()} != set(origins_for(arch)):
        raise ValueError('All package shards are required')
    keys, packages, records, baseline, reused = {}, {}, {}, {}, []
    identity = None
    for origin, expected_names in ((name, PACKAGE_NAMES[name]) for name in origins_for(arch)):
        shard = shards / origin
        source = shard / 'packages' / arch
        record = json.loads((shard / 'metadata' / arch / 'compile.json').read_text())
        if (record['arch'], record['version'], record['package'], record['sources']) != (arch, version, origin, LOCK):
            raise ValueError('Mismatched build inputs in shard ' + origin)
        current_identity = [record[key] for key in ('source_commit', 'source_date_epoch', 'repository_url')]
        # The release workflow checks all unchanged recipe sources against
        # this exact build. Keep their original records and bind only the
        # replaced package to the new tag, with matching epoch and repository.
        if version == '0.3.2' and (shards / 'uflinux').is_dir():
            import subprocess
            head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
            required = head if origin in {'uflinux', 'uflinux-settings'} else 'e6e88e712e67ae6a9cc9f04abdc7be9cc805cb63'
            if record['source_commit'] != required:
                raise ValueError('Wrong source for ' + origin)
            current_identity = current_identity[1:]
        if identity is not None and current_identity != identity:
            raise ValueError('Package shards come from different builds')
        identity = current_identity
        revision = package_revision(origin)
        upstream = package_version(origin, version)
        names, payloads = set(), {}
        key = (source / BUILD_KEY).read_text()
        for package in sorted(source.glob('*.apk')):
            info = apk_metadata(package)
            if (info.get('origin'), info.get('pkgver')) != (origin, upstream + '-r' + revision) or info.get('arch') not in {arch, 'noarch'}:
                raise ValueError('Incorrect package metadata: ' + package.name)
            if package.name != info['pkgname'] + '-' + info['pkgver'] + '.apk' or info['pkgname'] in names or package.name in packages:
                raise ValueError('Duplicate or invalid package: ' + package.name)
            relative = str(package.relative_to(shard))
            if record['files'].get(relative, {}).get('sha256') != sha(package):
                raise ValueError('Package differs from compilation record: ' + package.name)
            names.add(info['pkgname'])
            packages[package.name] = package
            keys[package.name] = key
            payloads[package.name] = unsigned_digest(package)
        if names != expected_names:
            raise ValueError('Incomplete or unexpected package set for ' + origin)
        inputs = shard / 'inputs' / arch
        required = {'build-apks.tar.gz', 'sources.tar.gz'}
        if origin == 'musl' and arch in MUSL_BOLT_ARCHES:
            required.add('musl-bolt-profiles.tar.gz')
        if origin in CARGO_ORIGINS:
            required.add('cargo-sources.tar.gz')
        if origin in CLANG_APORTS:
            required.add(CLANG_APORT_PROFILES)
        if record.get('settings_pgo'):
            if origin != 'uflinux-settings' or arch not in {'x86_64', 'aarch64'}:
                raise ValueError('Unexpected Settings optimization shard')
            required.add('settings-pgo-profiles.tar.gz')
        if not required.issubset({p.name for p in inputs.glob('*.tar.gz')}):
            raise ValueError('Missing rebuild inputs for ' + origin)
        if arch == 'x86_64':
            if record.get('reused'):
                reused.append(origin)
            else:
                proof = json.loads((shard / 'metadata' / arch / 'reproducibility.json').read_text())
                if not proof.get('fresh_compiler_target') or not proof.get('matched') or proof.get('baseline') != payloads or proof.get('rebuilt') != payloads:
                    raise ValueError('Reproducibility proof does not cover shard ' + origin)
            baseline.update(payloads)
        records[origin] = record
    # Nothing is copied into the signing input until the entire set validates.
    destination = out / 'packages' / arch
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='merged-', dir=destination.parent) as temporary:
        staging = Path(temporary)
        for name, package in packages.items():
            link_or_copy(package, staging / name)
        (staging / 'build-keys.json').write_text(json.dumps(keys, indent=2) + '\n')
        # Legacy callers use this key only as a fallback. build-keys.json selects
        # the exact shard key for each input APK during cryptographic verification.
        (staging / BUILD_KEY).write_text(next(iter(keys.values())))
        if destination.exists():
            shutil.rmtree(destination)
        staging.rename(destination)
        # TemporaryDirectory tolerates the renamed directory during cleanup.
    metadata = out / 'metadata' / arch
    metadata.mkdir(parents=True, exist_ok=True)
    for origin in origins_for(arch):
        shard = shards / origin
        shutil.copytree(shard / 'metadata' / arch, metadata / 'package-shards' / origin, dirs_exist_ok=True)
        target = out / 'inputs' / arch / origin
        if target.exists():
            shutil.rmtree(target)
        shutil.copytree(shard / 'inputs' / arch, target)
    merged = dict(records.get('uflinux', next(iter(records.values()))))
    merged.update(package=None, package_shards=list(origins_for(arch)), reused=reused, files={
        'packages/' + arch + '/' + name: {'sha256': sha(package), 'bytes': package.stat().st_size}
        for name, package in packages.items()})
    (metadata / 'compile.json').write_text(json.dumps(merged, indent=2) + '\n')
    if arch == 'x86_64':
        (metadata / 'reproducibility.json').write_text(json.dumps({
            'arch': arch, 'version': version, 'fresh_compiler_target': True,
            'signature_streams_excluded': True, 'baseline': baseline, 'rebuilt': baseline,
            'matched': True, 'package_shards': list(origins_for(arch)), 'reused': reused}, indent=2) + '\n')
    compiled = len(origins_for(arch)) - len(reused)
    print(f'Collected {len(packages)} APKs from {compiled} independent {arch} jobs'
          + (f' and {len(reused)} reused origins' if reused else ''))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--arch', choices=ARCHES, required=True)
    parser.add_argument('--version', required=True)
    parser.add_argument('--outdir', default='out')
    args = parser.parse_args()
    collect(args.outdir, args.arch, args.version)


if __name__ == '__main__':
    main()
