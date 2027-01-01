"""Device disk images are laid out, described and checked deterministically."""
import argparse
import contextlib
import errno
import gzip
import io
import json
from pathlib import Path
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import builder
from builder import (DEVICES, device_environment, device_image_name, device_nura_repository,
                     device_partitions, device_partition_script, device_packages,
                     device_repositories, device_target, device_uuids, device_verify_image)

# The kernel index is resolved from the release server at build time, so the
# offline tests stand in for it. The versions in the fixture are the ones the
# assertions below expect; nothing there claims to be the current release.
KERNEL_INDEX = json.loads((Path(__file__).resolve().parent / "fixtures" /
                           "kernel-index.json").read_text())

# What a generated extlinux menu looks like, and where it sits on the boot
# partition. The verifier reads the menu instead of being told which boards an
# image supports, so these stand in for the profile's own output.
MENU_PATH = "extlinux/extlinux.conf"
ROOT_UUID = "7f142807-9960-e656-c4ec-87a12de8ec34"
MENU = (b"LABEL uflinux-standard\n"
        b"\tMENU LABEL UFLinux (Orange Pi RV2)\n"
        b"\tLINUX /boot/vmlinuz\n\tINITRD /boot/initramfs\n"
        b"\tFDT /dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb\n"
        b"\tAPPEND root=UUID=fixture\n")

_kernel_index = patch("builder.kernels", return_value=KERNEL_INDEX)


def setUpModule():
    _kernel_index.start()


def tearDownModule():
    _kernel_index.stop()


class DeviceLayoutTests(unittest.TestCase):
    def test_geometry_is_sector_aligned(self):
        layout = device_partitions(8_000_000_000)
        self.assertEqual(layout["esp_start"], builder.ESP_START)
        self.assertEqual(layout["root_start"], builder.ESP_START + builder.ESP_SECTORS)
        self.assertEqual(layout["total"], 15_625_000)
        self.assertEqual(layout["esp_size"], builder.ESP_SECTORS)
        # A 1 MiB backup GPT is reserved at the end of the disk.
        self.assertEqual(layout["root_size"], layout["total"] - layout["root_start"] - 2048)
        self.assertLess(layout["root_start"] + layout["root_size"], layout["total"])
        with self.assertRaises(ValueError):
            device_partitions(256 << 20)
        with self.assertRaises(ValueError):
            device_partitions(8_000_000_001)

    def test_uuids_are_stable_and_well_formed(self):
        first = device_uuids("0.1.0:rpi:aarch64")
        self.assertEqual(first, device_uuids("0.1.0:rpi:aarch64"))
        self.assertNotEqual(first["disk"], device_uuids("0.1.0:vm:aarch64")["disk"])
        for role in ("disk", "esp", "root"):
            value = first[role]
            self.assertEqual(len(value), 36, role)
            self.assertEqual(value, value.upper(), role)
            self.assertEqual([len(part) for part in value.split("-")], [8, 4, 4, 4, 12], role)
        self.assertEqual(len(first["serial"]), 8)
        self.assertEqual(first["serial"], first["serial"].lower())

    def test_partition_script_pins_guids_and_types(self):
        uuids = device_uuids("0.1.0:rpi:aarch64")
        script = device_partition_script(device_partitions(8_000_000_000), uuids)
        self.assertIn("label: gpt", script)
        self.assertIn("label-id: " + uuids["disk"], script)
        self.assertIn("type=" + builder.GPT_ESP_TYPE, script)
        self.assertIn("type=" + builder.GPT_LVM_TYPE, script)
        self.assertIn("uuid=" + uuids["esp"], script)
        self.assertIn("uuid=" + uuids["root"], script)
        self.assertIn("name=ESP", script)
        pc = device_partition_script(device_partitions(8_000_000_000, bios=True), uuids, bios=True)
        self.assertIn("type=" + builder.GPT_BIOS_TYPE, pc)
        self.assertIn("name=LVM", pc)

    def test_image_names_match_the_release_assets(self):
        self.assertEqual(device_image_name("0.1.0", "rpi", "aarch64"),
                         "uflinux-0.1.0-rpi-aarch64.img.zst")

    def test_architecture_without_a_target_is_rejected(self):
        self.assertIs(device_target(DEVICES, "rpi", "aarch64"), DEVICES["rpi"])
        with self.assertRaises(ValueError):
            device_target(DEVICES, "rpi", "x86_64")
        with self.assertRaises(ValueError):
            device_target(DEVICES, "spacemit-k1", "aarch64")


