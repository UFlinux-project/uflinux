#!/usr/bin/env python3
"""Validate non-x86 release ISO boot paths on their matching firmware."""
import argparse
import importlib.util
import json
from pathlib import Path
import shlex
import shutil
import tempfile

import pexpect

from builder import LOCK, sha
from vm_control import check_boot_errors, memory_mib, root_filesystem

spec = importlib.util.spec_from_file_location("iso_vm", Path(__file__).with_name("vm-test.py"))
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)


def patience(arch):
    # What one wait inside a guest is given, in seconds. Every live root is the same tmpfs
    # carrying the same desktop and the same browser, so the work asked of the guest is the
    # same everywhere; what differs is the machine it is asked of. This job runs on one
    # architecture's runners, so each of these three guests is translated instruction by
    # instruction rather than run on its own processor, and a boot that takes a minute on
    # the device the release ships to takes minutes here. The bound is the emulator's, not
    # the desktop's, and it is a bound rather than an expectation: a guest that never
    # answers its console still fails, on the far side of an hour.
    return {'riscv64': 3600, 'ppc64le': 2700}.get(arch, 1800)


def boot(command, disk, iso, log, arch, command_state):
    memory = str(memory_mib())
    args = command + ["-m", memory, "-smp", "2", "-display", "none", "-serial", "stdio",
                      "-no-reboot"]
    if disk is not None:
        args += ["-device", "virtio-gpu-pci", "-qmp", f"unix:{command_state / 'qmp.sock'},server=on,wait=off"]
        args += ["-drive", f"if=none,id=target,format=raw,file={disk}",
                 "-device", "virtio-blk-pci,drive=target,bootindex=2"]
    if iso is not None:
        args += ["-device", "virtio-scsi-pci,id=scsi",
                 "-drive", f"if=none,id=cd,format=raw,readonly=on,file={iso}",
                 "-device", "scsi-cd,drive=cd,bus=scsi.0,bootindex=1"]
    child = pexpect.spawn(args[0], args[1:], encoding="utf-8",
                          codec_errors="replace", timeout=patience(arch))
    child.logfile_read = log
    return child


def check_console(child, arch, *, live=False):
    if arch != "ppc64le":
        vm.wait_handoff(child, live=live)
        return
    # POWER uses the firmware console through login, without a splash handoff.
    vm.guest(child, """
        test "$(tty)" = /dev/hvc0 &&
        grep -qw hvc0 /sys/class/tty/console/active &&
        grep -qw loglevel=8 /proc/cmdline &&
        grep -qw plymouth.enable=0 /proc/cmdline &&
        ! grep -qw quiet /proc/cmdline &&
        test ! -e /run/uflinux-splash/started
    """, admin=False)
    if live:
        vm.check_live_root(child)
    else:
        # The installed pSeries VM has a virtio GPU as well as hvc0. Check
        # from the serial session while the greeter owns the local display.
        vm.guest(child, """
            test "$(rc-status -r)" = default
            rc-service greetd status
            for i in $(seq 1 300); do
                if pgrep -f '^/usr/bin/uflinux-lockscreen --greeter$' >/dev/null &&
                   grep -q '^enabled$' /sys/class/drm/card*-*/enabled 2>/dev/null; then
                    test "$(tty)" = /dev/hvc0
                    exit 0
                fi
                sleep 1
            done
            cat /sys/class/drm/card*-*/status
            exit 1
        """, admin=False)


