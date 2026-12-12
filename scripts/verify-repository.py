#!/usr/bin/env python3
"""Check signed repository clients in a fresh root, without a private signing key."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import urllib.error
import urllib.request

from kernel_packages import KEY, KEY_FILE, SITE, SITE_ROOT, kernel_index, resolve

from builder import ARCHES, Builder, PROJECT, SIGNING_KEY, TRUSTED_KEY, repository_url, sha, temporary_tree


def bounded_download(url, limit=1024 * 1024):
    with urllib.request.urlopen(url, timeout=30) as response:
        contents = response.read(limit + 1)
    if len(contents) > limit:
        raise ValueError('Repository metadata exceeds its size limit')
    return contents


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--outdir', default='out')
    parser.add_argument('--version', required=True)
    parser.add_argument('--arch', choices=ARCHES, default='x86_64')
    parser.add_argument('--staging', type=Path, help='Local repository root containing architecture directories')
    parser.add_argument('--repository-url', help='Published HTTPS repository root; inferred from GITHUB_REPOSITORY by default')
    args = parser.parse_args()
    out = Path(args.outdir).resolve()
    expected_key = out / 'repository' / (SIGNING_KEY + '.pub')
    public_key = expected_key.read_bytes()
    repository = repository_url(args.repository_url)
    if args.staging:
        staging = args.staging.resolve()
        manifest = (staging / 'releases.json').read_bytes()
        if (staging / (SIGNING_KEY + '.pub')).read_bytes() != public_key:
            raise ValueError('Staged repository key differs from the verified image key')
    else:
        manifest = bounded_download(repository + '/releases.json')
        if bounded_download(repository + '/' + SIGNING_KEY + '.pub', 16384) != public_key:
            raise ValueError('Published repository key differs from the verified image key')
    history = json.loads(manifest)
    if not history or history[0]['version'] != args.version:
        raise ValueError('Repository does not expose the expected release generation')
    versions = []
    for release in history:
        if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:_(?:alpha|beta|rc)[0-9]+)?', release['version']):
            raise ValueError('Invalid release version')
        names = release['packages'][args.arch]
        defaults = [name for name in names if re.fullmatch(r'uflinux-defaults-' + re.escape(release['version']) + r'-r[0-9]+\.apk', name)]
        if len(defaults) != 1:
            raise ValueError('Expected one defaults package per release generation')
        versions.append(defaults[0].removeprefix('uflinux-defaults-').removesuffix('.apk'))
    report = out / 'checks' / args.arch / ('repository-staging.json' if args.staging else 'repository-published.json')
    report.unlink(missing_ok=True)
    work = PROJECT / '.state/repository-clients'
    work.mkdir(parents=True, exist_ok=True)
    with temporary_tree(prefix='client-', dir=work) as directory:
        builder = Builder(argparse.Namespace(arch=args.arch, version=args.version, outdir=str(out),
            cache=str(PROJECT / '.cache/build'), workdir=str(directory), repository_url=repository, release=False))
        builder.bootstrap()
        # apk runs the triggers its packages ship, and those triggers write to
        # /dev/null. The rootfs tarball unpacks with an empty /dev, so the client
        # needs the host's devices bound in the way every other chroot this
        # repository runs gets them; without it a trigger fails and the install
        # of a signed release's own package set does not complete.
        with builder.mounted():
            root = builder.root
            if args.staging:
                shutil.copytree(staging / args.arch, root / 'published' / args.arch)
                source = '/published'
            else:
                source = repository
            repositories = root / 'etc/apk/repositories'
            # Keep Alpine main and community available for dependencies of the
            # packages in the repository under test.
            with repositories.open('a') as configured:
                configured.write(source + '\n')
            # A fresh root and cache ensure an already-trusted index cannot hide a
            # missing key. Keep upstream keys, but deliberately withhold our key.
            rejected = subprocess.run(['chroot', str(root), 'apk', '--no-cache', 'update'], capture_output=True, text=True)
            untrusted_install = subprocess.run(['chroot', str(root), 'apk', '--no-cache', 'add', '--simulate', 'uflinux-defaults=' + versions[0]], capture_output=True, text=True)
            # apk 3 may return zero from update while warning and discarding an
            # untrusted index. The package must still be unavailable to the solver.
            if untrusted_install.returncode == 0 or not re.search(r'untrusted|signature', rejected.stdout + rejected.stderr, re.I):
                raise RuntimeError('The repository index was not rejected without its signing key: ' + rejected.stdout + rejected.stderr)
            builder.put(TRUSTED_KEY, public_key.decode())
            def apk(*command):
                return builder.chroot('apk', '--no-cache', *command)
            apk('update')
            kernel_metadata = ((staging / 'kernels.json').read_bytes() if args.staging
                               else bounded_download(repository + '/kernels.json'))
            published = json.loads(kernel_metadata)
            # The generation names the release this one was built against, so re-read that
            # tag rather than the newest one: a kernel release published after this release
            # must not fail the comparison, while the assets the manifest advertises are
            # still checked against what the release server really reports about them.
            tag = published.get("tag")
            if not isinstance(tag, str) or published != resolve(tag):
                raise ValueError('Kernel repository generation differs from the kernel release it names')
            # An installed system upgrades its kernel from the kernel repository's own site,
            # so that site rather than a copy staged beside this release is what a client has
            # to be able to read, and the way to check a repository line is to follow it. Its
            # key is compared with the one this release bundles. The site always serves the
            # newest kernel release, which a build that pinned an earlier one need not agree
            # with: an installed machine takes whichever kernel is newest wherever it looks,
            # so the site's own release is what is verified here, and both tags go in the
            # report, where a site that stopped following the kernel repository is visible
            # without costing a release whose own kernel was verified from the release itself.
            def site_file(name, limit=16384):
                try:
                    return bounded_download(SITE_ROOT + '/' + name, limit)
                except urllib.error.HTTPError as error:
                    raise RuntimeError(f'The kernel repository site does not serve {name}: HTTP {error.code}') from error
            kernel_public = site_file(KEY)
            if kernel_public != KEY_FILE.read_bytes():
                raise ValueError('Kernel repository key differs from the bundled release key')
            site_tag = site_file('release.txt', 4096).decode().strip()
            site = resolve(site_tag)
            builder.put('etc/apk/keys/' + KEY, kernel_public.decode())
            for arch, targets in site['packages'].items():
                index = kernel_index(SITE, arch)
                for target, item in targets.items():
                    package = 'linux-uflinux-' + target
                    version = item['name'].removeprefix(package + '-').removesuffix('.apk')
                    # apk can fetch packages for another architecture without executing its
                    # scripts. apk fetch is given a package name rather than a versioned
                    # specification, so the version is asserted by the filename the fetch has
                    # to have left behind: an index serving another release would produce
                    # another name, and the verification below would have no file to read.
                    assets = [(item, package), (item['modules'], package + '-modules')]
                    if 'nvidia' in item:
                        # A driver is versioned by what it drives, not by the kernel, so its
                        # name is the one part of it that cannot be built from the kernel's.
                        driver = item['nvidia']['name'].removesuffix('.apk').rsplit('-', 2)
                        assets.append((item['nvidia'], driver[0]))
                    for asset, name in assets:
                        apk('--arch', arch, '--repository', index, 'fetch', '--output', '/tmp', name)
                        apk('verify', '/tmp/' + asset['name'])
                        (root / 'tmp' / asset['name']).unlink()
                    if arch == args.arch:
                        # Installing the kernel drags in its modules package, which is
                        # what proves the repository carries both halves. A driver is
                        # not a dependency of the kernel, so fetching it above is what
                        # proves the index holds it too.
                        apk('--repository', index, 'add', '--simulate', package + '=' + version)

            # The oldest retained generation exercises a real version upgrade after
            # the first release. Initial publication has no previous version to test.
            initial = versions[-1]
            apk('add', 'uflinux-defaults=' + initial)
            system_config = root / 'etc/xdg/labwc/rc.xml'
            marker = '\n/* repository client preservation test */\n'
            system_config.write_text(system_config.read_text() + marker)
            user_config = builder.put('home/validation/.config/labwc/rc.xml', '# personal override\n')
            # Normal world entries are unversioned. Remove the test's initial pin so
            # apk upgrade can select the current version from the signed index.
            world = root / 'etc/apk/world'
            world.write_text('\n'.join('uflinux-defaults' if entry.startswith('uflinux-defaults=') else entry
                                       for entry in world.read_text().splitlines()) + '\n')
            apk('upgrade')
            builder.verify_musl_installed()
            apk('info', '-e', 'uflinux-defaults=' + versions[0])
            if marker not in system_config.read_text() or user_config.read_text() != '# personal override\n':
                raise RuntimeError('Repository upgrade changed local configuration')
            apk('fix', '--reinstall', 'uflinux-defaults')
            if marker not in system_config.read_text():
                raise RuntimeError('Repository reinstall replaced modified system defaults')
            # Verify corruption rejection against the archive downloaded through this
            # repository layout, rather than an unrelated compiler output.
            name = 'uflinux-defaults-' + versions[0] + '.apk'
            data = (staging / args.arch / name).read_bytes() if args.staging else bounded_download(repository + '/' + args.arch + '/' + name, 16 * 1024 * 1024)
            damaged = bytearray(data)
            damaged[-12] ^= 1
            (root / 'tmp/tampered.apk').write_bytes(damaged)
            result = subprocess.run(['chroot', str(root), 'apk', 'verify', '/tmp/tampered.apk'], capture_output=True)
            if result.returncode == 0:
                raise RuntimeError('Repository client accepted a damaged package')
        report.parent.mkdir(parents=True, exist_ok=True)
        report.write_text(json.dumps({'arch': args.arch, 'version': args.version,
            'source': 'staging' if args.staging else repository, 'public_key_sha256': sha(expected_key),
            'kernel_site': SITE, 'kernel_release': tag, 'kernel_site_release': site_tag,
            'fresh_install': True, 'untrusted_index_rejected': True, 'damaged_package_rejected': True,
            'system_and_user_configuration_preserved': True, 'reinstall': True,
            'upgrade_from': initial if initial != versions[0] else None,
            'upgrade_to': versions[0], 'upgrade_note': 'No earlier release exists' if initial == versions[0] else 'Retained release upgraded through the signed index'}, indent=2) + '\n')
    print('Signed repository client checks passed: ' + str(report))


if __name__ == '__main__':
    main()