class DeviceRootfsTests(unittest.TestCase):
    def test_root_snapshot_preserves_mountpoints_without_build_mount_contents(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "source"
            destination = Path(temporary) / "rootfs"
            for name in ("dev", "proc", "sys", "run", "project"):
                (source / name).mkdir(parents=True)
                (source / name / "build-only").write_text("must not ship")
            (source / "etc").mkdir()
            (source / "etc/hostname").write_text("uflinux-test\n")
            with patch.dict(os.environ, {"TAR_OPTIONS": ""}):
                builder.device_snapshot(source, destination, rootfs=True)
            for name in ("dev", "proc", "sys", "run"):
                self.assertTrue((destination / name).is_dir(), name)
                self.assertEqual(list((destination / name).iterdir()), [], name)
                self.assertEqual((destination / name).stat().st_mode & 0o777, 0o755)
            self.assertFalse((destination / "project").exists())
            self.assertEqual((destination / "etc/hostname").read_text(), "uflinux-test\n")

    def test_root_snapshot_preserves_file_capabilities(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "source"
            source.mkdir()
            helper = source / "helper"
            helper.touch()
            # Linux v2 file capability with CAP_NET_BIND_SERVICE permitted/effective.
            capability = struct.pack("<IIIII", 0x02000001, 1 << 10, 0, 0, 0)
            try:
                os.setxattr(helper, "security.capability", capability)
            except OSError as error:
                if error.errno in (errno.EPERM, errno.EACCES, errno.ENOTSUP):
                    self.skipTest("test requires a filesystem and user with file capability support")
                raise
            destination = Path(temporary) / "rootfs"
            builder.device_snapshot(source, destination, rootfs=True)
            self.assertEqual(os.getxattr(destination / helper.name, "security.capability"),
                             os.getxattr(helper, "security.capability"))

    def test_esp_snapshot_does_not_gain_root_mountpoints(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / "esp-source"
            (source / "boot").mkdir(parents=True)
            (source / "boot/vmlinuz").write_bytes(b"kernel")
            destination = Path(temporary) / "esp"
            builder.device_snapshot(source, destination)
            self.assertEqual(sorted(path.name for path in destination.iterdir()), ["boot"])

    def test_build_uses_the_copied_signed_repository(self):
        lines = device_repositories("/repo", "aarch64").splitlines()
        self.assertEqual(lines[0], "/repo/aarch64/Packages.adb")
        self.assertEqual(len(lines), 5, lines)
        self.assertTrue(all(line in ("/device-kernels/aarch64/Packages.adb", "/repo/aarch64/Packages.adb", "/image-apps.adb") or line.startswith("https://") for line in lines),
                        lines)

    def test_shipped_image_points_at_the_published_repository(self):
        lines = device_repositories("https://example.invalid/uflinux/0.1.0", "aarch64").splitlines()
        self.assertEqual(lines, ["v3 https://example.invalid/uflinux/0.1.0",
                                 "https://cdn.alpinelinux.org/v3.25/main",
                                 "https://cdn.alpinelinux.org/v3.25/community"])

    def test_nura_suite_stays_out_of_the_repositories_file(self):
        # A visible Nura line makes apk's solver unresolvable for any install
        # that pulls in a kernel (postmarketos-mkinitfs vs mkinitfs), so the
        # file only ever lists the UFLinux repo, Alpine and the apps repository.
        # The profile reaches Nura through apk fetch --repository instead.
        lines = device_repositories("/repo", "aarch64").split()
        self.assertEqual(len(lines), 5, lines)
        self.assertNotIn("nura", " ".join(lines))
        self.assertEqual(device_nura_repository(),
                         "https://mirror.nura.eco/postmarketos/v26.06")

    def test_apps_repository_is_listed_for_every_supported_architecture(self):
        for arch in builder.ARCHES:
            with self.subTest(arch=arch):
                lines = device_repositories("/repo", arch).split()
                self.assertIn("/image-apps.adb", lines)

    def test_shared_desktop_and_boot_tools_are_installed(self):
        packages = device_packages(DEVICES["vm"], "x86_64")
        for required in ("uflinux-desktop-base", "uflinux-device", "uflinux-oobe", "alpine-base", "zstd",
                         "e2fsprogs-extra", "cloud-utils-growpart", "linux-uflinux-virt-x86_64=7.3.6-r14",
                         "linux-uflinux-virt-x86_64-modules=7.3.6-r14",
                         "musl-locales", "uflinux-webbrowser", "vulkan-loader"):
            self.assertIn(required, packages)
        # The kernel package depends on its modules package by exact version, so
        # an image that installed only the kernel would be unresolvable.
        self.assertEqual(packages.count("linux-uflinux-virt-x86_64-modules=7.3.6-r14"), 1)
        # The minirootfs already carries Alpine's musl, so only an exact version
        # makes apk replace it with the UFLinux build.
        musl = builder.LOCK["musl"]["version"] + "-r" + builder.LOCK["musl"]["revision"]
        self.assertIn("musl=" + musl, packages)
        self.assertIn("musl-utils=" + musl, packages)
        self.assertNotIn("musl", packages)
        self.assertNotIn("uflinux-live", packages)
        self.assertEqual(packages.count("efibootmgr"), 1)
        # dtbloader and the Nura kernel reach the image through
        # UFLINUX_NURA_PACKAGES (fetched and unpacked by the profile), never
        # through the installed package set.
        # Every architecture takes the same browser: the apps repository indexes
        # the UFLinux web browser for all four, so no device image needs a
        # substitute and none of them lists the ad blocker by hand, which the
        # browser brings as its own dependency.
        riscv = device_packages(DEVICES["spacemit-k1"], "riscv64")
        self.assertIn("uflinux-webbrowser", riscv)
        self.assertNotIn("firefox-esr", riscv)
        self.assertNotIn("ublock-origin", riscv)
        qcom_packages = device_packages(DEVICES["qcs6490"], "aarch64")
        self.assertIn("uflinux-webbrowser", qcom_packages)
        self.assertNotIn("firefox-esr", qcom_packages)
        self.assertNotIn("ublock-origin", qcom_packages)
        self.assertNotIn("dtbloader", qcom_packages)
        self.assertNotIn("linux-postmarketos-qcom-sc7280", qcom_packages)
        self.assertIn("linux-uflinux-dragon-q6a=7.0.11-r14", qcom_packages)
        self.assertIn("linux-uflinux-dragon-q6a-modules=7.0.11-r14", qcom_packages)
        self.assertNotIn("linux-lts", qcom_packages)
        self.assertNotIn("efibootmgr", device_packages(DEVICES["spacemit-k1"], "riscv64"))

    def test_device_storage_tools(self):
        for name, device in DEVICES.items():
            arch = device["arches"][0]
            packages = device_packages(DEVICES[name], arch)
            self.assertNotIn("f2fs-tools", packages, name)
            self.assertIn("xfsprogs", packages, name)
            self.assertIn("uflinux-device", packages)

    def test_environment_covers_the_profile_contract(self):
        env = device_environment("rpi", DEVICES["rpi"], "aarch64", "0.1.0",
                                 "01234567-89AB-4CDE-8F01-23456789ABCD", "/device-esp")
        self.assertEqual(env["UFLINUX_DEVICE"], "rpi")
        self.assertEqual(env["UFLINUX_BOOT"], "rpi")
        self.assertEqual(env["UFLINUX_SERIAL"], "ttyAMA0")
        self.assertEqual(env["UFLINUX_ROOT_PARTUUID"],
                         "01234567-89AB-4CDE-8F01-23456789ABCD")
        self.assertEqual(env["UFLINUX_ESP"], "/device-esp")
        self.assertEqual(env["UFLINUX_ROOTFS"], "xfs")
        self.assertEqual(env["UFLINUX_INITRAMFS_COMPRESSION"], "zstd")
        self.assertNotIn("UFLINUX_DTB", env)
        self.assertNotIn("UFLINUX_NURA_PACKAGES", env)
        self.assertNotIn("UFLINUX_INITRAMFS_FILES", env)
        self.assertNotIn("UFLINUX_INITRAMFS_MODULES", env)
        qcom = device_environment("qcs6490", DEVICES["qcs6490"], "aarch64", "0.1.0",
                                  "01234567-89AB-4CDE-8F01-23456789ABCD", "/device-esp")
        self.assertEqual(qcom["UFLINUX_NURA_PACKAGES"],
                         "dtbloader")
        self.assertEqual(qcom["UFLINUX_NURA_REPOSITORY"], device_nura_repository())
        self.assertEqual(qcom["UFLINUX_DTBLOADER"], "/usr/share/dtbloader/dtbloader.efi")
        # The actual Nura 7.0.8 kernel enables RD_GZIP but disables RD_ZSTD.
        self.assertEqual(qcom["UFLINUX_INITRAMFS_COMPRESSION"], "gzip")
        # systemd-boot is told about the board tree through its own variable, so
        # that the extlinux-only FDT path stays untouched.
        self.assertEqual(qcom["UFLINUX_DEVICETREE"], DEVICES["qcs6490"]["dtb"])
        self.assertNotIn("UFLINUX_DTB", qcom)
        # The QUP I2C driver is built into the Nura kernel, so its firmware has
        # no .ko for mkinitfs to find and must be named for custom_files.
        self.assertEqual(qcom["UFLINUX_INITRAMFS_FILES"],
                         " ".join(DEVICES["qcs6490"]["initramfs_files"]))
        # The HDMI bridge and connector are loadable modules that nothing else
        # loads before the root is mounted, so they have to be named too.
        self.assertEqual(qcom["UFLINUX_INITRAMFS_MODULES"],
                         " ".join(DEVICES["qcs6490"]["initramfs_modules"]))
        k1 = device_environment("spacemit-k1", DEVICES["spacemit-k1"], "riscv64", "0.1.0",
                                "01234567-89AB-4CDE-8F01-23456789ABCD", "/device-esp")
        self.assertEqual(k1["UFLINUX_DTB"], DEVICES["spacemit-k1"]["dtb"])
        self.assertEqual(k1["UFLINUX_SERIAL"], "ttyS0")
        vm = device_environment("vm", DEVICES["vm"], "x86_64", "0.1.0",
                                "01234567-89AB-4CDE-8F01-23456789ABCD", "/device-esp")
        self.assertEqual(vm["UFLINUX_ROOTFS"], "xfs")
        self.assertNotIn("UFLINUX_F2FS_COMPRESS", vm)


class DevicePcBootTests(unittest.TestCase):
    """A PC disk image carries a BIOS chain and a UEFI chain on the same ESP."""

    # A bootstrap that differs from the zero-filled disk, so a missing or
    # unmoved MBR is detectable.
    bootstrap = bytes(range(256)) + bytes(184)

    def esp(self):
        return {"boot/vmlinuz": b"MZkern", "boot/initramfs": b"\x28\xb5\x2f\xfd",
                "boot/grub/grub.cfg": b"set default=0", "EFI/BOOT/BOOTX64.EFI": b"MZ"}

    def check(self, esp=None, rootfs="xfs", arch="x86_64", device=None, **kwargs):
        return DeviceImageCheckTests.report(
            self, "pc", self.esp() if esp is None else esp, rootfs=rootfs, arch=arch,
            device=device or DEVICES["pc-xfs"], **kwargs)

    def test_pc_disk_needs_grub_core_and_menu(self):
        self.assertEqual(self.check()["boot"], "pc")
        with self.assertRaisesRegex(ValueError, "GRUB MBR"):
            self.check(disk_mbr=bytes(440))
        with self.assertRaisesRegex(ValueError, "GRUB BIOS boot partition"):
            self.check(bios=False)
        esp = self.esp()
        del esp["boot/grub/grub.cfg"]
        with self.assertRaisesRegex(ValueError, "grub.cfg"):
            self.check(esp=esp)

class DeviceImageCheckTests(unittest.TestCase):
    def report(self, boot, esp_files, initramfs=b"\x28\xb5\x2f\xfd" + b"initramfs",
               rootfs="xfs", arch="aarch64", device=None, bios=True,
               disk_mbr=b"bootstrap"):
        """Run the checker against a synthetic disk whose ESP is faked."""
        uuids = device_uuids("0.1.0:check:" + boot)
        layout = device_partitions(1 << 30, bios=boot == "pc")
        with tempfile.TemporaryDirectory() as temporary:
            image = Path(temporary) / "disk"
            body = b"\0" * 512 + b"LABELONE"
            image.write_bytes(b"\0" * (layout["root_start"] * builder.SECTOR) + body)
            if disk_mbr is not None:
                with image.open("r+b") as handle:
                    handle.write(disk_mbr)
            if boot == "pc":
                with image.open("r+b") as handle:
                    handle.seek(layout["bios_start"] * builder.SECTOR)
                    handle.write(b"core")
            stage = image.parent / (image.name + "-esp")

            def extract(source, destination, esp_start=builder.ESP_START):
                destination.mkdir(parents=True, exist_ok=True)
                for name, content in esp_files.items():
                    target = destination / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(content)

            def geometry(source):
                esp = {"start": layout["esp_start"], "size": layout["esp_size"],
                       "uuid": uuids["esp"]}
                return {"disk": uuids["disk"], "esp": esp,
                        "bios": {"start": layout["bios_start"], "type": builder.GPT_BIOS_TYPE} if bios else None,
                        "root": {"start": layout["root_start"], "size": layout["root_size"],
                                 "uuid": uuids["root"]}}

            saved_layout, saved_extract = builder.device_layout, builder.device_extract
            builder.device_layout, builder.device_extract = geometry, extract
            try:
                report = device_verify_image(image, device or {"boot": boot, "rootfs": rootfs},
                                             arch, uuids, layout)
            finally:
                builder.device_layout, builder.device_extract = saved_layout, saved_extract
            self.assertFalse(stage.exists(), "the ESP extraction must be cleaned up")
            return report

    def test_report_records_geometry_and_boot_payload(self):
        report = self.report("efi", {"boot/vmlinuz": b"MZkern", "boot/initramfs": b"\x28\xb5\x2f\xfd" + b"x",
                                     "EFI/BOOT/BOOTAA64.EFI": b"MZ", "boot/grub/grub.cfg": b"config"})
        self.assertEqual(report["device_image_format"], "gpt-lvm-thin-xfs")
        self.assertEqual(report["initramfs_compression"], "zstd")
        self.assertEqual(report["boot"], "efi")
        self.assertEqual(report["partitions"]["root"]["uuid"],
                         device_uuids("0.1.0:check:efi")["root"])
        self.assertEqual(report["vmlinuz_bytes"], len(b"kernel"))

    def test_extlinux_riscv64_verifies_without_an_efi_binary(self):
        # riscv64 has no entry in EFI_SUFFIX; the extlinux boot path must not
        # look it up (the spacemit-k1 job crashed on exactly that).
        # The menu's FDT line is checked against the image, and the device trees are
        # found by file name wherever the kernel package put them, so a kernel that
        # installs one board's tree in another directory is not an image failure.
        report = self.report("extlinux", {"boot/vmlinuz": b"MZkern",
                                          "boot/initramfs": b"\x28\xb5\x2f\xfd" + b"x",
                                          "extlinux/extlinux.conf": MENU,
                                          "dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb": b"dtb",
                                          "dtbs/k1/k1-orangepi-r2s.dtb": b"dtb",
                                          "dtbs/spacemit/k1-bananapi-f3.dtb": b"dtb"},
                             arch="riscv64", device=DEVICES["spacemit-k1"])
        self.assertEqual(report["boot"], "extlinux")
        self.assertEqual(report["arch"], "riscv64")

    def test_extlinux_requires_a_device_tree_for_every_board_the_menu_offers(self):
        files = {"boot/vmlinuz": b"kernel", "boot/initramfs": b"\x28\xb5\x2f\xfd",
                 MENU_PATH: MENU, "dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb": b"dtb",
                 "dtbs/spacemit/k1-orangepi-r2s.dtb": b"dtb"}
        with self.assertRaisesRegex(ValueError, "k1-bananapi-f3.dtb"):
            self.report("extlinux", files, arch="riscv64", device=DEVICES["spacemit-k1"])

    def test_extlinux_requires_a_menu_that_names_a_device_tree(self):
        files = {"boot/vmlinuz": b"kernel", "boot/initramfs": b"\x28\xb5\x2f\xfd",
                 MENU_PATH: b"LABEL uflinux-standard\n\tAPPEND root=UUID=fixture\n",
                 "dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb": b"dtb",
                 "dtbs/spacemit/k1-orangepi-r2s.dtb": b"dtb",
                 "dtbs/spacemit/k1-bananapi-f3.dtb": b"dtb"}
        with self.assertRaisesRegex(ValueError, "names no device tree"):
            self.report("extlinux", files, arch="riscv64", device=DEVICES["spacemit-k1"])

    def test_extlinux_rejects_a_device_tree_the_image_does_not_carry(self):
        files = {"boot/vmlinuz": b"kernel", "boot/initramfs": b"\x28\xb5\x2f\xfd",
                 MENU_PATH: MENU.replace(b"/dtbs/spacemit/", b"/dtbs/gone/"),
                 "dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb": b"dtb",
                 "dtbs/spacemit/k1-orangepi-r2s.dtb": b"dtb",
                 "dtbs/spacemit/k1-bananapi-f3.dtb": b"dtb"}
        with self.assertRaisesRegex(ValueError, "dtbs/gone/"):
            self.report("extlinux", files, arch="riscv64", device=DEVICES["spacemit-k1"])

    def test_extlinux_rejects_an_append_that_overflows_vendor_uboot(self):
        files = {"boot/vmlinuz": b"kernel", "boot/initramfs": b"\x28\xb5\x2f\xfd",
                 "dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb": b"dtb",
                 "dtbs/spacemit/k1-orangepi-r2s.dtb": b"dtb",
                 "dtbs/spacemit/k1-bananapi-f3.dtb": b"dtb"}
        for size in (255, 256):
            with self.subTest(size=size):
                files[MENU_PATH] = (b"LABEL uflinux-standard\n\tFDT /dtbs/spacemit/k1-orangepi-rv2-firmware-fb.dtb\n"
                                    b"\tAPPEND ") + b"a" * size + b"\n"
                if size == 255:
                    self.report("extlinux", files, arch="riscv64", device=DEVICES["spacemit-k1"])
                else:
                    with self.assertRaisesRegex(ValueError, "256-byte U-Boot buffer"):
                        self.report("extlinux", files, arch="riscv64", device=DEVICES["spacemit-k1"])

    def run_extlinux_profile(self, trees):
        """Run the image profile's extlinux branch against a device-tree layout."""
        profile = (builder.PROJECT / "profiles/device-rootfs.sh").read_text()
        block = profile.split("\nextlinux)\n", 1)[1].split("\n\t;;\n*)", 1)[0]
        spacemit = DEVICES["spacemit-k1"]
        with tempfile.TemporaryDirectory() as path:
            esp = Path(path)
            for relative in trees:
                tree = esp / "dtbs" / relative
                tree.parent.mkdir(parents=True, exist_ok=True)
                tree.touch()
            result = subprocess.run(
                ["sh", "-ec", '. "$1"\n' + block, "test",
                 str(builder.PROJECT / "aports/uflinux/uflinux-boot-menu")],
                env=dict(os.environ, esp=path, version="0.1.0", rootfs="xfs",
                         UFLINUX_DTB=spacemit["dtb"],
                         UFLINUX_DTB_MENU=" ".join(spacemit["dtb_menu"]),
                         UFLINUX_MITIGATIONS="off", cmdline="console=ttyS0,115200n8",
                         consoleargs="",
                         rootargs=f"root=UUID={ROOT_UUID} rootwait rootfstype=xfs rootflags=ro"),
                capture_output=True, text=True)
            config = (esp / MENU_PATH).read_text() if result.returncode == 0 else ""
        return result, config

    def test_rv2_extlinux_keeps_graphical_and_recovery_entries_bootable(self):
        result, config = self.run_extlinux_profile(
            ["spacemit/k1-orangepi-rv2-firmware-fb.dtb", "spacemit/k1-orangepi-r2s.dtb",
             "spacemit/k1-bananapi-f3.dtb"])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("DEFAULT uflinux-standard\n", config)
        entries = {}
        for block in config.split("\nLABEL ")[1:]:
            label, *lines = block.splitlines()
            arguments = next(line.lstrip().removeprefix("APPEND ") for line in lines
                             if line.lstrip().startswith("APPEND "))
            self.assertLessEqual(len(arguments.encode()) + 1, 256)
            entries[label] = arguments.split()
        for mode in ("standard", "software", "debug", "tty"):
            self.assertTrue({
                "console=ttyS0,115200n8", "console=tty0", f"root=UUID={ROOT_UUID}",
                "rootflags=ro", "clk_ignore_unused", "plymouth.enable=0",
            }.issubset(entries["uflinux-" + mode]))
        # Every menu entry has to name a device tree the kernel package actually
        # ships, which is the one thing a kernel flavor change breaks in silence.
        for dtb in ("spacemit/k1-orangepi-rv2-firmware-fb.dtb", "spacemit/k1-orangepi-r2s.dtb",
                    "spacemit/k1-bananapi-f3.dtb"):
            self.assertIn("FDT /dtbs/" + dtb, config)
        self.assertIn("Orange Pi RV2, PowerVR", config)
        self.assertIn("cpufreq.off=1", entries["uflinux-standard"])
        self.assertIn("module_blacklist=k1_jpeg", entries["uflinux-standard"])
        self.assertIn("module_blacklist=powervr,k1_jpeg", entries["uflinux-software"])
        self.assertNotIn("rc_runlevel=tty", entries["uflinux-standard"])
        self.assertIn("loglevel=8", entries["uflinux-debug"])
        self.assertIn("rc_runlevel=tty", entries["uflinux-tty"])
        for board in ("orangepi-r2s", "bananapi-f3"):
            self.assertIn(f"root=UUID={ROOT_UUID}", entries[board + "-standard"])
            # The same clock argument as the RV2 entry: the menu's other two boards
            # run this kernel against the same U-Boot.
            self.assertIn("clk_ignore_unused", entries[board + "-standard"])

    def test_extlinux_menu_follows_a_device_tree_the_kernel_moved(self):
        # The kernel package owns the directory layout and the menu knows file names
        # only, so a release that reorganises its device trees moves the FDT lines
        # instead of producing an image that dies on first boot.
        result, config = self.run_extlinux_profile(
            ["k1/k1-orangepi-rv2-firmware-fb.dtb", "k1/k1-orangepi-r2s.dtb", "k1/k1-bananapi-f3.dtb"])
        self.assertEqual(result.returncode, 0, result.stderr)
        for dtb in ("k1-orangepi-rv2-firmware-fb.dtb", "k1-orangepi-r2s.dtb", "k1-bananapi-f3.dtb"):
            self.assertIn("FDT /dtbs/k1/" + dtb + "\n", config)

    def test_extlinux_menu_fails_when_the_kernel_stops_shipping_a_board(self):
        result, config = self.run_extlinux_profile(
            ["spacemit/k1-orangepi-rv2-firmware-fb.dtb", "spacemit/k1-orangepi-r2s.dtb"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("k1-bananapi-f3.dtb", result.stderr)
        self.assertEqual(config, "")

    def test_a_gzip_initramfs_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "Zstandard"):
            self.report("efi", {"boot/vmlinuz": b"MZkern",
                                "boot/initramfs": b"\x1f\x8b\x08\x00gzip"})

    def test_qcs6490_accepts_gzip_and_reports_its_actual_compression(self):
        report = self.report("efi", {"boot/vmlinuz": b"MZkern",
                                     "boot/initramfs": gzip.compress(b"070701"),
                                     "EFI/BOOT/BOOTAA64.EFI": b"MZ", "boot/grub/grub.cfg": b"config",
                                     "dtbs/qcom/qcs6490-radxa-dragon-q6a.dtb": b"dtb"},
                             device=DEVICES["qcs6490"])
        self.assertEqual(report["initramfs_compression"], "gzip")

    def test_qcs6490_reports_an_initramfs_compression_mismatch(self):
        with self.assertRaisesRegex(ValueError, "gzip stream"):
            self.report("efi", {"boot/vmlinuz": b"MZkern",
                                "boot/initramfs": b"\x28\xb5\x2f\xfd" + b"x",
                                "EFI/BOOT/BOOTAA64.EFI": b"MZ", "boot/grub/grub.cfg": b"config"},
                        device=DEVICES["qcs6490"])

    def test_unknown_initramfs_compression_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "unsupported initramfs compression"):
            self.report("efi", {}, device={"boot": "efi", "initramfs_compression": "xz"})

    def test_report_accepts_the_root_filesystem_of_the_device(self):
        esp = {"boot/vmlinuz": b"MZkern", "boot/initramfs": b"\x28\xb5\x2f\xfd" + b"x",
               "EFI/BOOT/BOOTAA64.EFI": b"MZ", "boot/grub/grub.cfg": b"config"}
        self.assertEqual(self.report("efi", esp)["device_image_format"], "gpt-lvm-thin-xfs")

    def test_missing_boot_files_are_reported(self):
        with self.assertRaisesRegex(ValueError, "initramfs"):
            self.report("efi", {"boot/vmlinuz": b"MZkern"})
        with self.assertRaisesRegex(ValueError, "BOOTAA64.EFI"):
            self.report("efi", {"boot/vmlinuz": b"MZkern",
                                "boot/initramfs": b"\x28\xb5\x2f\xfd"})
        with self.assertRaisesRegex(ValueError, "cmdline.txt"):
            self.report("rpi", {"boot/vmlinuz": b"MZkern",
                                "boot/initramfs": b"\x28\xb5\x2f\xfd"})

    def test_geometry_drift_is_rejected(self):
        uuids = device_uuids("0.1.0:check:drift")
        layout = device_partitions(1 << 30)
        with tempfile.TemporaryDirectory() as temporary:
            image = Path(temporary) / "disk"
            image.write_bytes(b"")
            saved = builder.device_layout
            builder.device_layout = lambda source: {
                "disk": uuids["disk"],
                "esp": {"start": layout["esp_start"] + 1, "uuid": uuids["esp"]},
                "root": {"start": layout["root_start"], "uuid": uuids["root"]}}
            try:
                with self.assertRaisesRegex(ValueError, "ESP starts at sector"):
                    device_verify_image(image, {"boot": "efi"}, "aarch64", uuids, layout)
            finally:
                builder.device_layout = saved

    def test_lock_pins_every_device_index(self):
        for name, device in DEVICES.items():
            if not device["nura"]:
                continue
            self.assertTrue(set(device["arches"]) <= set(builder.DEVICE_LOCK["nura"]["arches"]),
                            name)


class DeviceStageCliTests(unittest.TestCase):
    """The device stage is reachable only as --stage device --device <target>."""

    def rejected(self, *argv):
        with contextlib.redirect_stderr(io.StringIO()) as errors:
            with self.assertRaises(SystemExit) as caught:
                builder.main(list(argv))
        self.assertEqual(caught.exception.code, 2)
        return errors.getvalue()

    def test_device_requires_the_device_stage(self):
        self.assertIn("--device", self.rejected("--arch", "aarch64", "--stage", "image",
                                                "--device", "rpi"))

    def test_device_is_rejected_by_the_sign_stage(self):
        # The device job runs sign separately, without a board, so that the shared
        # repository is identical to the one the ISO job publishes.
        self.assertIn("--device", self.rejected("--arch", "aarch64", "--stage", "sign",
                                                "--device", "rpi"))

    def test_device_stage_requires_a_device(self):
        self.assertIn("--device", self.rejected("--arch", "aarch64", "--stage", "device"))

    def test_every_stage_reaches_a_builder_method(self):
        # The dispatcher looks stages up in STAGE_METHODS, so a stage without a
        # target only fails once CI runs it.
        for stage in ("bootstrap", "packages", "sign", "image", "device", "verify"):
            method = getattr(builder.Builder, builder.STAGE_METHODS.get(stage, stage), None)
            self.assertTrue(callable(method), stage)

    def test_device_must_support_the_architecture(self):
        self.assertIn("does not support x86_64",
                      self.rejected("--arch", "x86_64", "--stage", "device", "--device", "rpi"))

    def test_unknown_device_is_rejected(self):
        self.rejected("--arch", "aarch64", "--stage", "device", "--device", "bananapi")

    @unittest.skipIf(os.geteuid() == 0, "a root host would start a real build")
    def test_device_is_a_known_stage(self):
        # Past argument validation the builder insists on a root build host.
        stderr = self.rejected("--arch", "aarch64", "--stage", "device", "--device", "rpi")
        self.assertIn("build host", stderr)

    @unittest.skipIf(os.geteuid() == 0, "a root host would start a real build")
    def test_device_is_accepted_by_the_all_stage(self):
        stderr = self.rejected("--arch", "aarch64", "--stage", "all", "--device", "rpi")
        self.assertIn("build host", stderr)


if __name__ == "__main__":
    unittest.main()
