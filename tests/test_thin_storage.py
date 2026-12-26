"""Non-destructive checks for the same helper used by images and installers."""
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

storage = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'aports/uflinux/uflinux-storage'))


class ThinStorage(unittest.TestCase):
    def test_pool_and_spare(self):
        for size in (4600, 8192, 102400, 1048576):
            data, meta = storage['sizes'](size)
            self.assertEqual(data % 4, 0)
            self.assertEqual(size - data - 2*meta, min(2048, size//200*4))
            self.assertGreaterEqual(meta, 64)

    def test_guided_capacity_before_erasure(self):
        check = storage['check']
        for mib in (9248, 9543, 9544):
            with self.subTest(mib=mib), patch.dict(check.__globals__, call=lambda *_: str(mib << 20)), \
                    patch('shutil.which', return_value=None):
                if mib < 9544:
                    with self.assertRaisesRegex(ValueError, '8 GiB'):
                        check('/dev/example')
                else:
                    # Tool discovery comes after the capacity check.
                    with self.assertRaisesRegex(RuntimeError, 'Missing lvm'):
                        check('/dev/example')
                    self.assertEqual(storage['sizes'](mib - 1024 - 32)[0], 8192)

    def test_no_fixed_split(self):
        create = storage['create']
        calls = []
        def run(*cmd):
            calls.append(cmd)
            if cmd[0] == 'vgs':
                return '8192'
            if cmd[0] == 'blkid':
                return calls[-2][-2].split('=')[1]
        with patch.dict(create.__globals__, call=run), patch('builtins.print'):
            create('/dev/example')
        sizes = [cmd[cmd.index('-V')+1] for cmd in calls if '-V' in cmd]
        self.assertEqual(sizes, ['7904M', '7904M'])
        self.assertEqual([cmd[-1].split('/')[-1] for cmd in calls if cmd[0]=='mkfs.xfs'], ['root','home'])

    def test_prepared_disk_is_untouched(self):
        grow = storage['grow']
        with patch.dict(grow.__globals__, report=lambda *args: [{'vg_tags': ''}]), \
                patch('subprocess.run') as run:
            grow('vg', 'vg/pool', ['root', 'home'])
            run.assert_not_called()

    def test_resume_after_partition_already_grown(self):
        grow = storage['grow']
        group = dict(vg_tags='uflinux_managed', pv_count='1', vg_size='8192', vg_free='160')
        def report(cmd, fields, *args):
            if cmd == 'vgs':
                return [group]
            if cmd == 'pvs':
                return [dict(pv_name='/dev/vda2', vg_name='vg')]
            return [dict(lv_size='7904' if args[-1]=='vg/root' else '2000')]
        calls = []
        def call(*args):
            calls.append(args)
            if args[0]=="blockdev":
                return str(8192*1048576)
            if args[0]=='lsblk':
                return '2' if 'PARTN' in args else 'vda'
            if args[0]=='sfdisk':
                return '{"partitiontable":{"partitions":[{"node":"/dev/vda2","start":2048}]}}'
        with patch.dict(grow.__globals__, report=report, call=call,
                        pool_info=lambda pool:dict(lv_size='7904', lv_metadata_size='64')), \
                patch('os.path.samefile', return_value=True), patch('subprocess.run') as run:
            run.return_value.returncode = 1
            grow('vg', 'vg/pool', ['root', 'home'])
            self.assertIn(('pvresize','/dev/vda2'),calls)
            self.assertEqual([c[-1] for c in calls if c[0]=='lvextend'], ['vg/home'])
            self.assertEqual([c[-1] for c in calls if c[0]=='xfs_growfs'], ['/','/home'])

    def test_pair_requires_distinct_thin_devices_in_one_pool(self):
        pair = storage['pair']
        def call(*args):
            if 'FSTYPE' in args:
                return 'xfs'
            return '253:0' if args[-1] == '/' else '253:1'
        root = dict(vg_name='vg', lv_name='root', pool_lv='pool', segtype='thin',
                    lv_uuid='a', lv_kernel_major='253', lv_kernel_minor='0')
        home = dict(root, lv_name='home', lv_kernel_minor='1', lv_uuid='b')
        with patch.dict(pair.__globals__, call=call, report=lambda *args: [root, home]):
            self.assertEqual(pair('/', '/home'), ('vg', 'pool', ['root', 'home']))
            for changes in (dict(lv_uuid='a'), dict(pool_lv='other'), dict(vg_name='other'),
                            dict(segtype='linear')):
                with patch.dict(home, changes), self.assertRaises(ValueError):
                    pair('/', '/home')

    @unittest.skipUnless(shutil.which("cc"), "requires a C compiler")
    def test_native_polling(self):
        source = Path(__file__).resolve().parents[1] / "aports/uflinux/storage-monitor.c"
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            code = source.read_text().replace("/run/uflinux-pool", "state").replace(
                "/usr/libexec/uflinux-storage", "./storage")
            (root / "monitor.c").write_text("#define main monitor_main\n" + code + """
#undef main
int main(void) {
    int level = 0;
    char line[64];
    while (fgets(line, sizeof line, stdin)) {
        setenv("SAMPLE", line, 1);
        level = sample(level, 0);
        printf("%d\\n", level);
    }
    return 0;
}
""")
            subprocess.run(["cc", "-Wall", "-Wextra", "-Werror", "monitor.c"], cwd=root, check=True)
            for program, body in [("lvs", 'echo "$SAMPLE"'), ("wall", "echo warn >>calls"),
                                  ("storage", 'echo "$1" >>calls')]:
                stub = root / program
                stub.write_text("#!/bin/sh\n" + body + "\n")
                stub.chmod(0o700)
            result = subprocess.run(["./a.out"], cwd=root, env={"PATH": work},
                                    input="1000 80 0\n1000 80 0\n1000 10 90\n1000 95 3\n"
                                          "1000 25 0\n1000 nan 98\n1000 99 0 extra\n",
                                    text=True, capture_output=True, check=True)
            self.assertEqual(result.stdout.split(), ["80", "80", "90", "95", "0", "0", "0"])
            self.assertEqual((root / "calls").read_text().split(), ["warn"] * 3 + ["emergency"])
            self.assertEqual((root / "state").read_text(), "1000 749\n")
