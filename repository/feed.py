"""Common APK inventory and verification for the publisher and origin."""
import hashlib
import json
import re
import subprocess as sp
from pathlib import Path

ARCHES = ('x86_64', 'aarch64', 'ppc64le', 'riscv64')
LEGACY_PROJECTS = ('uflinux', 'apps', 'kernel')
APPS_EXTRA = 'apps-extra'
PROJECTS = (*LEGACY_PROJECTS, APPS_EXTRA)
APP_PROJECTS = ('apps', APPS_EXTRA)
EXTRA = {'uflinux': ('releases.json', 'kernels.json'), 'kernel': ('release.txt',),
         'apps': (), APPS_EXTRA: ()}
APPS = {'hylki', 'mission-center', 'uflinux-files', 'uflinux-hardinfo2', 'uflinux-rds',
        'uflinux-rds-moonlight', 'uflinux-software', 'uflinux-webbrowser'}
HORIZON_ORIGIN = 'horizonmc'
HORIZON_PACKAGES = {'horizonmc', 'horizonmc-client'}
EXTRA_APP_ORIGINS = {
    'anicraft', 'boxcraft', 'cadcraft', 'craft-anything', 'deckcraft', 'designcraft',
    'effectcraft', 'figcraft', 'filmcraft', 'gridcraft', 'lightcraft', 'loopcraft',
    'mailcraft', 'materialcraft', 'notecraft', 'pdfcraft', 'photocraft',
    'solidcraft', 'soundcraft', 'stencilcraft', 'texturecraft', 'vectorcraft',
    'wordcraft', HORIZON_ORIGIN,
}
# FFmpeg shards also publish their bundled dependencies. Older snapshots can
# omit these origins, and rockchip-mpp is built only for aarch64.
FFMPEG_ORIGINS = {'ffmpeg', 'libvmaf', 'openapv', 'zvbi', 'rockchip-mpp'}
# Nouveau firmware first shipped after the original feed was seeded.
# Accept it from apps without requiring it in previous snapshots.
# Bridge is optional in snapshots created before its first signed release.
APP_ORIGINS = APPS | {'uflinux-bridge', HORIZON_ORIGIN, 'linux-firmware-nouveau'} | FFMPEG_ORIGINS
KEY = 'uflinux-2026.ec384.pub'
URL = 'https://repo.uflinux.org/apk/v3.25/uflinux'
NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_+.~-]*\.apk')
DIGEST = re.compile('[0-9a-f]{64}')
NVDRIVER_USERSPACE = {'uflinux-nvdriver', 'uflinux-nvdriver-firmware-pre-gsp'}
NVDRIVER_KERNEL = {'linux-uflinux-nvdriver', 'linux-uflinux-nvdriver-modules'}
NVDRIVER_STACK = NVDRIVER_USERSPACE | {'linux-uflinux-nvdriver-driver'}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def verify_manifest(root, keys):
    sp.run(['openssl', 'dgst', '-sha256', '-verify', keys / KEY, '-signature',
            root / 'manifest.sig', root / 'manifest.json'], check=True, stdout=sp.DEVNULL)
    return json.loads((root / 'manifest.json').read_bytes())


def verify(keys, *files):
    for path in files:
        with path.open('rb') as stream:
            require(stream.read(10) == b'ADBc\x02\x09\x28\xb5\x2f\xfd',
                    f'{path.name}: expected APKv3 Zstandard level 9')
    sp.run(['apk', '--keys-dir', keys, 'verify', *files], check=True, stdout=sp.DEVNULL)


def index(directory, keys, destination, private=None):
    files = sorted(directory.glob('*.apk'))
    require(files, 'empty ' + directory.name)
    verify(keys, *files)
    args = ['apk', '--keys-dir', keys, 'mkndx', '--compression', 'zstd:9',
            '--pkgname-spec', directory.name + '/${hash}/${name}-${version}.apk',
            '-o', destination]
    if private:
        args += ['--sign-key', private]
    result = sp.run([*args, *files], stderr=sp.PIPE, check=True)
    if private:
        verify(keys, destination)
    data = dump(destination)
    require(len(data['packages']) == len(files), 'incomplete index: ' + result.stderr.decode()[-300:])
    return data


