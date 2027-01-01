#!/usr/bin/env python3
"""Boot a built device disk through its packaged GRUB loader."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

import pexpect

from boot_frames import trace
from kernel_packages import kernels
from vm_control import complete_first_boot

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--arch", choices=("x86_64", "aarch64"), required=True)
parser.add_argument("--mode", choices=("bios", "uefi"), default="uefi")
parser.add_argument("--device", choices=("vm", "pc-xfs"), default="vm")
parser.add_argument("--image", type=Path, required=True)
parser.add_argument("--log", type=Path, required=True)
args = parser.parse_args()

target = f"virt-{args.arch}" if args.device == "vm" else args.arch
filesystem = "xfs"
if args.mode == "bios" and args.arch != "x86_64":
    parser.error("BIOS testing requires x86_64")
version = kernels()["packages"][args.arch][target]["name"].removeprefix(
    f"linux-uflinux-{target}-").rsplit("-r", 1)[0]
abi = f"{version}-uflinux-{target}"
args.log.parent.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(prefix="uflinux-device-vm-") as temporary:
    disk = Path(temporary) / "disk.raw"
    if args.arch == "aarch64":
        platform = ["-machine", "virt", "-cpu", "cortex-a57",
                    "-bios", "/usr/share/qemu-efi-aarch64/QEMU_EFI.fd"]
    elif args.mode == "bios":
        platform = ["-machine", "q35"]
    else:
        variables = disk.with_name("vars.fd")
        shutil.copyfile("/usr/share/OVMF/OVMF_VARS_4M.fd", variables)
        platform = ["-machine", "q35", "-drive",
                    "if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd",
                    "-drive", f"if=pflash,format=raw,unit=1,file={variables}"]
    with disk.open("wb") as output:
        subprocess.run(["zstd", "-dc", args.image], stdout=output, check=True)
        original_mib = output.tell() // 1048576
        output.truncate((original_mib + 2048) * 1048576)
    command = ["qemu-system-" + args.arch, *platform, "-m", "2048", "-smp", "2",
               "-display", "none", "-serial", "stdio", "-vga", "none",
               "-device", "virtio-gpu-pci", "-qmp", f"unix:{disk.parent / 'qmp.sock'},server=on,wait=off", "-no-reboot", "-snapshot",
               "-drive", f"if=virtio,format=raw,file={disk}"]
    with args.log.open("w") as log:
        # Not `with pexpect.spawn(...)`: the context manager's teardown sends
        # SIGHUP and waits three seconds, and a qemu that is still emulating a
        # board ignores that signal. The child then outlives the wait, the
        # teardown raises, and the failure buries the result of a test that had
        # already passed. Ask nothing of it and kill it.
        guest = pexpect.spawn(command[0], command[1:], encoding="utf-8",
                              codec_errors="replace", timeout=300)
        try:
            guest.logfile_read = log
            with trace(disk.parent, args.log.parent, args.log.stem):
                complete_first_boot(guest)
            guest.sendline('test "$(id -un)" = alice && test "$(hostname)" = uflinux-oem && '
                           'test ! -f /var/lib/uflinux/oobe/pending && ! id user && ! id live && '
                           'apk info -e uflinux-desktop-base && ! apk info -e hylki && '
                           '! apk info -e uflinux-install && test -x /usr/bin/uflinux-oobe && test ! -e /usr/sbin/uflinux-install && '
                           'test ! -e /usr/libexec/uflinux-installer-backend && '
                           'printf "UFLINUX_%s\\n" SETUP_OK')
            guest.expect("UFLINUX_SETUP_OK")
            guest.sendline(f'test "$(uname -r)" = "{abi}" && test -b /dev/vda && '
                           '! apk info -e uflinux-ananicy && test ! -e /etc/init.d/ananicy-cpp && '
                           f'test "$(findmnt -no FSTYPE /)" = {filesystem} && test "$(findmnt -no FSTYPE -M /home)" = xfs && '
                           f'read total free < /run/uflinux-pool && test "$total" -gt {original_mib} && printf "UFLINUX_%s\\n" BOOT_OK')
            guest.expect("UFLINUX_BOOT_OK")
        finally:
            guest.close(force=True)
