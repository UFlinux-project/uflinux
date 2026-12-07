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
from vm_control import SHELL_PROMPT, root_filesystem

spec = importlib.util.spec_from_file_location("iso_vm", Path(__file__).with_name("vm-test.py"))
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)


def boot(command, disk, iso, log, arch):
    # What the live session may use. ppc64le asks for more than the others, whose
    # medium carries a repository the installer reads where it stands: that one
    # still goes to the network for every package, so its desktop is downloaded
    # package by package while the desktop is also running, and its binaries are
    # larger. The installer now keeps apk's staging on the target, so this is room
    # to work in rather than the size of the download set.
    memory = "8192" if arch == "ppc64le" else "4096"
    args = command + ["-m", memory, "-smp", "2", "-nographic", "-no-reboot"]
    if disk is not None:
        args += ["-drive", f"if=none,id=target,format=raw,file={disk}",
                 "-device", "virtio-blk-pci,drive=target,bootindex=2"]
    if iso is not None:
        args += ["-device", "virtio-scsi-pci,id=scsi",
                 "-drive", f"if=none,id=cd,format=raw,readonly=on,file={iso}",
                 "-device", "scsi-cd,drive=cd,bus=scsi.0,bootindex=1"]
    child = pexpect.spawn(args[0], args[1:], encoding="utf-8",
                          codec_errors="replace", timeout=900)
    child.logfile_read = log
    return child


def run_install(child, mode, result):
    vm.login(child, "live", "live")
    # What the medium offers decides what an installation has to fetch, and the
    # answer is different per architecture: a machine whose medium carries a
    # repository of its own reads packages where they stand, and one that does not
    # downloads the whole desktop while its own desktop is also running. Both the
    # repositories and every filesystem's room go in the log, because the failure
    # that says only `No space left on device' does not say which one ran out - and
    # the loop is written so that a missing marker is a report rather than a failed
    # command, since `sh -e' would otherwise make the absence the reason this one
    # stopped.
    vm.guest(child, "ls /media; cat /etc/apk/repositories; df -h; "
                    "for m in /media/*/apks/.boot_repository; do [ ! -e $m ] || "
                    "echo ${m%/.boot_repository}; done > /tmp/media-repo")
    result["media_repository"] = vm.guest(child, "wc -c < /tmp/media-repo").strip().splitlines()[-1].strip() != "0"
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
             f"{mkboot}; mkfs.xfs -f /dev/vda{root_part}; "
             f"mount /dev/vda{root_part} /mnt; mkdir /mnt/boot; mount /dev/vda{boot_part} /mnt/boot")
    child.sendline(f"doas uflinux-install --boot-mode {mode} --boot-disk /dev/vda --target /mnt --user alice")
    child.expect(r"Type INSTALL ([^ ]+) to install:")
    child.sendline("INSTALL " + child.match.group(1))
    child.expect("Password for alice:")
    child.sendline("uflinux-test-password")
    child.expect("Repeat password:")
    child.sendline("uflinux-test-password")
    child.expect(SHELL_PROMPT)
    # What the installation actually occupies, measured while the target is still
    # mounted and read back from a file rather than from the command's own echo,
    # which the 80-column console would wrap. The number belongs in the record:
    # the size of the installed desktop is what decides whether a machine has room
    # for it, and a failure that says only `No space left on device' does not say
    # by how much the target was too small.
    vm.guest(child, "df -m /mnt | awk 'NR == 2 { print $3 }' > /tmp/used-mib")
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
    # The target is a sparse file on the runner, so the room the guest counts is
    # only half the picture: a write the runner's own volume cannot make arrives
    # in the guest as `No space left on device', however much space the guest's
    # filesystem reports. What the volume holds is what an installation can write.
    result["runner_free_mib"] = shutil.disk_usage(out).free // 1024**2
    print(f"{args.arch}: {result['runner_free_mib']} MiB free on the runner's volume, "
          "which holds the ISO and the sparse target image")
    with tempfile.TemporaryDirectory(prefix="uflinux-arch-vm-") as temporary, (out / "console.log").open("w") as log:
        disk = Path(temporary) / "target.img"
        with disk.open("wb") as stream:
            # Sparse, so the runner writes only what the installation puts there.
            # The root filesystem is everything left after the boot partitions. The
            # installed desktop is what decides how much room a machine needs, and
            # an installation writes its whole download set to the target before it
            # commits any of it, so 9 GiB of root was not enough for ppc64le.
            stream.truncate(20 * 1024**3)
        if args.arch == "riscv64":
            firmware = vm.locate(["/usr/share/qemu-efi-riscv64/RISCV_VIRT_CODE.fd",
                                  "/usr/share/qemu-efi-riscv64/*.fd"], "RISC-V UEFI firmware")
            command = ["qemu-system-riscv64", "-machine", "virt", "-bios", "default",
                       "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={firmware}"]
            with boot(command, None, args.iso, log, args.arch) as child:
                child.expect_exact("UFLinux (Standard)")
                child.expect_exact("UFLinux (Text-based Installer)")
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
            with boot(command, None, args.iso, log, args.arch) as child:
                vm.serial_installer_session(child, "ttyAMA0" if args.arch == "aarch64" else "hvc0", log)
            result["serial_installer"] = True
            with boot(command, disk, args.iso, log, args.arch) as child:
                result["installed_root_used_mib"] = run_install(child, mode, result)
            with boot(command, disk, None, log, args.arch) as child:
                vm.login(child, "alice", "uflinux-test-password")
                musl = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
                vm.guest(child, f"apk info -e musl={musl} musl-utils={musl}; "
                         + root_filesystem("xfs"), admin=False)
            result.update(xfs_install_reboot=True, musl=musl)
    if sha(args.iso) != digest:
        raise RuntimeError("ISO changed during boot verification")
    record.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
