"""Exercise the actual mount lifecycle in a private Linux namespace."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class CompressedLive(unittest.TestCase):
    def test_build_and_failure_leave_no_runtime_mounts(self):
        for tool in ('unshare', 'mksquashfs', 'unsquashfs', 'cpio', 'zstd'):
            if not shutil.which(tool):
                self.skipTest('missing ' + tool)
        ns = ['unshare', '-Urmpf', '--']
        if subprocess.run(ns + ['true'], stderr=subprocess.DEVNULL).returncode:
            self.skipTest('user namespaces unavailable')
        script = Path(__file__).resolve().parents[1] / 'profiles/compressed-live.sh'
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Bind a disposable device tree even if a future regression
            # mistakenly tries to remove the work directory while mounted.
            mount = root / 'mount'
            mount.write_text("""#!/bin/sh
if [ "$3" = /dev ]; then
    exec "$REAL_MOUNT" -o rbind "$PWD/devices" "$4"
fi
exec "$REAL_MOUNT" "$@"
""")
            mount.chmod(0o755)
            apk = root / 'apk'
            apk.write_text('''#!/bin/sh
set -eu
test -e "$2/proc/self/exe"
test -f "$2/dev/pts/marker"
echo test > "$2/installed"
if [ "$FAIL" = 1 ]; then exit 1; fi
''')
            apk.chmod(0o755)
            subprocess.run(ns + ['sh', '-ec', '''
                mount --make-rprivate /
                mkdir -p etc/apk media scratch devices/pts
                mount -t tmpfs tmpfs devices/pts
                touch devices/pts/marker
                echo busybox >etc/apk/world
                tar -czf media/sample.apkovl.tar.gz etc
                export ARCH=x86_64 APKROOT="$PWD" TMPDIR="$PWD/scratch"
                for FAIL in 1 0; do
                    export FAIL
                    if sh "$1" "$PWD/media" "$PWD/initrd"; then
                        test "$FAIL" = 0
                    else
                        test "$FAIL" = 1
                    fi
                    test -z "$(ls -A scratch)"
                    if grep -F "$TMPDIR/" /proc/self/mountinfo; then exit 1; fi
                done
                LC_ALL=C unsquashfs -s media/desktop.squashfs > superblock
                grep -qx 'Compression zstd' superblock
                grep -Eq '^[[:space:]]+compression-level 9$' superblock
                grep -qx 'Block size 262144' superblock
                unsquashfs -d extracted media/desktop.squashfs
                test -f extracted/installed
                for dir in proc dev; do
                    test -d extracted/$dir
                    test -z "$(ls -A extracted/$dir)"
                done
            ''', 'test', str(script)], cwd=root, env=dict(os.environ, REAL_MOUNT=shutil.which('mount'), PATH=tmp+':'+os.environ['PATH']),
                           check=True, stdout=subprocess.DEVNULL)
