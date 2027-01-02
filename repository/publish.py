#!/usr/bin/env python3
"""Publish from a trusted Actions job. The only remote protocol used for writes is SFTP."""
import json
import os
import re
import shutil
import subprocess as sp
import tempfile
import time
import urllib.request
import uuid
from pathlib import Path

from feed import (APP_PROJECTS, APPS_EXTRA, ARCHES, EXTRA_APP_ORIGINS, HORIZON_ORIGIN,
                  LEGACY_PROJECTS, PROJECTS, EXTRA, NAME, KEY, URL, DIGEST, catalog,
                  filename, horizon_paths, index, metadata, owner, require, sha,
                  validate_bridge, validate_extra_apps, validate_horizon, validate_horizon_upgrade, verify_manifest)


def sftp(commands, optional=False):
    user, host, port = (os.environ['REPO_SFTP_' + n] for n in ('USER', 'HOST', 'PORT'))
    require(user == 'repo-' + os.environ['PROJECT'], 'unexpected SFTP account')
    args = ['sftp', '-q', '-6', '-b', '-', '-P', port, '-i', '/tmp/deploy',
            '-oUserKnownHostsFile=/tmp/known_hosts', '-oStrictHostKeyChecking=yes',
            '-oIdentitiesOnly=yes', '-oConnectTimeout=20', '-oServerAliveInterval=20',
            f'{user}@[{host}]']
    return sp.run(args, input='\n'.join(commands) + '\n', text=True, check=not optional,
                  stdout=sp.DEVNULL, stderr=sp.DEVNULL if optional else None).returncode == 0


def read_base(root, keys, cache):
    sftp([f'get /live/current/manifest.{ext} {root}/manifest.{ext}' for ext in ('json', 'sig')])
    old = verify_manifest(root, keys)
    sources = [(p, h, '/objects/' + h) for p, (project, h) in old['files'].items()
               if project != 'index']
    pending = {}
    for path, digest, remote in sources:
        require(DIGEST.fullmatch(digest) and re.fullmatch('[a-zA-Z0-9_+.~/-]+', remote)
                and '..' not in remote.split('/'), 'bad source')
        require(path in sum(EXTRA.values(), ()) or
                (path.partition('/')[0] in ARCHES and NAME.fullmatch(path.partition('/')[2])),
                'bad filename')
        if not (cache / digest).exists():
            pending[digest] = f'get {remote} {cache / digest}'
    if pending:
        sftp(pending.values())
    for path, digest, _ in sources:
        source = cache / digest
        require(sha(source) == digest, 'damaged ' + path)
        os.link(source, root / path)
    return old


def merge(root, keys, project, fresh, old):
    extras_active = project == APPS_EXTRA or APPS_EXTRA in old['versions']
    first_extra_release = project == APPS_EXTRA and APPS_EXTRA not in old['versions']
    transferring = horizon_paths(old) if first_extra_release else set()
    for name in EXTRA[project]:
        # Base files are hard links into the cache shared across retries.
        (root / name).unlink()
        shutil.copyfile(fresh / name, root / name)
    incoming = {}
    for arch in ARCHES:
        folder = fresh / arch
        new = list(folder.glob('*.apk'))
        previous = old['catalog'][arch]
        if not new:
            require(project == 'apps', 'missing architecture ' + arch)
            continue
        records = index(folder, keys, root / 'incoming.adb')['packages']
        incoming[arch] = []
        origins = set()
        accepted = set()
        for item in records:
            name = filename(item)
            origin = item.get('origin', item['name'])
            # An apps build started before the handoff can finish after it.
            if project == 'apps' and extras_active and origin == HORIZON_ORIGIN:
                continue
            require(owner(item, extras_active) == project, 'unexpected owner for ' + name)
            origins.add(origin)
            accepted.add(name)
            incoming[arch].append(item)
        for name, item in previous.items():
            if f'{arch}/{name}' in transferring or (item['project'] == project and
                    (project not in APP_PROJECTS or item.get('origin', item['name']) in origins)):
                (root / arch / name).unlink()
        for package in new:
            if package.name not in accepted:
                continue
            dest = root / arch / package.name
            require(not dest.exists(), 'package collision')
            shutil.copyfile(package, dest)
    if project == APPS_EXTRA:
        origins = {item.get('origin', item['name']) for rows in incoming.values() for item in rows}
        validate_extra_apps(incoming, EXTRA_APP_ORIGINS if first_extra_release else origins)
        if first_extra_release:
            validate_horizon_upgrade(old, incoming)
    elif project == 'apps':
        validate_horizon(incoming)
        validate_bridge(incoming)