def dump(path):
    return json.loads(sp.check_output(['apk', 'adbdump', '--format', 'json', path]))


def owner(item, extras_active=False):
    if item['name'].startswith('linux-uflinux-') or item['name'] in NVDRIVER_USERSPACE:
        return 'kernel'
    origin = item.get('origin', item['name'])
    if extras_active and origin in EXTRA_APP_ORIGINS:
        return APPS_EXTRA
    return 'apps' if origin in APP_ORIGINS else 'uflinux'


BRIDGE_BACKENDS = {'x86_64': (), 'aarch64': ('box64', 'fex'),
                   'riscv64': ('box64', 'felix86'), 'ppc64le': ('box64',)}


def validate_bridge(architectures):
    """Old snapshots may omit Bridge. Every new Bridge set must be complete."""
    packages = {arch: [item for item in entries
                       if item.get('origin', item['name']) == 'uflinux-bridge']
                for arch, entries in architectures.items()}
    if not any(packages.values()):
        return
    versions = set()
    for arch in ARCHES:
        items = packages.get(arch, [])
        expected = {'uflinux-bridge', 'uflinux-bridge-advisor', 'uflinux-bridge-youki'}
        expected.update('uflinux-bridge-' + name for name in BRIDGE_BACKENDS[arch])
        require(len(items) == len(expected) and {p['name'] for p in items} == expected
                and all(p['arch'] == arch for p in items), f'{arch} invalid Bridge package set')
        versions.update(p['version'] for p in items)
    require(len(versions) == 1, 'Bridge package version mismatch')


def validate_horizon(architectures):
    """If supplied, both native APKs must have one version across all targets."""
    packages = {
        arch: [item for item in entries if item.get('origin', item['name']) == HORIZON_ORIGIN]
        for arch, entries in architectures.items()
    }
    if not any(packages.values()):
        return
    versions = set()
    for arch in ARCHES:
        entries = packages.get(arch, [])
        require(len(entries) == len(HORIZON_PACKAGES) and
                {item['name'] for item in entries} == HORIZON_PACKAGES and
                all(item['arch'] == arch for item in entries), f'{arch} missing the Horizon APK pair')
        versions.update(item['version'] for item in entries)
    require(len(versions) == 1, 'Horizon launcher and client versions must match across architectures')


def horizon_paths(manifest):
    return {f'{arch}/{name}' for arch, entries in manifest['catalog'].items()
            for name, item in entries.items() if item['project'] == 'apps'
            and item.get('origin', item['name']) == HORIZON_ORIGIN
            and item['name'] in HORIZON_PACKAGES}


def validate_horizon_upgrade(manifest, architectures):
    for path in horizon_paths(manifest):
        arch, name = path.split('/', 1)
        previous = manifest['catalog'][arch][name]['version']
        candidate = next(item['version'] for item in architectures[arch] if item['name'] == HORIZON_ORIGIN)
        comparison = sp.check_output(['apk', 'version', '-t', candidate, previous], text=True).strip()
        require(comparison == '>', 'Horizon handoff must be an upgrade')


def validate_extra_apps(architectures, origins):
    """Every selected origin must ship the same release on all target architectures."""
    for origin in sorted(origins):
        primary = []
        components = []
        for arch in ARCHES:
            packages = [item for item in architectures.get(arch, ())
                        if item.get('origin', item['name']) == origin]
            main = [item for item in packages if item['name'] == origin]
            require(len(main) == 1 and main[0]['arch'] == arch,
                    f'{arch} missing native {origin} APK')
            require(all((item['name'] == origin or item['name'].startswith(origin + '-'))
                        and item['version'] == main[0]['version']
                        and item['arch'] in (arch, 'noarch') for item in packages),
                    f'{arch} invalid {origin} component')
            primary.append(main[0]['version'])
            components.append({(item['name'], item['version']) for item in packages})
            require(len(components[-1]) == len(packages), f'{arch} duplicate {origin} component')
        require(len(set(primary)) == 1 and all(parts == components[0] for parts in components),
                f'{origin} components differ across architectures')
    if HORIZON_ORIGIN in origins:
        validate_horizon(architectures)