def run_install(child, mode, result, log):

    vm.guest(child, "! apk info -e uflinux-ananicy && test ! -e /etc/init.d/ananicy-cpp")
    vm.guest(child, 'ls /media; cat /etc/apk/repositories; df -h; df -i; '
                    'for m in /media/*/apks/.boot_repository; do [ ! -f "$m" ] || '
                    'echo "${m%/.boot_repository}"; done > /tmp/media-repo')
    log.flush()
    check_boot_errors(Path(log.name).read_text())
    result["media_repository"] = vm.guest(child, "wc -c < /tmp/media-repo").strip().splitlines()[-1].strip() != "0"
    result["root_filesystem"] = "xfs"
    if mode == "uefi":
        layout = ["size=1G,type=U", "type=L"]
        boot_part, root_part = 1, 2
        mkboot = "mkfs.vfat -F32 /dev/vda1"
    else:
        layout = ["size=8M,type=9e1a2d38-c612-4316-aa26-8b49521e5a8b", "size=1G,type=L", "type=L"]
        boot_part, root_part = 2, 3
        mkboot = "mkfs.ext4 -F /dev/vda2"
    table = " ".join(map(shlex.quote, ["label: gpt", *layout]))
    vm.guest(child, f"printf '%s\\n' {table} | sfdisk /dev/vda; "
             f"{mkboot}; " + vm.prepare_thin(root_part, boot_part))
    vm.install_to_mounted_target(child, mode)
    # What the installation actually occupies, measured while the target is still
    # mounted and read back from a file rather than from the command's own echo,
    # which the 80-column console would wrap. The number belongs in the record:
    # the size of the installed desktop is what decides whether a machine has room
    # for it, and a failure that says only `No space left on device' does not say
    # by how much the target was too small.
    vm.guest(child, "df -Pm /mnt | awk 'NR == 2 { print $3 }' > /tmp/used-mib")
    used = vm.guest(child, "cat /tmp/used-mib")
    vm.guest(child, "test -s /mnt/boot/grub/grub.cfg; sync; umount -R /mnt")
    child.sendline("doas poweroff")
    child.expect(pexpect.EOF)
    return int(used.strip().splitlines()[-1])

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=("aarch64", "ppc64le", "riscv64"), required=True)
    parser.add_argument("--iso", type=Path, required=True)
    args = parser.parse_args()
    mode = "native" if args.arch == "ppc64le" else "uefi"
    out = Path("out/vm") / args.arch / mode
    out.mkdir(parents=True, exist_ok=True)
    record = out / "verified.json"
    record.unlink(missing_ok=True)
    digest = sha(args.iso)
    result = {"arch": args.arch, "mode": mode, "iso_sha256": digest}
    with tempfile.TemporaryDirectory(prefix="uflinux-arch-vm-") as temporary, (out / "console.log").open("w") as log:
        result["runner_free_mib"] = shutil.disk_usage(temporary).free // 1024**2
        print(f"{args.arch}: {result['runner_free_mib']} MiB free on the runner volume holding the sparse target image", flush=True)
        disk = Path(temporary) / "target.img"
        with disk.open("wb") as stream:
            # The sparse disk leaves room for packages and their installed files.
            stream.truncate(20 * 1024**3)
        if args.arch == "riscv64":
            firmware = vm.locate(["/usr/share/qemu-efi-riscv64/RISCV_VIRT_CODE.fd",
                                  "/usr/share/qemu-efi-riscv64/*.fd"], "RISC-V UEFI firmware")
            variables = disk.with_name("vars.fd")
            shutil.copyfile(vm.locate(["/usr/share/qemu-efi-riscv64/*VARS*.fd"], "RISC-V variables"), variables)
            command = ["qemu-system-riscv64", "-machine", "virt", "-bios", "default",
                       "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
                       "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={firmware}"]
            with boot(command, None, args.iso, log, args.arch, disk.parent) as child:
                child.expect_exact("Try or install UFlinux")
                child.expect_exact("Text installer")
            result["grub_menu"] = True
        else:
            if args.arch == "aarch64":
                firmware = vm.locate(["/usr/share/AAVMF/AAVMF_CODE.fd"], "Arm64 UEFI firmware")
                variables = disk.with_name("vars.fd")
                shutil.copyfile(vm.locate(["/usr/share/AAVMF/AAVMF_VARS.fd"], "Arm64 UEFI variables"),
                                variables)
                command = ["qemu-system-aarch64", "-machine", "virt", "-cpu", "cortex-a57",
                           "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={firmware}",
                           "-drive", f"if=pflash,unit=1,format=raw,file={variables}"]
            else:
                # pseries keeps a standard VGA device, and QEMU only ships the
                # x86 BIOS image that its model asks for.
                command = ["qemu-system-ppc64", "-machine", "pseries", "-vga", "none"]
        with boot(command, None, args.iso, log, args.arch, disk.parent) as child:
            vm.serial_installer_session(child, {"aarch64": "ttyAMA0", "riscv64": "ttyS0", "ppc64le": "hvc0"}[args.arch], log)
        result["serial_installer"] = True
        with boot(command, disk, args.iso, log, args.arch, disk.parent) as child:
            with vm.trace(disk.parent, out, "live"):
                vm.login(child, "live", "live")
                check_console(child, args.arch, live=True)
            result["installed_root_used_mib"] = run_install(child, mode, result, log)
        with boot(command, disk, None, log, args.arch, disk.parent) as child:
            with vm.trace(disk.parent, out, "installed"):
                vm.login(child, "alice", "uflinux-test-password")
                check_console(child, args.arch)
            vm.guest(child, "! apk info -e uflinux-ananicy && test ! -e /etc/init.d/ananicy-cpp")
            musl = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
            vm.guest(child, f"apk info -e musl={musl} musl-utils={musl}; "
                     + root_filesystem(result["root_filesystem"]) + " && test -s /run/uflinux-pool", admin=False)
        result.update({"xfs_thin_install_reboot": True}, musl=musl)
    if sha(args.iso) != digest:
        raise RuntimeError("ISO changed during boot verification")
    record.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