def sign(root, keys, private, project, old, revision, epoch):
    versions = old['versions'].copy() if old else {
        p: {'epoch': 0, 'revision': 'seed'} for p in LEGACY_PROJECTS}
    require(epoch >= versions.get(project, {'epoch': 0})['epoch'], 'older project revision')
    versions[project] = {'epoch': epoch, 'revision': revision}
    records = catalog(root, keys, private, extras_active=APPS_EXTRA in versions)
    manifest = {'id': uuid.uuid4().hex, 'project': project, 'base': old['id'] if old else None,
                'versions': versions, 'files': metadata(root, records), 'catalog': records}
    (root / 'manifest.json').write_text(json.dumps(manifest, sort_keys=True) + '\n')
    sp.run(['openssl', 'dgst', '-sha256', '-sign', private, '-out', root / 'manifest.sig',
            root / 'manifest.json'], check=True)
    require(verify_manifest(root, keys) == manifest, 'manifest verification failed')
    return manifest


def upload(root, manifest, old):
    job = manifest['id']
    known = {h for _, h in old['files'].values()} if old else set()
    commands = []
    for path, (project, digest) in manifest['files'].items():
        if digest in known or (not old and project in ('apps', 'kernel')):
            continue
        commands.append(f'put {root / path} {job}.{digest}')
        known.add(digest)
    sftp(commands + [f'put {root}/manifest.sig {job}.sig', f'put {root}/manifest.json {job}.tmp',
                     f'rename {job}.tmp {job}.ready'])
    receipt = root / 'receipt'
    for _ in range(120):
        time.sleep(5)
        if sftp([f"get /status/{manifest['project']}-{job} {receipt}"], optional=True):
            state = receipt.read_text().strip()
            if state == 'conflict':
                return False
            require(state == 'active', 'origin rejected ' + job)
            return True
    raise TimeoutError('no origin receipt for ' + job)


def check_https(root, keys, expected):
    for attempt in range(4):
        try:
            # A CDN can still hold the previous manifest, signature or index.
            # Retry a stale read with a distinct cache key for this publication.
            query = f"?snapshot={expected['id']}&attempt={attempt}" if attempt else ""
            for n in ('manifest.json', 'manifest.sig'):
                with urllib.request.urlopen(URL + '/' + n + query, timeout=30) as r:
                    (root / n).write_bytes(r.read(8 << 20))
            actual = verify_manifest(root, keys)
            project = expected['project']
            require(actual['versions'].get(project) == expected['versions'][project], 'wrong revision')
            for arch in ARCHES:
                path = arch + '/Packages.adb'
                with urllib.request.urlopen(URL + '/' + path + query, timeout=30) as r:
                    (root / path).write_bytes(r.read(8 << 20))
                require(sha(root / path) == actual['files'][path][1], 'index mismatch')
            return
        except (ValueError, OSError, sp.CalledProcessError):
            if attempt == 3:
                raise
            time.sleep(10)


def main():
    project = os.environ['PROJECT']
    require(project in PROJECTS, 'invalid project')
    private = Path('/tmp/signing')
    for env, path in [('SIGNING_KEY', private), ('DEPLOY_KEY', Path('/tmp/deploy')),
                      ('REPO_SFTP_KNOWN_HOSTS', Path('/tmp/known_hosts'))]:
        path.touch(mode=0o600, exist_ok=False)
        path.write_text(os.environ.pop(env).strip() + '\n')
    keys = Path('/tmp/trusted')
    keys.mkdir()
    shutil.copyfile(Path('/src/aports/uflinux') / KEY, keys / KEY)
    derived = sp.check_output(['openssl', 'pkey', '-in', private, '-pubout'])
    require(derived == (keys / KEY).read_bytes(), 'wrong signing key')
    cache = Path('/work/cache')
    cache.mkdir(parents=True)
    for attempt in range(4):
        with tempfile.TemporaryDirectory(dir='/work') as tmp:
            root = Path(tmp)
            for arch in ARCHES:
                (root / arch).mkdir()
            old = read_base(root, keys, cache)
            merge(root, keys, project, Path('/input'), old)
            manifest = sign(root, keys, private, project, old, os.environ['REVISION'],
                            int(os.environ['EPOCH']))
            if upload(root, manifest, old):
                print('Activated', manifest['id'], flush=True)
                check_https(root, keys, manifest)
                return
            print('Concurrent deployment, refreshing base', flush=True)
    raise RuntimeError('concurrent publication retry limit exceeded')


if __name__ == '__main__':
    main()