def filename(item):
    name = f"{item['name']}-{item['version']}.apk"
    require(NAME.fullmatch(name), 'invalid package name')
    return name


def nvdriver_packages(arch, items):
    packages = [item for item in items if item['name'] in NVDRIVER_STACK | NVDRIVER_KERNEL]
    names = {item['name'] for item in packages}
    if not names:
        return names
    require(arch == 'x86_64' and all(item['arch'] == arch for item in packages), 'wrong NVDRIVER architecture')
    require(NVDRIVER_KERNEL <= names and len(packages) == len(names), 'incomplete NVDRIVER kernel pair')
    if names & NVDRIVER_STACK:
        require(NVDRIVER_STACK <= names, 'incomplete NVDRIVER package stack')
        require(len({item['version'] for item in packages if item['name'] in NVDRIVER_STACK}) == 1,
                'mismatched NVDRIVER package versions')
    return names


def catalog(root, keys, private=None, *, extras_active=False):
    """Rebuild independently on the VM. Never serve a caller-supplied catalog."""
    result = {}
    for arch in ARCHES:
        folder = root / arch
        target = folder / 'Packages.adb'
        if private:
            data = index(folder, keys, target, private)
        else:
            verify(keys, target)
            scratch = folder / 'check.adb'
            data = index(folder, keys, scratch)
            scratch.unlink()
            require(dump(target) == data, 'wrong index for ' + arch)
        result[arch] = {}
        for item in data['packages']:
            name = filename(item)
            require(item['arch'] in (arch, 'noarch'), 'wrong architecture')
            require(re.fullmatch('[a-f0-9]{40}|[a-f0-9]{64}', item['hashes']), 'invalid hash')
            require(name not in result[arch], 'duplicate ' + name)
            require((folder / name).is_file(), 'missing ' + name)
            item['project'] = owner(item, extras_active)
            result[arch][name] = item
        items = result[arch].values()
        extra_names = {p['name'] for p in items if p['project'] == APPS_EXTRA}
        require(not any(p['name'] in extra_names for p in items if p['project'] != APPS_EXTRA),
                f'{arch} package name collision with apps-extra')
        origins = {p.get('origin', p['name']) for p in items}
        require(APPS <= origins, f'{arch} missing {APPS - origins}')
        names = {p['name'] for p in items}
        require({'uflinux-release', 'uflinux-defaults', 'musl', 'apk-tools', 'libapk', 'apk-tools-static'} <= names, 'missing OS packages')
        require(('uflinux-nvidia' in names) == (arch == 'x86_64'), 'wrong NVIDIA userland')
        kernels = {p['name'] for p in items if p['project'] == 'kernel'}
        targets = {'x86_64': ['x86_64', 'virt-x86_64', 'nvidia'],
                   'aarch64': ['aarch64', 'virt-aarch64', 'dragon-q6a', 'rpi'],
                   'riscv64': ['riscv64', 'orangepi-rv2'],
                   'ppc64le': ['ppc64le'] if kernels else []}[arch]
        nvdriver = nvdriver_packages(arch, items)
        if nvdriver:
            targets.append('nvdriver')
        expected = nvdriver - NVDRIVER_KERNEL
        for target in targets:
            kernel = 'linux-uflinux-' + target
            expected.update([kernel, kernel + '-modules'])
            for item in items:
                if item['name'] == kernel:
                    require(f"{kernel}-modules-{item['version']}.apk" in result[arch],
                            'kernel/module mismatch')
        if arch == 'x86_64':
            expected.add('linux-uflinux-nvidia-nvidia-open')
        require(kernels == expected, f'incorrect kernel set {arch}')
    validate_bridge({arch: entries.values() for arch, entries in result.items()})
    validate_horizon({arch: entries.values() for arch, entries in result.items()})
    return result


def metadata(root, records):
    result = {}
    for arch in ARCHES:
        for name, item in records[arch].items():
            result[f'{arch}/{name}'] = [item['project'], sha(root / arch / name)]
        result[f'{arch}/Packages.adb'] = ['index', sha(root / arch / 'Packages.adb')]
    for project, names in EXTRA.items():
        for name in names:
            result[name] = [project, sha(root / name)]
    return result
