"""The compressed swap policy must follow the installed RAM and the CPU."""
from graphlib import TopologicalSorter
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SERVICE = ROOT / "aports/uflinux/uflinux-zram.initd"

# The service is sourced with every path and message helper replaced, so the
# real start() runs against a fake /proc and a fake sysfs. Commands it reaches
# for outside the shell are trap scripts on PATH that record their arguments.
HARNESS = r'''
set -eu
. "$1"
root="$2"
runtime="$root/run"
meminfo="$root/meminfo"
cpuinfo="$root/cpuinfo"
mounts="$root/mounts"
zram_control="$root/sys/zram-control/hot_add"
zram_block="$root/sys/block"
zswap_module="$root/sys/zswap/parameters"
conf_file="$root/confd"
SWAPFILE="$root/swapfile"
ebegin() { :; }
eend() { [ "$1" = 0 ] || echo "failed $*" >> "$root/log"; }
ewarn() { echo "warn $*" >> "$root/log"; }
start
wait
'''


class ZramPolicyTests(unittest.TestCase):
    @staticmethod
    def record(root, commands, name, extra=''):
        trap = commands / name
        trap.write_text('#!/bin/sh\nprintf "%s %%s\\n" "$*" >> "%s/log"\n%s'
                        % (name, root, extra))
        trap.chmod(0o755)

    def stage(self, root, *, memory_kib, processors, machine, fstype='ext4',
              confd=None, zswap=True, zram_control=True, zram_device=True,
              zram0_state='0'):
        """Build a fake /proc, sysfs and mount table for one scenario."""
        root = Path(root)
        (root / "meminfo").write_text("MemTotal:       %d kB\n" % memory_kib)
        (root / "cpuinfo").write_text(
            "".join("processor\t: %d\n" % index for index in range(processors)))
        (root / "mounts").write_text("/dev/root / %s rw 0 0\n" % fstype)
        (root / "log").write_text("")
        if confd is not None:
            (root / "confd").write_text(confd)
        # A module that loaded brings one device with it, already idle and waiting
        # to be sized, and hot_add hands out the next number rather than a fresh
        # machine's zero. A fixture that pretends otherwise makes a service that
        # sizes the device it was handed indistinguishable from one that asks for
        # a second device and leaves the first unsized in /dev.
        for name, state in (("zram0", zram0_state), ("zram1", "1")):
            if not zram_device:
                break
            block = root / "sys/block" / name
            block.mkdir(parents=True)
            for attribute in ("disksize", "comp_algorithm", "mem_limit", "reset"):
                (block / attribute).write_text("")
            (block / "initstate").write_text(state + "\n")
        control = root / "sys/zram-control"
        control.mkdir(parents=True)
        if zram_control:
            (control / "hot_add").write_text("1\n")
        parameters = root / "sys/zswap/parameters"
        parameters.mkdir(parents=True)
        if zswap:
            for name in ("enabled", "compressor", "max_pool_percent",
                         "accept_threshold_percent"):
                (parameters / name).write_text("N\n")
        commands = root / "bin"
        commands.mkdir()
        for name in ("swapon", "swapoff", "mkswap", "modprobe"):
            self.record(root, commands, name)
        # A real fallocate and a real dd both leave the sized file behind, and
        # the service only formats what its own allocation produced. The size
        # after -l is an argument too, so it must not be taken for the target.
        (commands / "df").write_text("#!/bin/sh\necho headers\necho disk 90000000 0 90000000 0 /\n")
        (commands / "df").chmod(0o755)
        self.record(root, commands, "fallocate",
                    'skip=0\nfor argument in "$@"; do\n'
                    '  if [ "$skip" = 1 ]; then skip=0; continue; fi\n'
                    '  case "$argument" in -l) skip=1 ;; -*) ;; *) : > "$argument" ;; esac\n'
                    'done\n')
        self.record(root, commands, "dd",
                    'for argument in "$@"; do case "$argument" in of=*) : > "${argument#of=}";; '
                    'esac; done\n')
        uname = commands / "uname"
        uname.write_text('#!/bin/sh\nprintf "%s\\n"\n' % machine)
        uname.chmod(0o755)
        return commands

    def run_service(self, *, expect_success=True, low=False, stop=False, fail_dd=False, **scenario):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            commands = self.stage(root, **scenario)
            if low:
                self.record(root, commands, "df", "echo header; echo disk 8000000 0 4500000 0 /")
            if fail_dd:
                self.record(root, commands, "dd", "exit 1")
            completed = subprocess.run(
                ["sh", "-c", HARNESS + ("stop" if stop else ""), "sh", str(SERVICE), str(root)],
                env=dict(os.environ,
                         PATH=str(commands) + os.pathsep + os.environ['PATH']))
            self.assertEqual(completed.returncode == 0, expect_success)
            # Which device the service actually sized, so a scenario that expects
            # the module's own device cannot pass by having sized another one, and
            # the attributes below are read from the device that was used.
            devices = sorted(path.parent.name for path in (root / "sys/block").glob("zram*/disksize")
                             if path.read_text())
            attributes = {}
            for name in ("disksize", "comp_algorithm", "mem_limit"):
                attributes[name] = ""
                for device in devices:
                    text = (root / "sys/block" / device / name).read_text().strip()
                    if text:
                        attributes[name] = text
            zswap = {}
            for name in ("enabled", "compressor", "max_pool_percent"):
                path = root / "sys/zswap/parameters" / name
                zswap[name] = path.read_text().strip() if path.is_file() else None
            return {"log": (root / "log").read_text().splitlines(),
                    "devices": devices,
                    "attributes": attributes,
                    "zswap": zswap,
                    "swapfile": str(root / "swapfile") if (root / "swapfile").exists() else None}

    def test_reserve_and_write_failure_leave_zram_working(self):
        for config in (dict(low=True), dict(fail_dd=True), dict(confd="DISK_SWAP=no")):
            result = self.run_service(memory_kib=8192 * 1024, processors=4,
                                      machine="aarch64", fstype="f2fs", **config)
            self.assertIsNone(result["swapfile"])
            self.assertIn("swapon -p 100 /dev/zram0", result["log"])
            self.assertFalse(any(row.startswith("swapon -p 10 ") for row in result["log"]))

    def test_stop_leaves_preexisting_device_alone(self):
        result = self.run_service(memory_kib=2048 * 1024, processors=4,
                                  machine="aarch64", stop=True)
        self.assertEqual([row for row in result["log"] if row.startswith("swapoff ")],
                         ["swapoff /dev/zram0"])

    def test_low_memory_desktop_has_headroom_without_reserving_more_ram(self):
        for mib in (460, 512, 768):
            result = self.run_service(memory_kib=mib * 1024, processors=2, machine="x86_64")
            self.assertEqual(result["attributes"]["disksize"], "512M")
            self.assertEqual(result["attributes"]["mem_limit"], f"{mib // 4}M")
            self.assertIsNone(result["swapfile"])
            self.assertEqual(result["zswap"]["enabled"], "N")

    def test_small_board_with_weak_cpu_gets_lz4_zram_only(self):
        result = self.run_service(memory_kib=3_612_672, processors=4, machine="riscv64")
        self.assertEqual(result["attributes"]["comp_algorithm"], "lz4")
        self.assertEqual(result["attributes"]["disksize"], "1764M")
        self.assertEqual(result["attributes"]["mem_limit"], "882M")
        # Below the split there is no second layer: no swapfile, no zswap.
        self.assertIsNone(result["swapfile"])
        self.assertEqual(result["zswap"]["enabled"], "N")
        self.assertEqual([line for line in result["log"] if line.startswith("swapon -p 10 ")], [])
        self.assertEqual(result["log"], ["mkswap -L uflinux-zram /dev/zram0",
                                         "swapon -p 100 /dev/zram0"])

    def test_large_board_gets_zstd_zram_swapfile_and_zswap(self):
        result = self.run_service(memory_kib=16_777_216, processors=8, machine="x86_64")
        self.assertEqual(result["attributes"]["comp_algorithm"], "zstd")
        # Both zram sizes are clamped, so a 16 GiB machine is not asked to hold
        # half of its RAM in a compressed device.
        self.assertEqual(result["attributes"]["disksize"], "2048M")
        self.assertEqual(result["attributes"]["mem_limit"], "1024M")
        swapfile = result["swapfile"]
        self.assertIsNotNone(swapfile)
        self.assertEqual(result["zswap"], {"enabled": "1", "compressor": "zstd",
                                          "max_pool_percent": "20"})
        self.assertEqual(result["log"], ["mkswap -L uflinux-zram /dev/zram0",
                                         "swapon -p 100 /dev/zram0",
                                         "fallocate -l 8192M %s" % swapfile,
                                         "mkswap -L uflinux-swap %s" % swapfile,
                                         "swapon -p 10 %s" % swapfile])
        self.assertEqual([line for line in result["log"] if line.startswith("failed")], [])

    def test_two_core_64_bit_board_counts_as_low_end(self):
        result = self.run_service(memory_kib=16_777_216, processors=2, machine="aarch64")
        self.assertEqual(result["attributes"]["comp_algorithm"], "lz4")

    def test_confdd_overrides_win(self):
        result = self.run_service(
            memory_kib=16_777_216, processors=8, machine="x86_64",
            confd='ZRAM_COMP=lz4\nZRAM_DISKSIZE=512M\nZSWAP_COMP=lz4\nRAM_SPLIT_MIB=65536\n')
        self.assertEqual(result["attributes"]["comp_algorithm"], "lz4")
        self.assertEqual(result["attributes"]["disksize"], "512M")
        self.assertIsNone(result["swapfile"])

    def test_f2fs_root_writes_the_swapfile_instead_of_allocating_it(self):
        result = self.run_service(memory_kib=16_777_216, processors=8, machine="x86_64",
                                  fstype="f2fs")
        self.assertIsNotNone(result["swapfile"])
        self.assertEqual([line for line in result["log"] if line.startswith("fallocate")], [])
        self.assertTrue(any(line.startswith("dd if=/dev/zero") for line in result["log"]))

    def test_missing_zswap_only_costs_the_second_layer(self):
        result = self.run_service(memory_kib=16_777_216, processors=8, machine="x86_64",
                                  zswap=False)
        self.assertIsNotNone(result["swapfile"])
        self.assertEqual([line for line in result["log"] if line.startswith("failed")], [])

    def test_the_device_the_module_brought_is_the_one_that_gets_used(self):
        # An installed machine showed /dev/zram1 as its swap because the service
        # asked for a device instead of taking the idle one the module had already
        # made, which left an unsized zram0 behind and a number nothing explains.
        result = self.run_service(memory_kib=3_612_672, processors=4, machine="x86_64")
        self.assertEqual(result["devices"], ["zram0"])
        self.assertEqual(result["log"], ["mkswap -L uflinux-zram /dev/zram0",
                                         "swapon -p 100 /dev/zram0"])

    def test_a_busy_first_device_falls_back_to_hot_add(self):
        result = self.run_service(memory_kib=3_612_672, processors=4, machine="x86_64",
                                  zram0_state="1")
        self.assertEqual(result["devices"], ["zram1"])
        self.assertEqual(result["log"], ["mkswap -L uflinux-zram /dev/zram1",
                                         "swapon -p 100 /dev/zram1"])

    def test_a_machine_without_zram_reports_a_failure(self):
        result = self.run_service(memory_kib=16_777_216, processors=8, machine="x86_64",
                                  zram_control=False, zram_device=False, expect_success=False)
        self.assertIn("failed 1 cannot create a zram device", result["log"])

    def test_the_compressor_is_chosen_while_the_device_is_still_unsized(self):
        # Sizing a zram device is what initialises it, and an initialised device
        # answers a compressor write with EBUSY, so an attribute list in the
        # wrong order ships every machine on the kernel's own default. An empty
        # fake sysfs cannot show that: the write is accepted by a file. What the
        # service has to honour is the kernel's rule that the algorithm is fixed
        # by `disksize', that `mem_limit' only exists afterwards, and that the
        # device carries a swap header before swapon will read it.
        service = SERVICE.read_text()
        position = service.index("set_zram_attribute comp_algorithm")
        self.assertLess(position, service.index(' > "$zram_block/$ZRAM_DEVICE/disksize"'))
        self.assertLess(position, service.index("set_zram_attribute mem_limit"))
        self.assertLess(service.index("mkswap -L uflinux-zram"),
                        service.index("swapon -p 100"))

    def test_service_fits_alpines_boot_order(self):
        # Relevant edges from Alpine's own sysinit and boot services. 'clock' is
        # provided by hwclock, and hwdrivers already carries a need on sysfs.
        graph = {
            "modules": set(),
            "sysfs": set(),
            "clock": {"modules"},
            "fsck": {"clock", "modules"},
            "root": {"clock", "fsck"},
            "localmount": {"fsck", "root", "clock", "modules", "sysfs"},
            "uflinux-zram": set(),
        }
        script = '''
need() { printf 'after %s\\n' "$@"; }
after() { printf 'after %s\\n' "$@"; }
before() { printf 'before %s\\n' "$@"; }
keyword() { :; }
. "$1"
depend
'''
        edges = subprocess.check_output(["sh", "-c", script, "sh", str(SERVICE)], text=True)
        for line in edges.splitlines():
            direction, service = line.split()
            if direction == "after":
                graph["uflinux-zram"].add(service)
            else:
                graph.setdefault(service, set()).add("uflinux-zram")
        order = list(TopologicalSorter(graph).static_order())
        self.assertLess(order.index("sysfs"), order.index("uflinux-zram"))
        self.assertLess(order.index("modules"), order.index("uflinux-zram"))
        self.assertLess(order.index("localmount"), order.index("uflinux-zram"))


if __name__ == "__main__":
    unittest.main()
