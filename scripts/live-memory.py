"""Compare identical live desktops with and without the verified lower layer."""
import argparse
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

spec = importlib.util.spec_from_file_location('vm', Path(__file__).with_name('vm-test.py'))
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)


def measure(iso, memory, overlay, out):
    out.mkdir(parents=True, exist_ok=True)
    args = argparse.Namespace(iso=iso, mode='bios', timeout=1200, live_mib=memory)
    with tempfile.TemporaryDirectory() as work, (out/'console.log').open('w') as log:
        state = Path(work)
        with (state/'target.raw').open('wb') as disk:
            disk.truncate(12 << 30)
        start = time.monotonic()
        child = vm.start(args, state, log)
        try:
            vm.login(child, 'live', 'live')
            elapsed = time.monotonic() - start
            vm.wait_handoff(child, live=True, overlay=overlay)
            report = vm.try_live_desktop(child, state, out, start)
            report.update(boot_seconds=round(elapsed, 2), iso_bytes=iso.stat().st_size,
                          memory_mib=memory, overlay=overlay)
            (out/'metrics.json').write_text(json.dumps(report, indent=2))
            print(json.dumps(report), flush=True)
            return report['desktop']['used_kib']
        finally:
            child.close(force=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('iso', type=Path)
    iso = parser.parse_args().iso
    out = Path('out/vm/x86_64/memory')
    with tempfile.TemporaryDirectory() as work:
        # Alter a private copy only. The original bootloader, initramfs digest
        # and signed offline packages remain identical for the comparison.
        copy = Path(work)/'damaged.iso'
        shutil.copyfile(iso, copy)
        listing = subprocess.check_output(['xorriso', '-indev', str(copy), '-find',
            '/desktop.squashfs', '-exec', 'report_lba', '--'], text=True)
        lba = int(re.search(r'File data lba:\s*\d+\s*,\s*(\d+)', listing)[1])
        with copy.open('r+b') as stream:
            stream.seek(lba * 2048)
            if stream.read(4) != b'hsqs':
                raise ValueError('Missing SquashFS header')
            stream.write(b'bad!')
        baseline = measure(copy, 8192, False, out/'apk')
    current = measure(iso, 8192, True, out/'overlay')
    if current >= baseline:
        raise RuntimeError('No live memory reduction at equal guest RAM')
    for memory in (4096, 2048):
        measure(iso, memory, True, out/str(memory))


if __name__ == '__main__':
    main()
