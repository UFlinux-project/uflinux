#!/usr/bin/env python3
"""Alpine chroot build stages. Root is needed only on the disposable build host."""
import argparse
import contextlib
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import subprocess
import struct
import sys
import tarfile
import tempfile
import time
import urllib.parse
import urllib.request
import zlib
import zipfile

import ananicy_sources

from kernel_packages import (KEY as KERNEL_KEY, LIVE_TARGET, kernel_index, kernels,
                             kernel_fingerprint, live_flavor, stage_kernels, stage_local_kernel)

PROJECT = Path(__file__).resolve().parents[1]
# Which origins the apps repository publishes is the publisher's decision, and media may
# install a package from any of them: config/firmware-packages.txt names
# linux-firmware-nouveau, which apps extracts from NVIDIA's driver. The filter that copies
# the published apps index into an image therefore reads that set from repository/feed.py
# rather than keeping a list of its own, which is how media came to ask for a firmware
# package that its own copy of the apps index had filtered out.
sys.path.insert(0, str(PROJECT / "repository"))
from feed import APP_ORIGINS  # noqa: E402
LOCK = json.loads((PROJECT / "config/sources.lock.json").read_text())
ARCHES = json.loads((PROJECT / "config/architectures.json").read_text())
DEVICES = json.loads((PROJECT / "config/devices.json").read_text())
DEVICE_LOCK = json.loads((PROJECT / "config/devices.lock.json").read_text())
ESP_START = 2048
ESP_SECTORS = 1048576
SECTOR = 512
GPT_ESP_TYPE = "C12A7328-F81F-11D2-BA4B-00A0C93EC9B0"
GPT_LVM_TYPE = "E6D6D379-F507-44C2-A23C-238F2A3DF928"
# The device rootfs is assembled from a throwaway chroot whose transient mounts
# and build inputs must not become part of the installed filesystem.
DEVICE_ROOT_EXCLUDES = ("proc", "sys", "dev", "run", "cache", "repo", "nura", "project",
                        "device-esp", "device-esp.img", "device-image",
                        ".uflinux-bootstrap", "etc/apk/cache", "opt/uflinux/grub-2.14",
                        "opt/uflinux/grub-q6a", "opt/uflinux/memtest86plus")
DEVICE_ESP = "/device-esp"
DEVICE_PROJECT_DIRS = ("aports", "profiles", "config", "scripts", "patches")
PROJECT_DIRS = ("aports", "profiles", "config", "scripts", "tests", "patches", "settings")
EFI_SUFFIX = {"aarch64": "AA64", "x86_64": "X64"}
GPT_BIOS_TYPE = "21686148-6449-6E6F-744E-656564454649"
# A device image is several gigabytes of already-compressed packages, so the
# highest level would cost hours of CPU for a few percent of size.
DEVICE_IMAGE_ZSTD_LEVEL = 12
# GitHub Releases rejects an individual asset at 2 GiB, and an ISO that reaches
# it fails the release after the repository has already been deployed. Warn
# while a routine package update is still survivable news.
RELEASE_ASSET_LIMIT = 2 * 1024**3
RELEASE_ASSET_WARNING = 1900 * 1024**2
# Stage names as they appear on the command line, mapped to Builder methods.
STAGE_METHODS = {"packages": "package", "device": "device_image"}


def device_target(devices, name, arch):
    device = devices[name]
    if arch not in device["arches"]:
        raise ValueError(f"device {name} does not support {arch}")
    return device


def device_image_name(version, name, arch):
    return f"uflinux-{version}-{name}-{arch}.img.zst"


def device_uuids(seed):
    """Deterministic disk, partition and filesystem identifiers for one build."""
    def uuid(role):
        digest = hashlib.sha256(f"{seed}:{role}".encode()).hexdigest()[:32]
        return f"{digest[0:8]}-{digest[8:12]}-{digest[12:16]}-{digest[16:20]}-{digest[20:32]}".upper()
    serial = hashlib.sha256(f"{seed}:serial".encode()).hexdigest()[0:8].lower()
    return {"disk": uuid("disk"), "esp": uuid("esp"), "root": uuid("root"), "serial": serial}


def device_partitions(size_bytes, bios=False):
    """ESP and LVM partition geometry in 512 byte sectors."""
    total, remainder = divmod(size_bytes, SECTOR)
    if remainder or total <= ESP_SECTORS + 4096 + (2048 if bios else 0):
        raise ValueError(f"invalid image size {size_bytes} bytes")
    bios_start = ESP_START + ESP_SECTORS
    root_start = bios_start + (2048 if bios else 0)
    return {"esp_start": ESP_START, "esp_size": ESP_SECTORS, "root_start": root_start,
            "root_size": total - root_start - ESP_START, "total": total, "bios_start": bios_start}


def device_partition_script(layout, uuids, bios=False):
    """Serialize the ESP, optional BIOS boot partition, and final LVM partition."""
    bios_entry = (f"start={layout['bios_start']}, size=2048, type={GPT_BIOS_TYPE}, name=BIOS\n"
                  if bios else "")
    return (
        "label: gpt\n"
        f"label-id: {uuids['disk']}\n"
        f"start={layout['esp_start']}, size={layout['esp_size']}, type={GPT_ESP_TYPE}, "
        f"uuid={uuids['esp']}, name=ESP\n"
        + bios_entry +
        f"start={layout['root_start']}, size={layout['root_size']}, type={GPT_LVM_TYPE}, "
        f"uuid={uuids['root']}, name=LVM\n"
    )


def device_repositories(source, arch):
    """Keep local, pinned kernel and system packages authoritative during builds."""
    alpine = LOCK["alpine"]
    remote = "://" in source
    lines = ["v3 " + source if remote else f"{source}/{arch}/Packages.adb", f"{alpine['mirror']}/{alpine['branch']}/main",
             f"{alpine['mirror']}/{alpine['branch']}/community"]
    if not remote:
        lines.append("/image-apps.adb")
        if arch in kernels()["packages"]:
            lines.append(kernel_index("/device-kernels", arch))
    return "\n".join(lines) + "\n"


def device_nura_repository():
    """The pinned Nura suite URL. apk appends the architecture itself."""
    nura = DEVICE_LOCK["nura"]
    return f"{nura['mirror']}/{nura['branch']}"


def browser_packages(arch):
    """The web browser set an architecture's image installs.

    The desktop's own browser, which the apps repository now indexes for all four
    target architectures. One name is enough: the ad blocker and the codec filter
    arrive as the browser's own dependencies, and the language packs as an
    `install_if`, so listing them here would only add a second place that decides
    what a browser installation is. The taskbar's default favourites name this
    package's desktop entry, so the pin resolves on every image.
    `arch` stays a parameter for the day the browser itself becomes the thing that
    differs per architecture.
    """
    return ["uflinux-webbrowser"]


FIRMWARE_PACKAGES = tuple(
    line for line in (PROJECT / "config/firmware-packages.txt").read_text().splitlines()
    if line and not line.startswith("#"))


def firmware_packages():
    """The firmware packages an image installs, one per vendor.

    Alpine's linux-firmware metapackage pins every vendor, so asking for it
    always drags in linux-firmware-qcom: 163 MiB of Snapdragon board blobs that
    no PC uses and that pushed the release ISO past GitHub's per-asset limit.
    Listing the subpackages keeps that space for the Arrow Dragon Q6A image,
    which names linux-firmware-qcom itself in config/devices.json. The list is
    Alpine's own except for linux-firmware-nouveau, which Alpine may not ship and
    the apps repository extracts from NVIDIA's driver instead.
    """
    return list(FIRMWARE_PACKAGES)


def device_packages(device, arch):
    """Everything the device rootfs needs beyond the live system's package set."""
    target = device["kernel"].format(arch=arch)
    item = kernels()["packages"][arch][target]
    kernel = "linux-uflinux-" + target
    version = item["name"].removeprefix(kernel + "-").removesuffix(".apk")
    # The modules are a separate package that the kernel pins by version; asking
    # for it too keeps the requirement in the image manifest rather than only in
    # the solver.
    packages = ["uflinux-desktop-meta", ananicy_sources.PACKAGE, "uflinux-device", "uflinux-oobe", f"{kernel}={version}",
                f"{kernel}-modules={version}"] + list(device["packages"])
    if device["boot"] in ("pc", "efi"):
        packages.append("uflinux-grub")
    # The same desktop the live ISO installs, minus the live-only pieces.
    packages += ["musl-locales", "musl-locales-lang", "glib-lang", "gtk4.0-lang",
                 "vulkan-loader", "xfsprogs"]
    # An XFS root is grown online, after the first boot, by uflinux-device, and
    # Alpine ships xfs_growfs in xfsprogs-extra rather than in the xfsprogs that
    # carries mkfs.xfs. Without it the service reports the growth as failed and
    # the machine keeps the few gigabytes of the image it was written to.
    if device["rootfs"] == "xfs":
        packages.append("xfsprogs-extra")
    packages += browser_packages(arch)
    # The rootfs starts from Alpine's minirootfs, which already carries Alpine's
    # own musl, and `apk add` only ever installs what is missing: an unversioned
    # demand for musl is satisfied by the installed copy, so the UFLinux build
    # would be skipped and verify_musl_installed() would fail on the image. The
    # explicit version is what turns the demand into an upgrade, the way the
    # ISO's `apk upgrade --repository /repo` does for the live system.
    musl = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
    packages += ["alpine-base", "musl=" + musl, "musl-utils=" + musl, "apk-tools", "zstd", "util-linux",
                 "dosfstools", "mtools", "e2fsprogs", "e2fsprogs-extra", "cloud-utils-growpart"]
    packages += firmware_packages()
    if arch in ("x86_64", "aarch64") and "efibootmgr" not in packages:
        packages.append("efibootmgr")
    # Physical PCs install the matching driver and kernel on demand at setup.
    return sorted(set(packages))


def device_environment(name, device, arch, version, root_partuuid, esp):
    """Contract consumed by profiles/device-rootfs.sh."""
    env = {"UFLINUX_KERNEL_FLAVOR": "uflinux-" + device["kernel"].format(arch=arch),
           "UFLINUX_DEVICE": name, "UFLINUX_ARCH": arch,
           "UFLINUX_BOOT": device["boot"], "UFLINUX_SERIAL": device["serial"],
           "UFLINUX_INITRAMFS_COMPRESSION": device.get("initramfs_compression", "zstd"),
           "UFLINUX_CMDLINE": device["cmdline"], "UFLINUX_VERSION": version,
           "UFLINUX_ROOTFS": device["rootfs"],
           "UFLINUX_ROOT_PARTUUID": root_partuuid, "UFLINUX_ESP": esp,
           "UFLINUX_PACKAGES": " ".join(device_packages(device, arch))}
    if name == "vm" and arch == "aarch64":
        env.update(UFLINUX_SERIAL="ttyAMA0", UFLINUX_CMDLINE="quiet console=ttyAMA0,115200n8")
    if device["nura"]:
        env["UFLINUX_NURA_PACKAGES"] = " ".join(device["nura_packages"])
        env["UFLINUX_NURA_REPOSITORY"] = device_nura_repository()
        # Keep the optional Nura driver on the ESP for firmware registration.
        # GRUB loads the board DTB directly from the kernel package.
        env["UFLINUX_DTBLOADER"] = "/usr/share/dtbloader/dtbloader.efi"
    # Firmware a built-in driver needs before the root is mounted has to be
    # named explicitly: mkinitfs collects firmware from the .ko files it copies
    # and a built-in driver has none. The profile fails the build if a listed
    # file is not installed, so a firmware repackaging cannot pass silently.
    if device.get("initramfs_files"):
        env["UFLINUX_INITRAMFS_FILES"] = " ".join(device["initramfs_files"])
    # Display-chain drivers the board needs before the root is mounted, so the
    # initramfs can bring up a console on machines with no built-in simpledrm.
    if device.get("initramfs_modules"):
        env["UFLINUX_INITRAMFS_MODULES"] = " ".join(device["initramfs_modules"])
    if device["boot"] == "extlinux":
        # Names, not paths: the boot-menu generator resolves each one against the
        # device trees the installed kernel package ships, so a kernel that moves a
        # tree into another directory changes nothing here and fails loudly there.
        env["UFLINUX_DTB"] = device["dtb"]
        env["UFLINUX_DTB_MENU"] = " ".join(device.get("dtb_menu", []))
    elif device.get("dtb"):
        env["UFLINUX_DEVICETREE"] = device["dtb"]
    return env


def device_snapshot(source, destination, *, rootfs=False):
    """Copy an installed rootfs into an image staging tree, minus build artefacts."""
    destination.mkdir(parents=True, exist_ok=True)
    excludes = [f"--exclude=./{name}" for name in DEVICE_ROOT_EXCLUDES]
    # The GPU screen recorder's KMS helper relies on a file capability.
    xattrs = ("--xattrs", "--xattrs-include=security.capability") if rootfs else ()
    reader = subprocess.Popen(("tar", "-C", str(source), *excludes, *xattrs, "-p", "-f", "-", "-c", "."),
                              stdout=subprocess.PIPE)
    writer = subprocess.Popen(("tar", "-C", str(destination), "--numeric-owner",
                               *xattrs, "-xpf", "-"), stdin=reader.stdout)
    reader.stdout.close()
    writer.communicate()
    reader.wait()
    if reader.returncode or writer.returncode:
        raise RuntimeError(f"failed to snapshot {source}")
    if rootfs:
        # Excluding build-time mounts also excludes their directories. Alpine
        # must move /dev, /proc and /sys into the new root before switch_root;
        # with a read-only root it cannot create missing destinations at boot.
        # Keep this out of ESP snapshots, which share the copying helper.
        for name in ("dev", "proc", "sys", "run"):
            mountpoint = destination / name
            mountpoint.mkdir(mode=0o755, parents=True, exist_ok=True)
            mountpoint.chmod(0o755)
    return destination


def device_extract(image, destination, esp_start=ESP_START):
    """Read the ESP of an assembled disk image without mounting anything."""
    destination.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, MTOOLS_SKIP_CHECK="1")
    # mtools parses a trailing "::" on the -i operand as a drive spec and then
    # fails with "non DOS media", so the offset form carries no colons and the
    # source is given as its own operand.
    run(["mcopy", "-s", "-n", "-i", f"{image}@@{esp_start}s", "::/", str(destination) + "/"],
        env=env)
    return destination


def device_layout(image):
    """Return the GPT geometry of *image* as reported by sfdisk."""
    result = run(["sfdisk", "--dump", "--json", str(image)], stdout=subprocess.PIPE, text=True)
    table = json.loads(result.stdout).get("partitiontable", {})
    if table.get("unit") != "sectors" or int(table.get("sectorsize", 0)) != SECTOR:
        raise ValueError(f"{image} is not a {SECTOR}-byte sector disk")
    partitions = table.get("partitions", [])
    if len(partitions) not in {2, 3}:
        raise ValueError(f"{image} must have an ESP and a root partition")
    esp, root = partitions[0], partitions[-1]
    if esp.get("type", "").upper() != GPT_ESP_TYPE or root.get("type", "").upper() != GPT_LVM_TYPE:
        raise ValueError(f"{image} has the wrong partition types")
    return {"disk": table.get("id", "").upper(), "esp": esp, "root": root, "bios": partitions[1] if len(partitions) == 3 else None}


def device_write_rootfs(disk, staging, uuids, bios):
    """Populate both filesystems inside the image, never the host VG."""
    tool = PROJECT / "aports/uflinux/uflinux-storage"
    run([sys.executable, tool, "check"])
    with contextlib.ExitStack() as cleanup:
        loop = run(["losetup", "--find", "--show", "--partscan", disk],
                   stdout=subprocess.PIPE, text=True).stdout.strip()
        cleanup.callback(run, ["losetup", "--detach", loop])
        pv = loop + ("p3" if bios else "p2")
        vg = run([sys.executable, tool, "create", pv, uuids["root"].lower()],
                 stdout=subprocess.PIPE, text=True).stdout.strip()
        cleanup.callback(run, ["vgchange", "--devices", pv, "-an", vg])
        target = disk.parent / "mounted"
        target.mkdir()
        for name, path in (("root", target), ("home", target / "home")):
            path.mkdir(exist_ok=True)
            run(["mount", f"/dev/{vg}/{name}", path])
            cleanup.callback(run, ["umount", path])
        run(["cp", "-a", str(staging) + "/.", target])
        run([sys.executable, tool, "validate", target, target / "home"])
        with (target / "etc/fstab").open("w") as fstab:
            for name, mount in (("root", "/"), ("home", "/home")):
                fsid = run(["blkid", "-s", "UUID", "-o", "value", f"/dev/{vg}/{name}"],
                           stdout=subprocess.PIPE, text=True).stdout.strip()
                fstab.write(f"UUID={fsid} {mount} xfs defaults,discard 0 0\n")


def device_verify_image(image, device, arch, uuids, layout):
    """Check the assembled disk, including the board's initramfs compression."""
    rootfs = device.get("rootfs", "xfs")
    if rootfs != "xfs":
        raise ValueError("Expected XFS")
    compression = device.get("initramfs_compression", "zstd")
    signatures = {"gzip": (b"\x1f\x8b\x08", "gzip stream"),
                  "zstd": (b"\x28\xb5\x2f\xfd", "Zstandard frame")}
    if compression not in signatures:
        raise ValueError(f"{image}: unsupported initramfs compression {compression}")
    actual = device_layout(image)
    for name, expected in (("ESP", layout["esp_start"]), ("ROOT", layout["root_start"])):
        found = (actual["esp"] if name == "ESP" else actual["root"])["start"]
        if int(found) != expected:
            raise ValueError(f"{image}: {name} starts at sector {found}, expected {expected}")
    for key, role in (("esp", "ESP"), ("root", "ROOT")):
        if actual[key].get("uuid", "").upper() != uuids[key]:
            raise ValueError(f"{image}: {role} partition UUID changed")
    if actual["disk"] != uuids["disk"]:
        raise ValueError(f"{image}: disk GUID changed")
    with image.open("rb") as stream:
        stream.seek(layout["root_start"] * SECTOR + 512)
        if stream.read(8) != b"LABELONE":
            raise ValueError("Missing LVM physical volume")
    stage = image.parent / (image.name + "-esp")
    device_extract(image, stage)
    boot = {}
    for name in ("boot/vmlinuz", "boot/initramfs"):
        path = stage / name
        if not path.is_file():
            raise ValueError(f"{image}: the ESP has no {name}")
        boot[name.split("/", 1)[1] + "_bytes"] = path.stat().st_size
    with (stage / "boot/initramfs").open("rb") as handle:
        magic = handle.read(4)
    signature, description = signatures[compression]
    if not magic.startswith(signature):
        raise ValueError(f"{image}: the initramfs is not a {description}")
    if device["boot"] in {"efi", "pc"}:
        bootloader = "boot/grub/grub.cfg"
        efi = stage / "EFI/BOOT" / ("BOOT" + EFI_SUFFIX[arch] + ".EFI")
        if not efi.is_file():
            raise ValueError(f"{image}: missing {efi.name}")
        with efi.open("rb") as handle:
            if handle.read(2) != b"MZ":
                raise ValueError(f"{image}: invalid GRUB EFI executable {efi.name}")
        if device.get("dtb") and not (stage / "dtbs" / device["dtb"]).is_file():
            raise ValueError(f"{image}: missing the EFI device tree")
        if device["boot"] == "pc":
            bios = actual["bios"]
            if not bios or bios.get("type", "").upper() != GPT_BIOS_TYPE:
                raise ValueError(f"{image}: missing GRUB BIOS boot partition")
            with image.open("rb") as handle:
                if not any(handle.read(440)):
                    raise ValueError(f"{image}: missing GRUB MBR code")
                handle.seek(bios["start"] * SECTOR)
                if not any(handle.read(4096)):
                    raise ValueError(f"{image}: missing embedded GRUB core")
    elif device["boot"] == "rpi":
        bootloader = "cmdline.txt"
        if not (stage / bootloader).is_file():
            raise ValueError(f"{image}: the ESP has no {bootloader}")
        for name in ("kernel8.img", "overlays", "bcm2710-rpi-3-b.dtb",
                     "bcm2711-rpi-4-b.dtb", "bcm2712-rpi-5-b.dtb"):
            if not (stage / name).exists():
                raise ValueError(f"{image}: the Raspberry Pi boot partition lacks {name}")
    elif device["boot"] == "extlinux":
        bootloader = "extlinux/extlinux.conf"
        # Every board the device claims to support has to have a device tree on the
        # boot partition. The names come from the device config and the search from
        # the image, so a kernel that moves a tree into another directory still passes
        # and one that stops shipping it fails the image build instead of the board's
        # first boot.
        for name in [device["dtb"], *device.get("dtb_menu", [])]:
            if not list((stage / "dtbs").rglob(name)):
                raise ValueError(f"{image}: no device tree {name} for a board the menu offers")
    else:
        raise ValueError(f"{image}: unsupported boot mode {device['boot']}")
    if not (stage / bootloader).is_file():
        raise ValueError(f"{image}: the ESP has no {bootloader}")
    if device["boot"] == "extlinux":
        # And what the menu actually points at has to be there, which is the check
        # that catches a menu generator and a kernel package disagreeing.
        referenced = 0
        for line in (stage / bootloader).read_bytes().splitlines():
            fields = line.split(None, 1)
            if len(fields) != 2:
                continue
            if fields[0].upper() == b"APPEND" and len(fields[1]) + 1 > 256:
                raise ValueError(f"{image}: extlinux APPEND exceeds the 256-byte U-Boot buffer")
            if fields[0].upper() == b"FDT":
                referenced += 1
                tree = fields[1].decode().lstrip("/")
                if not (stage / tree).is_file():
                    raise ValueError(f"{image}: the extlinux menu loads /{tree}, which the image lacks")
        if not referenced:
            raise ValueError(f"{image}: the extlinux menu names no device tree")
    remove_tree(stage)
    return {"device_image_format": "gpt-lvm-thin-xfs", "initramfs_compression": compression,
            "arch": arch, "boot": device["boot"], "disk_guid": actual["disk"],
            "partitions": {"esp": {"start": layout["esp_start"], "size": layout["esp_size"],
                                   "uuid": uuids["esp"]},
                           "root": {"start": layout["root_start"], "size": layout["root_size"],
                                    "uuid": uuids["root"]}},
            **boot}
# abuild uses a disposable key for its internal archives. Only native ADB leaves the build.
import apk3
SIGN_STREAM = "RSA256"
SIGNING_KEY = apk3.KEY.removesuffix(".pub")
SIGNING_PRIVATE = "/var/lib/uflinux/keys/" + SIGNING_KEY
SIGNING_PUBLIC = SIGNING_PRIVATE + ".pub"
TRUSTED_KEY = "etc/apk/keys/" + SIGNING_KEY + ".pub"
BUILD_KEY = "build.ec.pub"
APPS_KEY = apk3.KEY
APPS_TRUSTED_KEY = "etc/apk/keys/" + APPS_KEY
APPS_BUNDLED_KEY = PROJECT / ("aports/uflinux/" + APPS_KEY)
APPS_TRUSTED_KEYS = ((APPS_TRUSTED_KEY, APPS_BUNDLED_KEY),)
PROFILE_ARCHES = {"x86_64", "aarch64"}
CLANG_APORTS = {"connman", "gpu-screen-recorder", "uflinux-compositor"}
CLANG_APORT_PROFILES = "clang-aport-profiles.tar.gz"
PACKAGE_NAMES = {
    "uflinux-ai-service": {"uflinux-ai-service"},
    "uflinux-ai-local": {"uflinux-ai-local"},
    "oo7": {"oo7", "oo7-cli", "oo7-pam", "oo7-portal", "oo7-server"},
    "key-rack": {"key-rack"},
    ananicy_sources.PACKAGE: {ananicy_sources.PACKAGE},
    "uflinux-rv2-powervr": {"uflinux-rv2-powervr"},
    "uflinux-grub": {"uflinux-grub"},
    "apk-tools": {"apk-tools", "libapk", "apk-tools-static"},
    "musl": {"musl", "musl-dev", "musl-dbg", "musl-utils", "musl-libintl"},
    "connman": {"connman", "connman-dbg", "connman-dev", "connman-doc", "connman-openrc",
                "connman-vpn", "connman-vpn-openrc"},
    "uflinux-lockscreen": {"uflinux-lockscreen"},
    "uflinux-compositor": {"uflinux-compositor"},
    "gpu-screen-recorder": {"gpu-screen-recorder", "gpu-screen-recorder-dbg",
                            "gpu-screen-recorder-dev", "gpu-screen-recorder-doc"},
    "uflinux-settings": {"uflinux-settings", "uflinux-settings-daemon", "uflinux-settings-dbg",
                         "uflinux-settings-doc", "uflinux-settings-system", "uflinux-settings-system-openrc", "uflinux-desktop", "uflinux-screencapture"},
    "uflinux-install": {"uflinux-install"},
    "uflinux-oobe": {"uflinux-oobe"},
    "uflinux": {"font-ubuntu-sans-variable", "font-ubuntu-sans-mono-variable", "uflinux", "uflinux-defaults", "uflinux-desktop-meta",
                "uflinux-live", "uflinux-live-openrc", "uflinux-setup-common", "uflinux-release", "uflinux-bootsplash-openrc",
                "uflinux-initramfs", "uflinux-device", "uflinux-zram", "uflinux-hwdb"},
    "simp1e-cursors": {"simp1e-cursors", "simp1e-cursors-adw-dark"},
    # Userspace for the open kernel modules the kernel repository publishes. The
    # vendor ships pre-stripped binaries, so there are no -dbg/-doc splits here.
    "uflinux-nvidia": {"uflinux-nvidia", "uflinux-nvidia-libs", "uflinux-nvidia-utils",
                       "uflinux-nvidia-firmware", "uflinux-nvidia-opencl"},
}
WORKSPACE_ORIGINS = {"uflinux-settings", "uflinux-install", "uflinux-oobe", "uflinux-lockscreen", "uflinux-ai-service"}
CARGO_ORIGINS = WORKSPACE_ORIGINS | {"oo7", "key-rack"}
DISTRIBUTION_ORIGINS = ("uflinux", "uflinux-install", "uflinux-oobe", "uflinux-lockscreen", "uflinux-ai-service")
# Origins that exist on some architectures only. The NVIDIA driver is published for
# x86_64 alone because the open kernel modules the kernel repository builds for the
# "nvidia" flavour are x86_64-only, so no other architecture may compile, merge,
# publish or reuse it. Every origin not listed here is built for every architecture.
PACKAGE_ARCHES = {"uflinux-nvidia": {"x86_64"}, "uflinux-rv2-powervr": {"riscv64"}}


def origins_for(arch):
    """Package origins that must be compiled for one architecture."""
    return tuple(name for name in PACKAGE_NAMES if arch in PACKAGE_ARCHES.get(name, ARCHES))


def allowed_packages(arch):
    """Every package name published for one architecture."""
    names = set()
    for origin in origins_for(arch):
        names.update(PACKAGE_NAMES[origin])
    return names


def package_version(origin, distribution_version, ananicy=None):
    if origin == ananicy_sources.PACKAGE:
        if not ananicy:
            raise ValueError(f"{origin} requires a resolved Ananicy source manifest")
        return ananicy_sources.package_version(ananicy)
    if origin in DISTRIBUTION_ORIGINS:
        return distribution_version
    if origin == "uflinux-grub":
        return LOCK["sources"]["grub-q6a"]["version"]
    if origin == "uflinux-settings":
        return LOCK["settings"]["version"]
    if origin == "uflinux-nvidia":
        # The version is the vendor's driver version, which the recipe keeps in
        # _driverver because it uses it in the download URL as well as in pkgver.
        recipe = (PROJECT / "aports" / origin / "APKBUILD").read_text()
        return re.search(r"^_driverver=([0-9.]+)$", recipe, re.M)[1]
    return LOCK[origin]["version"]


def package_revision(origin):
    recipe = (PROJECT / "aports" / origin / "APKBUILD").read_text()
    return re.search(r"^pkgrel=([0-9]+)$", recipe, re.M)[1]


def stage_musl_aport(archive, destination):
    """Supply the recipe's unchanged Alpine files from the pinned aports archive."""
    recipe = (destination / "APKBUILD").read_text()
    checksums = re.search(r'^sha512sums="([^"]+)"', recipe, re.M)[1]
    names = {line.split()[1] for line in checksums.splitlines() if line.strip()}
    missing = {name for name in names if not name.endswith(".tar.gz") and not (destination / name).is_file()}
    with tarfile.open(archive) as source:
        for member in source:
            parts = Path(member.name).parts
            if len(parts) == 4 and parts[1:3] == ("main", "musl") and parts[-1] in missing and member.isfile():
                member.name = parts[-1]
                source.extract(member, destination, filter="data")
                missing.remove(parts[-1])
                if not missing:
                    break
    if missing:
        raise RuntimeError("Pinned Alpine aports is missing musl sources: " + ", ".join(sorted(missing)))


# Custom packages that are published to the signed repository but are not part of
# the live ISO, so they cannot appear in the ISO's SPDX inventory. A device disk
# image installs them from the published repository instead (device_packages).
# The NVIDIA driver is in this set because it is an opt-in install that only
# matters on machines with an NVIDIA GPU, and the ISO boots those machines with
# the in-kernel nouveau driver instead; shipping the vendor blob on the ISO would
# put it on every image to serve a minority of them.
ISO_EXCLUDED_PACKAGES = ({"uflinux-settings-daemon"} | PACKAGE_NAMES["uflinux-nvidia"]
                         | PACKAGE_NAMES["uflinux-rv2-powervr"] | PACKAGE_NAMES["uflinux-ai-local"])


def omit_modloop_firmware(update_kernel):
    """Adjust the image-only helper after its existing compression patch."""
    marker = "# Refuse an image that its selected kernel cannot decompress."
    if update_kernel.count(marker) != 1:
        raise ValueError("Unexpected update-kernel compression section")
    cleanup = r'''# Firmware is supplied by the live root's linux-firmware packages. Preserve
# wireless-regdb, which is a separate package and not in linux-firmware.
if [ -d "$MODLOOP/modules/firmware" ]; then
    find "$MODLOOP/modules/firmware" -mindepth 1 -maxdepth 1 \
        ! -name 'regulatory.db*' -exec rm -rf {} +
fi

'''
    return update_kernel.replace(marker, cleanup + marker, 1)


def check_modloop_firmware_listing(listing):
    """Only the separately packaged wireless regulatory database may remain."""
    prefix = "squashfs-root/modules/firmware/"
    for line in listing.splitlines():
        if prefix not in line:
            continue
        relative = line.split(prefix, 1)[1].split(" -> ", 1)[0]
        if "/" in relative or not relative.startswith("regulatory.db"):
            raise ValueError("Device firmware remains in the modloop: " + relative)


def image_compression(initramfs, modloop):
    with Path(initramfs).open("rb") as stream:
        if stream.read(4) != b"\x28\xb5\x2f\xfd":
            raise ValueError("Initramfs is not a Zstandard frame")
    with Path(modloop).open("rb") as stream:
        header = stream.read(32)
    if len(header) < 32 or header[:4] != b"hsqs":
        raise ValueError("Modloop is not a SquashFS filesystem")
    if struct.unpack_from("<H", header, 20)[0] != 6:
        raise ValueError("Modloop does not use Zstandard compression")
    if struct.unpack_from("<I", header, 12)[0] != LOCK["image"]["modloop_block_bytes"]:
        raise ValueError("Modloop block size differs from the image lock")
    return {"initramfs_compression": "zstd", "modloop_compression": "zstd",
            "modloop_block_bytes": LOCK["image"]["modloop_block_bytes"],
            "initramfs_bytes": Path(initramfs).stat().st_size,
            "modloop_bytes": Path(modloop).stat().st_size}


def package_output(out, arch, package=None):
    out = Path(out).resolve()
    return out / "package-shards" / arch / package if package else out



def run(args, **kwargs):
    print("+", shlex.join(str(a) for a in args), flush=True)
    return subprocess.run([str(a) for a in args], check=True, **kwargs)


def extract_client(repository, arch, destination):
    spec = LOCK["apk-tools"]
    version = f"{spec['version']}-r{spec['revision']}"
    package = repository / arch / f"apk-tools-static-{version}.apk"
    apk3.require(package)
    with tempfile.TemporaryDirectory() as tmp:
        keys = Path(tmp) / "keys"
        keys.mkdir()
        shutil.copyfile(repository / apk3.KEY, keys / apk3.KEY)
        apk = [apk3.binary(), "--keys-dir", keys]
        run([*apk, "verify", package])
        root = Path(tmp) / "root"
        root.mkdir()
        run([*apk, "extract", "--destination", root, package])
        client = root / "sbin/apk.static"
        if client.is_symlink() or not client.is_file() or client.resolve() != client:
            raise ValueError(f"Missing regular static client in {package}")
        shutil.copyfile(client, destination)
        destination.chmod(0o755)


def sha(path, algorithm="sha256"):
    digest = hashlib.new(algorithm)
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def check_asset_size(path, kind, warn=True):
    """Return a release asset's size, naming it if GitHub would reject it."""
    path = Path(path)
    size = path.stat().st_size
    if size >= RELEASE_ASSET_LIMIT:
        raise ValueError(f"{kind} {path.name} is {size} bytes, at or above GitHub "
                         f"Releases' {RELEASE_ASSET_LIMIT}-byte per-file limit")
    if warn and size >= RELEASE_ASSET_WARNING:
        # A workflow command, so the next package update that pushes an ISO over
        # the line shows up as annotation instead of a failed release.
        print(f"::warning title=Release asset size::{path.name} is {size} bytes, "
              f"within {RELEASE_ASSET_LIMIT - size} of the per-file limit")
    return size


def link_or_copy(source, destination):
    destination = Path(destination)
    destination.unlink(missing_ok=True)
    try:
        os.link(source, destination)
    except OSError:
        shutil.copy2(source, destination)


def mounted_paths():
    result = []
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        field = line.split()[4]
        result.append(Path(re.sub(r"\\([0-7]{3})", lambda match: chr(int(match[1], 8)), field)))
    return result


def remove_tree(path):
    """Never traverse a build directory that still contains bind mounts."""
    path = Path(path)
    if path.is_symlink():
        path.unlink()
        return
    if not path.exists():
        return
    resolved = path.resolve()
    if any(mount == resolved or mount.is_relative_to(resolved) for mount in mounted_paths()):
        raise RuntimeError("Refusing to remove a directory with active mounts: " + str(path))
    shutil.rmtree(path)


@contextlib.contextmanager
def temporary_tree(**kwargs):
    path = Path(tempfile.mkdtemp(**kwargs))
    try:
        yield path
    finally:
        remove_tree(path)


def archive_tree(source, destination, epoch, names=None):
    destination.parent.mkdir(parents=True, exist_ok=True)
    command = ["tar", "--sort=name", "--mtime=@" + str(epoch), "--owner=0", "--group=0", "--numeric-owner",
               "-C", str(source), "-cf", "-", "--", *(names or ["."])]
    tar = subprocess.Popen(command, stdout=subprocess.PIPE)
    try:
        with destination.open("wb") as stream:
            subprocess.run(["gzip", "-9n"], stdin=tar.stdout, stdout=stream, check=True)
    finally:
        tar.stdout.close()
    if tar.wait():
        raise RuntimeError("Failed to archive " + str(source))


def download(spec, cache):
    algorithm = "sha512" if "sha512" in spec else "sha256"
    expected = spec[algorithm]
    return download_pinned(spec["url"], expected, algorithm, cache / (expected + ".tar.gz"))


def git_source_archive(spec, prefix, cache):
    """Fetch a locked Git commit and retain the exact archive used by abuild."""
    commit, expected = spec["commit"], spec["sha512"]
    cache.mkdir(parents=True, exist_ok=True)
    destination = cache / (expected + ".tar.gz")
    if not destination.exists():
        with tempfile.TemporaryDirectory(prefix="git-source-", dir=cache) as directory:
            root = Path(directory)
            repository = root / "repo"
            run(["git", "init", "--bare", repository])
            git = ["git", "-C", repository]
            run([*git, "fetch", "--depth=1", "--no-tags", spec["git"], commit])
            resolved = run([*git, "rev-parse", "FETCH_HEAD^{commit}"], capture_output=True, text=True).stdout.strip()
            if resolved != commit:
                raise RuntimeError(f"Git source resolved to {resolved}, expected {commit}")
            archive = root / "source.tar"
            compressed = root / "source.tar.gz"
            with archive.open("wb") as stream:
                run([*git, "-c", "tar.umask=0002", "archive", "--format=tar",
                     "--prefix=" + prefix + "/", commit], stdout=stream)
            with compressed.open("wb") as stream:
                run(["gzip", "-n", "-9", "-c", archive], stdout=stream)
            if sha(compressed, "sha512") != expected:
                raise RuntimeError("Git source archive checksum mismatch: " + spec["git"])
            compressed.replace(destination)
    if sha(destination, "sha512") != expected:
        raise RuntimeError("Corrupt cached Git source: " + str(destination))
    return destination


def retry_wait(exc, attempt):
    """How long to wait before fetching again.

    A server that answers a burst of parallel builders with a rate limit names the
    window it wants, and answering it two seconds later is what cost a release
    cycle: every leg of the matrix fetches its sources at the same moment from the
    same address, so the limit is hit together and clears together. Wait what the
    server asks for, capped at two minutes, and never less than the pause an
    ordinary failure would get.
    """
    delay = 2 ** (attempt + 1)
    headers = getattr(exc, "headers", None)
    asked = headers.get("Retry-After") if headers else None
    if asked and asked.isdigit():
        delay = max(delay, min(int(asked), 120))
    return delay


def download_pinned(url, expected, algorithm, path):
    """Fetch one file into *path*, accepting an already cached copy only if it verifies."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        temporary = path.with_suffix(".partial")
        for attempt in range(4):
            try:
                with urllib.request.urlopen(url, timeout=120) as response, temporary.open("wb") as stream:
                    shutil.copyfileobj(response, stream)
                if sha(temporary, algorithm) != expected:
                    raise RuntimeError("Checksum mismatch: " + url)
                temporary.replace(path)
                break
            except OSError as exc:
                temporary.unlink(missing_ok=True)
                if attempt == 3:
                    raise
                time.sleep(retry_wait(exc, attempt))
    if sha(path, algorithm) != expected:
        raise RuntimeError("Corrupt cached source: " + str(path))
    return path


def gzip_members(data):
    """APK v2 signatures, control, and data are distinct gzip streams."""
    while data:
        decoder = zlib.decompressobj(31)
        raw = decoder.decompress(data)
        if not decoder.eof:
            raise ValueError("Truncated APK gzip member")
        consumed = len(data) - len(decoder.unused_data)
        yield data[:consumed], raw
        data = decoder.unused_data


def gzip_file_members(path):
    """Read APK control streams without loading or expanding the data payload."""
    with Path(path).open("rb") as stream:
        pending = stream.read(65536)
        while pending:
            decoder = zlib.decompressobj(31)
            compressed, raw = bytearray(), bytearray()
            while not decoder.eof:
                chunk = pending or stream.read(65536)
                if not chunk:
                    raise ValueError("Truncated APK gzip member")
                raw.extend(decoder.decompress(chunk))
                used = len(chunk) - len(decoder.unused_data)
                compressed.extend(chunk[:used])
                pending = decoder.unused_data
            yield bytes(compressed), bytes(raw)
            if not pending:
                pending = stream.read(65536)


def promote_apk(path, cache):
    """Recover APKv2 cache names from the first eight hex digits of the control SHA-1."""
    with path.open("rb") as stream:
        if stream.read(4) in (b"ADB.", b"ADBd", b"ADBc"):
            # APKv3 packages use their own index and remain in the image input archive.
            return
    for compressed, raw in gzip_file_members(path):
        with tarfile.open(fileobj=io.BytesIO(raw)) as archive:
            if ".PKGINFO" not in archive.getnames():
                continue
        suffix = hashlib.sha1(compressed).hexdigest()[:8]
        name = re.sub(r"\.[0-9a-f]{8}$", "", path.stem) + "." + suffix + ".apk"
        target = cache / name
        if not target.exists():
            link_or_copy(path, target)
        return
    raise ValueError("No APK control stream: " + str(path))


def split_apk(path):
    members = list(gzip_members(Path(path).read_bytes()))
    control = None
    for index, (_, raw) in enumerate(members):
        with tarfile.open(fileobj=io.BytesIO(raw)) as archive:
            names = archive.getnames()
        if ".PKGINFO" in names:
            control = index
            break
        if not names or any(not name.startswith(".SIGN.") for name in names):
            raise ValueError("Unexpected APK member before control archive")
    if control is None or control + 2 != len(members):
        raise ValueError("Expected APK v2 signature/control/data streams")
    return members[control][0], members[control + 1][0]


def unsigned_digest(path):
    with Path(path).open("rb") as stream:
        if stream.read(3) == b"ADB":
            # ADB identity covers metadata and payload digests, independently of ECDSA randomness.
            return apk3.metadata(path)["hashes"]
    control, data = split_apk(path)
    return hashlib.sha256(gzip.decompress(control) + gzip.decompress(data)).hexdigest()


def signature_names(path):
    """The .SIGN.<stream>.<key> names carried by an APK, in file order."""
    names = []
    for _, raw in gzip_members(Path(path).read_bytes()):
        with tarfile.open(fileobj=io.BytesIO(raw)) as archive:
            names.extend(name for name in archive.getnames() if name.startswith(".SIGN."))
    return names


def repository_url(value):
    if not value:
        value = LOCK["apps"]["url"]
    parsed = urllib.parse.urlsplit(value)
    if parsed.scheme != "https" or not parsed.netloc or parsed.username is not None or parsed.password is not None or parsed.query or parsed.fragment:
        raise ValueError("APK_REPOSITORY_URL must be an HTTPS directory URL")
    if any(c.isspace() for c in value) or any(c in value for c in "'\"\\`$"):
        raise ValueError("Unsafe repository URL")
    return value.rstrip("/")


class Builder:
    def __init__(self, args):
        self.args = args
        self.root = Path(args.workdir).resolve() / args.arch / "root"
        self.cache = Path(args.cache).resolve()
        self.out = package_output(args.outdir, args.arch, getattr(args, "package", None))
        self.packages_dir = self.out / "packages" / args.arch
        bundle = getattr(args, "ananicy_inputs", None) or os.environ.get("UFLINUX_ANANICY_INPUTS")
        self.ananicy_inputs = Path(bundle).resolve() if bundle else None
        self.ananicy = ananicy_sources.read_bundle(self.ananicy_inputs) if self.ananicy_inputs else None
        self.epoch = str(os.environ.get("SOURCE_DATE_EPOCH", LOCK["source_date_epoch"]))
        self.url = repository_url(args.repository_url)
        self.mounts = []
        self.env = {"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "TERM": "dumb",
                    "SOURCE_DATE_EPOCH": self.epoch, "TZ": "UTC", "LC_ALL": "C.UTF-8",
                    "UFLINUX_REPOSITORY_URL": self.url, "UFLINUX_APK_CACHE": "/cache/image-apk",
                    "sigtype": SIGN_STREAM, "ARCH": args.arch}
        github_repository = os.environ.get("GITHUB_REPOSITORY", "")
        if re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", github_repository):
            self.env["UFLINUX_PROJECT_URL"] = "https://github.com/" + github_repository

    def chroot(self, *command, **kwargs):
        env = dict(self.env, **kwargs.pop("extra_env", {}))
        return run(["chroot", self.root, "/usr/bin/env", "-i", *[f"{k}={v}" for k, v in env.items()], *command], **kwargs)

    def put(self, name, content, mode=0o644):
        path = self.root / name.lstrip("/")
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
        path.chmod(mode)
        return path

    def put_apps_keys(self):
        """Trust every key a package from the apps repository can be signed by."""
        for name, bundled in APPS_TRUSTED_KEYS:
            if (self.root / name).exists() and (self.root / name).read_bytes() != bundled.read_bytes():
                name = "etc/apk/keys/uflinux-production.pub"
            self.put(name, bundled.read_text())

    def stage_apps_index(self):
        """Filter signed metadata so live OS packages cannot supersede the image inputs."""
        self.put_apps_keys()
        arch = self.args.arch
        source = repository_url(None)
        index = self.root / "unified.adb"
        snapshot = self.out / "app-snapshot" / arch
        if snapshot.is_dir():
            shutil.copyfile(snapshot / "Packages.adb", index)
            target = self.root / "image-apps"
            target.mkdir(exist_ok=True)
            for package in snapshot.glob("*.apk"):
                link_or_copy(package, target / package.name)
            spec = "image-apps/${name}-${version}.apk"
        else:
            if os.environ.get("GITHUB_ACTIONS") == "true" or "RETAIN_REBUILD_INPUTS" in os.environ:
                raise RuntimeError("Missing pinned application snapshot")
            with urllib.request.urlopen(f"{source}/{arch}/Packages.adb", timeout=60) as response:
                index.write_bytes(response.read(8 * 1024**2))
            spec = source + "/" + arch + "/${hash}/${name}-${version}.apk"
        trusted = self.root / "index-trust"
        trusted.mkdir(exist_ok=True)
        shutil.copyfile(APPS_BUNDLED_KEY, trusted / APPS_KEY)
        self.chroot("apk", "--keys-dir", "/index-trust", "verify", "/unified.adb")
        data = json.loads(self.chroot("apk", "adbdump", "--format", "json", "/unified.adb",
                                      stdout=subprocess.PIPE).stdout)
        files = [p["name"] + "-" + p["version"] + ".apk" for p in data["packages"]
                 if p.get("origin", p["name"]) in APP_ORIGINS]
        if not files:
            raise RuntimeError("Missing desktop applications in unified index")
        # This temporary key signs only the build's filtered index.
        with tempfile.TemporaryDirectory(dir=self.root) as temp:
            private = Path(temp) / "image-apps"
            run(["openssl", "ecparam", "-name", "secp384r1", "-genkey", "-noout", "-out", private])
            run(["openssl", "pkey", "-in", private, "-pubout", "-out",
                 self.root / "etc/apk/keys/image-apps.pub"])
            self.chroot("apk", "mkndx", "--compression", "zstd:9", "--index", "/unified.adb", "--filter-spec",
                        "${name}-${version}.apk", "--pkgname-spec",
                        spec,
                        "--sign-key", "/" + str(private.relative_to(self.root)),
                        "-o", "/image-apps.adb", *files)
        self.chroot("apk", "verify", "/image-apps.adb")

    def bind(self, source, destination):
        path = self.root / destination.lstrip("/")
        if Path(source).is_dir():
            path.mkdir(parents=True, exist_ok=True)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch(exist_ok=True)
        run(["mount", "--bind", source, path])
        self.mounts.append(path)

    def bootstrap(self):
        fingerprint = hashlib.sha256(json.dumps(LOCK, sort_keys=True).encode()).hexdigest()
        marker = self.root / ".uflinux-bootstrap"
        if marker.exists() and marker.read_text() != fingerprint:
            raise RuntimeError("Build inputs changed: use a new --workdir")
        if not marker.exists():
            if self.root.exists() and any(self.root.iterdir()):
                raise RuntimeError("Incomplete rootfs: remove only this build's workdir and retry")
            archive = download(LOCK["rootfs"][self.args.arch], self.cache / "downloads")
            self.root.mkdir(parents=True, exist_ok=True)
            run(["tar", "--numeric-owner", "-xpf", archive, "-C", self.root])
            marker.write_text(fingerprint)
        resolv = self.root / "etc/resolv.conf"
        resolv.unlink(missing_ok=True)
        resolv.write_bytes(Path("/etc/resolv.conf").read_bytes())
        self.put("etc/apk/repositories", "\n".join(f"{LOCK['alpine']['mirror']}/{LOCK['alpine']['branch']}/{repo}" for repo in ("main", "community")) + "\n")
        shutil.copy2(apk3.binary(self.args.arch), self.root / "sbin/apk")
        # Executing apk is also a check of the kernel's binfmt registration.
        self.chroot("apk", "--print-arch")
        for name in PROJECT_DIRS:
            destination = self.root / "project" / name
            if destination.exists():
                shutil.rmtree(destination)
            shutil.copytree(PROJECT / name, destination, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
        (self.root / "project/LICENSE").write_bytes((PROJECT / "LICENSE").read_bytes())
        self.put("project/repository-url", self.url + "\n")

    @contextlib.contextmanager
    def mounted(self):
        try:
            self.bind("/dev", "dev")
            # Do not propagate nested device binds into the host's /dev or other
            # build roots when the runner uses shared mount propagation.
            run(["mount", "--make-private", self.root / "dev"])
            # Container runtimes may bind these nodes individually over placeholders.
            for device in ("null", "zero", "full", "random", "urandom", "tty"):
                self.bind("/dev/" + device, "dev/" + device)
            self.bind("/dev/pts", "dev/pts")
            # Package installation can reset directory modes. Never share the
            # runner's POSIX shared memory with a build or verification root.
            shm = self.root / "dev/shm"
            shm.mkdir(exist_ok=True)
            run(["mount", "-t", "tmpfs", "-o", "nosuid,nodev,mode=1777", "tmpfs", shm])
            self.mounts.append(shm)
            # Builds do not need access to the host's sysfs/device topology.
            (self.root / "proc").mkdir(exist_ok=True)
            run(["mount", "-t", "proc", "proc", self.root / "proc"])
            self.mounts.append(self.root / "proc")
            for name in ("apk", "cargo", "target", "image-apk"):
                host = self.cache / self.args.arch / name
                host.mkdir(parents=True, exist_ok=True)
                self.bind(host, "cache/" + name)
            cache_link = self.root / "etc/apk/cache"
            if not cache_link.exists() and not cache_link.is_symlink():
                cache_link.symlink_to("/cache/apk")
            yield
        finally:
            for path in reversed(self.mounts):
                result = subprocess.run(["umount", str(path)], check=False)
                if result.returncode:
                    subprocess.run(["umount", "--lazy", str(path)], check=False)
            self.mounts.clear()

    def tools(self, *packages):
        self.chroot("apk", "add", "--no-progress", "abuild", "alpine-conf", "alpine-keys", "openssl", "tar", "gzip", "python3", *packages)

    def signing_key(self, release=False, owner=0):
        directory = self.root / "var/lib/uflinux/keys"
        directory.mkdir(parents=True, exist_ok=True, mode=0o700)
        private = directory / SIGNING_KEY
        public = directory / (SIGNING_KEY + ".pub")
        if release:
            raw = os.environ.get("APK_SIGNING_PRIVATE_KEY", "")
            expected = os.environ.get("APK_SIGNING_PUBLIC_KEY", "").replace("\r\n", "\n").strip()
            if not raw or not expected:
                raise RuntimeError("Release signing requires APK_SIGNING_PRIVATE_KEY and APK_SIGNING_PUBLIC_KEY PEM secrets")
            # Never overwrite a compilation key's inode: an unprivileged child
            # could still hold an open descriptor to that old development key.
            os.chown(directory, 0, 0)
            directory.chmod(0o700)
            private.unlink(missing_ok=True)
            fd = os.open(private, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "w") as stream:
                stream.write(raw.strip() + "\n")
            actual = self.chroot("openssl", "pkey", "-in", SIGNING_PRIVATE, "-pubout", stdout=subprocess.PIPE).stdout.decode().strip()
            if actual != expected:
                raise RuntimeError("Release public and private signing keys do not match")
            if os.environ.get("GITHUB_REF", "").startswith("refs/tags/") and actual != APPS_BUNDLED_KEY.read_text().strip():
                raise RuntimeError("Unexpected release key")
            described = self.chroot("openssl", "pkey", "-in", SIGNING_PRIVATE,
                                    "-text_pub", "-noout", stdout=subprocess.PIPE).stdout.decode()
            if "ASN1 OID: secp384r1" not in described:
                raise RuntimeError("The release signing key is not an EC P-384 key")
            public.write_text(expected + "\n")
        elif not private.exists():
            self.chroot("openssl", "genpkey", "-algorithm", "EC",
                        "-pkeyopt", "ec_paramgen_curve:P-384", "-out", SIGNING_PRIVATE)
            result = self.chroot("openssl", "pkey", "-in", SIGNING_PRIVATE, "-pubout", stdout=subprocess.PIPE)
            public.write_bytes(result.stdout)
        for path in (directory, private, public):
            os.chown(path, owner, owner)
        private.chmod(0o600)
        public.chmod(0o644)
        shutil.copy2(public, self.root / TRUSTED_KEY)
        self.env.update(PACKAGER_PRIVKEY=SIGNING_PRIVATE, PACKAGER_PUBKEY=SIGNING_PUBLIC)
        return public

    def build_origin(self, origin, env):
        # QEMU user emulation cannot elevate through a target setuid binary.
        # Resolve dependencies as root, but run every compilation/check/package
        # hook unprivileged. Plain abuild still checks that dependencies exist.
        directory = f"cd /project/aports/{origin} && "
        if origin == "musl":
            env = dict(env, SOURCE_DATE_EPOCH=str(LOCK["musl"]["source_date_epoch"]))
        if (origin in CLANG_APORTS and self.args.arch in PROFILE_ARCHES
                and env.get("UFLINUX_COMPOSITOR_BOOTSTRAP") != "1"):
            env = dict(env, UFLINUX_APORT_PROFILES=f"/home/builder/aport-profiles/{origin}")
        dependency_env = dict(env, SUDO_APK="apk", REPODEST="/home/builder/packages")
        self.chroot("sh", "-ec", directory + "abuild -F deps", extra_env=dependency_env)
        try:
            if origin == "musl" and self.args.arch in PROFILE_ARCHES:
                self.chroot("su", "-s", "/bin/sh", "builder", "-c",
                            directory + "abuild validate clean unpack prepare build", extra_env=env)
                build = self.root / "project/aports/musl/src" / ("musl-" + LOCK["musl"]["upstream_version"])
                profile = self.root / "tmp/musl-bolt-profile"
                remove_tree(profile)
                replay = getattr(self.args, "musl_bolt_profiles", None)
                if not replay and not getattr(self.args, "refresh_musl_bolt_profile", False):
                    pinned = PROJECT / "profiles/musl-bolt" / (self.args.arch + ".tar.gz")
                    if pinned.is_file():
                        replay = pinned
                if replay:
                    profile.mkdir()
                    with tarfile.open(replay, "r:gz") as archive:
                        archive.extractall(profile, filter="data")
                run([sys.executable, PROJECT / "scripts/musl-bolt.py", self.args.arch,
                     build, profile, *(["--replay"] if replay else [])])
                relative = "/" + build.relative_to(self.root).as_posix()
                self.chroot("su", "-s", "/bin/sh", "builder", "-c",
                            directory + f"{relative}/lib/libc.bolt.so {relative}/allocator-test && abuild rootpkg",
                            extra_env=env)
            else:
                # QEMU user 10.2 treats SO_PEERGROUPS as one integer. With
                # both builder and abuild in the group list, zbus gets ERANGE
                # while opening oo7's test socket pairs. Dependency handling
                # is already outside the unprivileged build.
                single_group = origin == "oo7" and self.args.arch != platform.machine()
                if single_group:
                    self.chroot("delgroup", "builder", "abuild")
                try:
                    self.chroot("su", "-s", "/bin/sh", "builder", "-c",
                                directory + "abuild", extra_env=env)
                finally:
                    if single_group:
                        self.chroot("addgroup", "builder", "abuild")
        finally:
            self.chroot("sh", "-ec", directory + "abuild -F undeps", extra_env=dependency_env)

    def stage_compile_kernels(self):
        """Make the kernel flavour a driver recipe depends on installable.

        The compile chroot only knows the Alpine suites, so a recipe that pins a
        kernel package cannot resolve its dependencies: abuild runs `abuild -F
        deps` before anything is built, and the kernel repository is otherwise
        wired in only when an image or a device rootfs is assembled. Stage the
        flavour the driver is pinned to, exactly as the image stage does, and
        list it as a repository, so dependency resolution sees the same packages
        the installed system will.
        """
        arch = self.args.arch
        if "nvidia" not in kernels()["packages"].get(arch, {}):
            raise RuntimeError(f"The kernel release has no {arch}/nvidia flavour to build against")
        directory = self.root / "compile-kernels" / arch
        if directory.exists():
            shutil.rmtree(directory)
        stage_kernels(self, arch, directory, {"nvidia"})
        repositories = self.root / "etc/apk/repositories"
        # apk reads an index file named as a repository directly, so the line is
        # enough on its own; the image stage passes the same path to mkimage.
        repositories.write_text(repositories.read_text() + kernel_index("/compile-kernels", arch) + "\n")

    def build_origins(self, selected, env):
        try:
            for origin in selected:
                self.build_origin(origin, env)
        finally:
            # abuild writes the shared caches as uid 1000 with mode 640, so the host
            # runner cannot read them back when Actions saves or copies the cache.
            self.chroot("sh", "-ec", "chmod -R a+rX /cache/cargo /cache/target")

    def build_clang_aport_bolt(self):
        spec = LOCK["sources"]["llvm-bolt"]
        archive = download(spec, self.cache / "downloads")
        staged = "/var/cache/distfiles/" + Path(spec["url"]).name
        shutil.copyfile(archive, self.root / staged.lstrip("/"))
        work = "/home/builder/aport-bolt"
        self.chroot("install", "-d", "-o", "builder", "-g", "builder", work)
        self.chroot("su", "-s", "/bin/sh", "builder", "-c",
                    f"tar -xf {staged} -C {work} && "
                    f"sh /project/settings/scripts/build-bolt.sh {work}",
                    extra_env={"JOBS": str(ARCHES[self.args.arch]["jobs"])})
        return work + "/pgo-tools/bin"

    def package(self):
        self.tools("git", "shadow", "sudo", "alpine-sdk")
        self.chroot("sh", "-ec", "id builder >/dev/null 2>&1 || adduser -D -u 1000 builder; addgroup builder abuild")
        self.signing_key(owner=1000)
        source = self.root / "project/aports"
        # Only stage the Alpine port for builds that include musl.
        selected = ((self.args.package,) if getattr(self.args, "package", None)
                    else origins_for(self.args.arch))
        if "musl" in selected:
            archive = download(LOCK["sources"]["aports"], self.cache / "downloads")
            stage_musl_aport(archive, source / "musl")
        for path in (source, *source.rglob("*")):
            os.chown(path, 1000, 1000)
        # Restored Actions caches belong to the host runner, not uid 1000 here.
        self.chroot("chown", "-R", "builder:builder", "/cache/cargo", "/cache/target")
        self.chroot("install", "-d", "-o", "builder", "-g", "builder", "/home/builder/packages", "/home/builder/.abuild")
        self.put("home/builder/.abuild/abuild.conf", 'PACKAGER="UFLinux contributors <noreply@example.invalid>"\nPACKAGER_PRIVKEY="' + SIGNING_PRIVATE + '"\nPACKAGER_PUBKEY="' + SIGNING_PUBLIC + '"\n')
        for name in DISTRIBUTION_ORIGINS:
            apkbuild = source / name / "APKBUILD"
            apkbuild.write_text(re.sub(r"^pkgver=.*$", "pkgver=" + self.args.version, apkbuild.read_text(), flags=re.M))
        if ananicy_sources.PACKAGE in selected:
            ananicy_sources.stage_recipe(source / ananicy_sources.PACKAGE, self.ananicy_inputs, self.ananicy,
                                        self.cache / "downloads")
        for origin, sources in (("oo7", ("oo7", "oo7-item-index", "oo7-delete-one-item")),
                                ("key-rack", ("key-rack",))):
            if origin in selected:
                for name in sources:
                    spec = LOCK["sources"][name]
                    shutil.copy2(download(spec, self.cache / "downloads"),
                                 self.root / "var/cache/distfiles" / spec["filename"])
        # Only fetch the selected origin's sources in a package shard.
        for origin in ("connman", "uflinux-compositor", "gpu-screen-recorder", "uflinux-ai-local"):
            if origin in selected or (origin == "uflinux-compositor" and getattr(self.args, "settings_pgo", False)):
                archive = download(LOCK["sources"][origin], self.cache / "downloads")
                if origin == "uflinux-compositor":
                    shutil.copy2(archive, self.root / "var/cache/distfiles" / f"mutter-{LOCK[origin]['version']}.tar.xz")
                    continue
                suffix = "tar.xz" if origin == "connman" else "tar.gz"
                shutil.copy2(archive, self.root / "var/cache/distfiles" / f"{origin}-{LOCK[origin]['version']}.{suffix}")
        if "uflinux-rv2-powervr" in selected:
            for name in LOCK["uflinux-rv2-powervr"]["sources"]:
                spec = LOCK["sources"][name]
                archive = download(spec, self.cache / "downloads")
                filename = spec.get("filename", Path(spec["url"]).name)
                shutil.copy2(archive, self.root / "var/cache/distfiles" / filename)
        if "uflinux-grub" in selected:
            grub = LOCK["sources"]["grub-q6a"]
            shutil.copy2(download(grub, self.cache / "downloads"),
                         self.root / "var/cache/distfiles" / Path(grub["url"]).name)
        if "musl" in selected:
            archive = download(LOCK["sources"]["musl"], self.cache / "downloads")
            shutil.copy2(archive, self.root / "var/cache/distfiles" /
                         f"musl-{LOCK['musl']['upstream_version']}.tar.gz")
            mimalloc = "mimalloc-" + LOCK["musl"]["mimalloc_version"]
            archive = git_source_archive(LOCK["sources"]["mimalloc"], mimalloc, self.cache / "downloads")
            shutil.copy2(archive, source / "musl" / (mimalloc + ".tar.gz"))
            if self.args.arch in {"x86_64", "aarch64"}:
                archive = download(LOCK["sources"]["glibc-string"], self.cache / "downloads")
                shutil.copy2(archive, self.root / "var/cache/distfiles" /
                             f"glibc-string-{LOCK['musl']['glibc_string_version']}.tar.gz")
        if "uflinux" in selected:
            for family in ("UbuntuSans", "UbuntuSansMono"):
                for suffix in ("", "-Italic", "-License"):
                    spec = LOCK["sources"][family + suffix]
                    font = download(spec, self.cache / "downloads")
                    shutil.copy2(font, self.root / "var/cache/distfiles" / spec["filename"])
            for name in ("greetd-boot", "plymouth-boot"):
                spec = LOCK["sources"][name]
                shutil.copy2(download(spec, self.cache / "downloads"),
                             self.root / "var/cache/distfiles" / Path(spec["url"]).name)
            artwork = download(LOCK["sources"]["gnome-backgrounds"], self.cache / "downloads")
            shutil.copy2(artwork, self.root / "var/cache/distfiles/gnome-backgrounds-3.38.0.tar.xz")
        if "simp1e-cursors" in selected:
            # The recipe has two archives, so the generic naming rule above does
            # not apply and both distfiles names are written out literally.
            for origin, target in (("simp1e-cursors", "simp1e-cursors-f8f8f3c09dd0aa31cc9bc5499c683aad025984be.tar.gz"),
                                   ("cursor-generator", "cursor-generator-dd4a730c4a45c73c580220658bd1f21f141f8a55.tar.gz")):
                archive = download(LOCK["sources"][origin], self.cache / "downloads")
                shutil.copy2(archive, self.root / "var/cache/distfiles" / target)
        workspace = WORKSPACE_ORIGINS.intersection(selected)
        if workspace:
            import importlib.util
            spec = importlib.util.spec_from_file_location("settings_source", PROJECT / "scripts/settings-source.py")
            source_builder = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(source_builder)
            settings_version, settings_source = source_builder.bundle()
            if settings_version != LOCK["settings"]["version"]:
                raise RuntimeError("Settings version differs from the package version")
            settings_digest = hashlib.sha512(settings_source).hexdigest()
            for origin in sorted(workspace):
                recipe = source / origin / "APKBUILD"
                checksums = f"{settings_digest}  uflinux-settings-{settings_version}.tar\n"
                if origin == "uflinux-settings" and getattr(self.args, "settings_pgo", False):
                    llvm_spec = LOCK["sources"]["llvm-bolt"]
                    llvm_name, llvm_digest = Path(llvm_spec["url"]).name, llvm_spec["sha512"]
                    llvm_archive = download_pinned(llvm_spec["url"], llvm_digest, "sha512",
                                                   self.cache / "downloads" / llvm_name)
                    shutil.copy2(llvm_archive, self.root / "var/cache/distfiles" / llvm_name)
                    shutil.copy2(llvm_archive, recipe.parent / llvm_name)
                    checksums += f"{llvm_digest}  {llvm_name}\n"
                # Preserve the installer recipe's checked-in CLI and catalog digests.
                recipe.write_text(recipe.read_text().replace('sha512sums="', f'sha512sums="\n{checksums}', 1))
                (recipe.parent / f"uflinux-settings-{settings_version}.tar").write_bytes(settings_source)
            (self.root / "var/cache/distfiles" / f"uflinux-settings-{settings_version}.tar").write_bytes(settings_source)
            (self.cache / "downloads" / (settings_digest + ".tar")).write_bytes(settings_source)
        env = {"CARGO_HOME": "/cache/cargo", "CARGO_TARGET_DIR": "/cache/target",
               "REPODEST": "/home/builder/packages",
               # Emulated architectures pay a large per-CRU cost under QEMU, so the
               # fan-out is configured per architecture rather than globally.
               "CARGO_BUILD_JOBS": os.environ.get(
                   "CARGO_BUILD_JOBS", str(ARCHES[self.args.arch]["jobs"]))}
        if getattr(self.args, "settings_pgo", False):
            # Shards build independently, before the distribution repository exists.
            # This private training host never enters the Settings shard.
            self.build_origin("uflinux-compositor", dict(env, UFLINUX_COMPOSITOR_BOOTSTRAP="1"))
            self.chroot("sh", "-ec", "apk add /home/builder/packages/aports/*/uflinux-compositor-[0-9]*.apk")
            env["UFLINUX_SETTINGS_PGO"] = "1"
            profiles = "/cache/target/settings-training"
            profile_dir = self.cache / self.args.arch / "target/settings-training"
            if profile_dir.exists():
                remove_tree(profile_dir)
            self.chroot("install", "-d", "-o", "builder", "-g", "builder", profiles)
            if self.args.settings_pgo_profiles:
                with tarfile.open(self.args.settings_pgo_profiles, "r:gz") as archive:
                    archive.extractall(profile_dir, filter="data")
                self.chroot("chown", "-R", "builder:builder", profiles)
                env["UFLINUX_SETTINGS_PGO_REPLAY"] = "1"
        if "uflinux-nvidia" in selected:
            self.stage_compile_kernels()
        clang_origins = CLANG_APORTS.intersection(selected) if self.args.arch in PROFILE_ARCHES else set()
        if clang_origins:
            clang_profile_dir = self.root / "home/builder/aport-profiles"
            remove_tree(clang_profile_dir)
            clang_profile_dir.mkdir()
            replay = getattr(self.args, "clang_aport_profiles", None)
            if replay:
                with tarfile.open(replay, "r:gz") as archive:
                    archive.extractall(clang_profile_dir, filter="data")
                if {path.name for path in clang_profile_dir.iterdir()} != clang_origins:
                    raise ValueError("Clang profiles do not match the selected aports")
                env["UFLINUX_APORT_PROFILE_REPLAY"] = "1"
            self.chroot("chown", "-R", "builder:builder", "/home/builder/aport-profiles")
        if clang_origins:
            self.chroot("apk", "add", "--no-progress", "--virtual", ".uflinux-aport-bolt",
                        "clang23", "cmake", "samurai", "llvm23-dev", "llvm23-static",
                        "llvm23-gtest", "zlib-dev", "zstd-dev", "libxml2-dev")
            try:
                env["UFLINUX_APORT_BOLT_DIR"] = self.build_clang_aport_bolt()
                self.build_origins(selected, env)
            finally:
                self.chroot("apk", "del", "--no-progress", ".uflinux-aport-bolt")
        else:
            self.build_origins(selected, env)
        from sbom import apk_metadata
        versions = {}
        for origin in selected:
            version = package_version(origin, self.args.version, self.ananicy)
            recipe = (source / origin / "APKBUILD").read_text()
            revision = re.search(r"^pkgrel=([0-9]+)$", recipe, re.M).group(1)
            versions[origin] = version + "-r" + revision
        if self.packages_dir.exists():
            shutil.rmtree(self.packages_dir)
        self.packages_dir.mkdir(parents=True, exist_ok=True)
        for package in (self.root / "home/builder/packages").rglob("*.apk"):
            info = apk_metadata(package)
            if versions.get(info.get("origin")) == info["pkgver"]:
                self.chroot("apk", "verify", "/" + str(package.relative_to(self.root)))
                apk3.pack(package, self.packages_dir / package.name,
                          self.root / SIGNING_PRIVATE.lstrip("/"), root=self.root)
        (self.out / "metadata" / self.args.arch / "reproducibility.json").unlink(missing_ok=True)
        shutil.copy2(self.root / TRUSTED_KEY, self.packages_dir / BUILD_KEY)
        self.manifest("compile")
        dependency_record = self.cache / self.args.arch / "target/uflinux-build-packages.txt"
        if dependency_record.exists():
            shutil.copy2(dependency_record, self.out / "metadata" / self.args.arch / "cargo-build-packages.txt")
        # Profiling inputs are still needed locally for the clean rebuild.
        retain = os.environ.get("RETAIN_REBUILD_INPUTS", "true") == "true"
        inputs = self.out / "inputs" / self.args.arch
        inputs.mkdir(parents=True, exist_ok=True)
        if retain:
            archive_tree(self.cache / self.args.arch / "apk", inputs / "build-apks.tar.gz", self.epoch)
            archive_tree(self.cache / "downloads", inputs / "sources.tar.gz", self.epoch)
        training_archive = inputs / "settings-pgo-profiles.tar.gz"
        musl_archive = inputs / "musl-bolt-profiles.tar.gz"
        clang_archive = inputs / CLANG_APORT_PROFILES
        for archive in (training_archive, musl_archive, clang_archive):
            archive.unlink(missing_ok=True)
        if getattr(self.args, "settings_pgo", False):
            archive_tree(profile_dir, training_archive, self.epoch)
        if "musl" in selected and self.args.arch in PROFILE_ARCHES:
            archive_tree(self.root / "tmp/musl-bolt-profile", musl_archive, self.epoch)
        if clang_origins:
            archive_tree(clang_profile_dir, clang_archive, self.epoch)
        cargo = self.cache / self.args.arch / "cargo"
        names = [str(p.relative_to(cargo)) for p in (cargo / "registry/cache", cargo / "registry/index", cargo / "git/db") if p.exists()]
        if retain and names:
            archive_tree(cargo, inputs / "cargo-sources.tar.gz", self.epoch, names)

    def sign(self):
        if not list(self.packages_dir.glob("*.apk")):
            raise RuntimeError("No package artifacts; run the packages stage first")
        self.built_ananicy_sources()
        self.tools()
        incoming = self.root / "incoming"
        incoming.mkdir(exist_ok=True)
        key_manifest = self.packages_dir / "build-keys.json"
        keys = json.loads(key_manifest.read_text()) if key_manifest.exists() else None
        if keys is not None and set(keys) != {p.name for p in self.packages_dir.glob("*.apk")}:
            raise ValueError("Build keys do not cover the complete package set")
        # Only the key belonging to this shard may validate its package.
        (incoming / BUILD_KEY).unlink(missing_ok=True)
        shutil.copy2(self.packages_dir / BUILD_KEY, incoming / (SIGNING_KEY + ".pub"))
        public = self.signing_key(release=self.args.release)
        repo = self.root / "repo" / self.args.arch
        if repo.exists():
            shutil.rmtree(repo)
        repo.mkdir(parents=True, exist_ok=True)
        for package in sorted(self.packages_dir.glob("*.apk")):
            if keys is not None:
                (incoming / (SIGNING_KEY + ".pub")).write_text(keys[package.name])
            self.resign(package, repo, "/incoming")
        self.index(repo)
        final = self.out / "repository" / self.args.arch
        if final.exists():
            shutil.rmtree(final)
        shutil.copytree(repo, final)
        shutil.copy2(public, self.out / "repository" / (SIGNING_KEY + ".pub"))
        self.manifest("sign")

    def resign(self, package, repo, key_dir):
        copied = self.root / "incoming/package.apk"
        shutil.copy2(package, copied)
        self.chroot("apk", "--keys-dir", key_dir, "verify", "/incoming/package.apk")
        apk3.require(copied)
        target = "/" + (repo / package.name).relative_to(self.root).as_posix()
        copied.replace(repo / package.name)
        self.chroot("apk", "adbsign", "--allow-untrusted", "--reset-signatures",
                    "--compression", "zstd:9", "--sign-key", SIGNING_PRIVATE, target)
        self.chroot("apk", "verify", target)

    def index(self, repo):
        relative = "/" + str(repo.relative_to(self.root))
        self.chroot("apk", "mkndx", "--compression", "zstd:9", "--sign-key", SIGNING_PRIVATE,
                    "--output", relative + "/Packages.adb",
                    *[relative + "/" + p.name for p in sorted(repo.glob("*.apk"))])
        self.chroot("apk", "verify", relative + "/Packages.adb")

    def build_q6a_grub(self):
        archive = download(LOCK["sources"]["grub-q6a"], self.cache / "downloads")
        source = self.root / "opt/uflinux/grub-2.14"
        if source.exists():
            remove_tree(source)
        source.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive) as tar:
            tar.extractall(source.parent, filter="data")
        self.chroot("apk", "add", "--virtual", ".uflinux-q6a-build", "build-base", "bison", "flex", "python3", "gawk",
                    "bsd-compat-headers", "linux-headers", "patch", "gettext-dev", "xz-dev")
        self.chroot("patch", "--batch", "--fuzz=0", "-p1", "-d", "/opt/uflinux/grub-2.14",
                    "-i", "/project/patches/grub-q6a-efi-fixup.patch")
        self.chroot("patch", "--batch", "--fuzz=0", "-p1", "-d", "/opt/uflinux/grub-2.14",
                    "-i", "/project/aports/uflinux-grub/uflinux-menu.patch")
        build = (self.root / "opt/uflinux/grub-q6a")
        if build.exists():
            remove_tree(build)
        build.mkdir()
        self.chroot("sh", "-ec",
                    "cd /opt/uflinux/grub-q6a; ../grub-2.14/configure "
                    "--with-platform=efi --disable-werror --disable-nls "
                    "--disable-grub-mkfont --disable-efiemu; make -j2")
        self.chroot("apk", "del", ".uflinux-q6a-build")

    def stage_memtest(self):
        """Stage the memory tester a menu chainloads, for the media that offers it.

        The payload is named after the locked version without its dot and after
        the architecture, which upstream spells like the Alpine one since 9.10
        renamed `arm64`, so a release bump changes nothing but the source lock.
        """
        arch = self.args.arch
        if arch not in {"x86_64", "aarch64"}:
            return
        source = LOCK["sources"]["memtest86plus"]
        member = "mt86p_" + source["version"].replace(".", "") + "_" + arch
        archive = download(source, self.cache / "downloads")
        with zipfile.ZipFile(archive) as payload:
            if member not in payload.namelist():
                raise RuntimeError("The Memtest86+ archive has no " + member)
            target = self.root / "opt/uflinux/memtest86plus"
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(payload.read(member))

    def image(self):
        arch = self.args.arch
        platforms = {"x86_64": ("grub-bios", "grub-efi"), "ppc64le": ("grub-ieee1275",)}
        self.tools("xorriso", "cpio", "mtools", "squashfs-tools", "zstd", "util-linux", "grub",
                   *platforms.get(arch, ("grub-efi",)))
        self.stage_memtest()
        for name, digest in LOCK["image"]["patches"].items():
            if hashlib.sha512((PROJECT / "patches" / name).read_bytes()).hexdigest() != digest:
                raise RuntimeError("Image compression patch differs from the source lock: " + name)
        # Keep Alpine's installed helper intact; use a patched image-only copy.
        image_tools = self.root / "opt/uflinux/bin"
        image_tools.mkdir(parents=True, exist_ok=True)
        shutil.copy2(self.root / "usr/sbin/update-kernel", image_tools / "update-kernel")
        self.chroot("patch", "--batch", "--fuzz=0", "-d", "/opt/uflinux/bin", "-p1",
                    "-i", "/project/patches/update-kernel-zstd.patch")
        update_kernel = image_tools / "update-kernel"
        update_kernel.write_text(omit_modloop_firmware(update_kernel.read_text()))
        # mkimage builds its kernel in a separate root. Select our init wrapper
        # without changing Alpine's installed mkinitfs or its configuration.
        wrapper = image_tools / "mkinitfs"
        wrapper.write_text('#!/bin/sh\nexec /sbin/mkinitfs -i /project/aports/uflinux/uflinux-initramfs-init "$@"\n')
        wrapper.chmod(0o755)
        self.signing_key(release=self.args.release)
        final = self.out / "repository" / self.args.arch
        if not final.is_dir():
            raise RuntimeError("Missing signed repository; run the sign stage first")
        repo = self.root / "repo" / self.args.arch
        if repo.exists():
            shutil.rmtree(repo)
        shutil.copytree(final, repo)
        public = self.out / "repository" / (SIGNING_KEY + ".pub")
        if public.read_bytes() != (self.root / TRUSTED_KEY).read_bytes():
            raise RuntimeError("Signing key changed between signing and ISO assembly")
        extract_client(final.parent, arch, image_tools.parent / "apk.static")
        self.chroot("apk", "add", "--repository", f"/repo/{arch}/Packages.adb", "uflinux-grub")
        # Use the exact same generated assets that setup copies to the target.
        defaults = self.root / "opt/uflinux/defaults"
        if defaults.exists():
            remove_tree(defaults)
        defaults.mkdir()
        package, = repo.glob("uflinux-defaults-*.apk")
        self.chroot("apk", "extract", "--destination", "/opt/uflinux/defaults", f"/repo/{arch}/{package.name}")
        archive = download(LOCK["sources"]["aports"], self.cache / "downloads")
        upstream = self.root / "opt/aports"
        upstream.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive) as source:
            for member in source.getmembers():
                parts = Path(member.name).parts
                if len(parts) > 1 and parts[1] == "scripts":
                    member.name = str(Path(*parts[1:]))
                    source.extract(member, upstream, filter="data")
        self.chroot("patch", "--batch", "--forward", "-d", "/opt/aports", "-p1", "-i", "/project/patches/mkimage-apk3-root.patch")
        plugins = self.root / "root/.mkimage"
        plugins.mkdir(parents=True, exist_ok=True)
        shutil.copy2(PROJECT / "profiles/mkimg.uflinux.sh", plugins / "mkimg.uflinux.sh")
        (self.root / "image-out").mkdir(exist_ok=True)
        # mkimage treats an existing APKROOT as initialized, even after a failed run.
        old_cache = self.root / "image-work" / ("apkroot-" + self.args.arch) / "etc/apk/cache"
        if old_cache.is_dir() and not old_cache.is_symlink():
            for path in old_cache.iterdir():
                if path.is_file():
                    link_or_copy(path, self.cache / self.args.arch / "image-apk" / path.name)
        for path in (self.root / "image-work").rglob("*.apk"):
            if path.is_file() and not path.is_symlink():
                promote_apk(path, self.cache / self.args.arch / "image-apk")
        # A development key may change while APK control hashes stay the same.
        # Always fetch custom packages from the freshly signed local repository.
        local_prefixes = ("uflinux-", "connman-", "gpu-screen-recorder-",
                          "simp1e-cursors-", "font-ubuntu-sans-")
        for path in (self.cache / self.args.arch / "image-apk").glob("*.apk"):
            if path.name.startswith(local_prefixes) or (
                    path.name.startswith("musl-") and "-" + LOCK["musl"]["version"] + "-r" in path.name):
                path.unlink()
        if (self.root / "image-work").exists():
            shutil.rmtree(self.root / "image-work")
        command = ["sh", "/opt/aports/scripts/mkimage.sh", "--arch", self.args.arch,
                   "--profile", "uflinux", "--tag", self.args.version,
                   "--outdir", "/image-out", "--workdir", "/image-work", "--checksum",
                   "--repository", f"/repo/{self.args.arch}/Packages.adb", "--repository", f"{LOCK['alpine']['mirror']}/{LOCK['alpine']['branch']}/main",
                   "--repository", f"{LOCK['alpine']['mirror']}/{LOCK['alpine']['branch']}/community"]
        if self.args.arch in LOCK["apps"]["arches"]:
            self.stage_apps_index()
            command += ["--repository", "/image-apps.adb", "--hostkeys"]
        arch = self.args.arch
        if arch in LIVE_TARGET:
            directory = self.root / "image-kernels" / arch
            if directory.exists():
                shutil.rmtree(directory)
            if self.args.local_kernel:
                self.local_kernel = stage_local_kernel(self, self.args.local_kernel,
                                                       self.args.local_kernel_key_sha256, directory)
                expected = list(self.local_kernel["packages"])
            else:
                stage_kernels(self, arch, directory, {LIVE_TARGET[arch]})
                entry = kernels()["packages"][arch][LIVE_TARGET[arch]]
                expected = [entry["name"], entry["modules"]["name"]]
            command += ["--repository", kernel_index("/image-kernels", arch)]
        self.chroot(*command, extra_env={"UFLINUX_KERNEL_FLAVOR": live_flavor(arch),
                                         "UFLINUX_COMPRESSED_LIVE": os.environ.get("UFLINUX_COMPRESSED_LIVE", "1"),
                                         "PATH": "/opt/uflinux/bin:" + self.env["PATH"],
                                         "complevel_zstd": "-" + str(LOCK["image"]["initramfs_level"]),
                                         "features_dir": "/project/aports/uflinux /etc/mkinitfs/features.d"})
        target = self.out / "images" / self.args.arch
        target.mkdir(parents=True, exist_ok=True)
        for path in (self.root / "image-out").glob("*"):
            link_or_copy(path, target / path.name)
        caches = self.out / "apk-cache" / self.args.arch
        if caches.exists():
            shutil.rmtree(caches)
        caches.mkdir(parents=True, exist_ok=True)
        contents = {}
        for path in [*(self.cache / self.args.arch / "image-apk").glob("*.apk"), *(self.root / "image-work").rglob("*.apk")]:
            if path.is_symlink() or not path.is_file():
                continue
            if not (caches / path.name).exists():
                digest = sha(path)
                destination = caches / path.name
                link_or_copy(contents.get(digest, path), destination)
                contents[digest] = destination
        self.manifest("image")
        for path in caches.glob("*.apk"):
            promote_apk(path, self.cache / self.args.arch / "image-apk")
        if os.environ.get("RETAIN_REBUILD_INPUTS", "true") == "true":
            archive_tree(caches, self.out / "inputs" / self.args.arch / "image-apks.tar.gz", self.epoch)
        self.verify_image_compression()
        self.verify_iso_grub()
        extracted = self.root / "iso-apks"
        if extracted.exists():
            shutil.rmtree(extracted)
        self.chroot("xorriso", "-osirrox", "on", "-indev", "/image-out/uflinux-" + self.args.version + "-" + self.args.arch + ".iso",
                    "-extract", "/apks/" + self.args.arch, "/iso-apks")
        self.chroot("apk", "verify", *["/iso-apks/" + path.name for path in sorted(extracted.glob("*.apk"))])
        if arch in LIVE_TARGET:
            media = self.root / "iso-kernel"
            if media.exists():
                shutil.rmtree(media)
            self.chroot("xorriso", "-osirrox", "on", "-indev",
                        f"/image-out/uflinux-{self.args.version}-{arch}.iso",
                        "-extract", f"/apks/kernels/{arch}", "/iso-kernel")
            for name in ("Packages.adb", *expected):
                if sha(media / name) != sha(directory / name):
                    raise RuntimeError(f"The ISO's offline kernel repository differs: {name}")
            self.chroot("apk", "verify", "/iso-kernel/Packages.adb",
                        *["/iso-kernel/" + name for name in expected])
        self.verify_musl_media(extracted, repo)
        from sbom import generate
        generate(extracted, self.out / "metadata" / self.args.arch / f"uflinux-{self.args.version}-{self.args.arch}.spdx.json", self.args.version, self.args.arch, self.epoch)

    def verify_iso_grub(self):
        arch = self.args.arch
        iso = f"/image-out/uflinux-{self.args.version}-{arch}.iso"
        destination = self.root / "iso-grub"
        if destination.exists():
            remove_tree(destination)
        self.chroot("xorriso", "-osirrox", "on", "-indev", iso,
                    "-extract", "/boot/grub", "/iso-grub")
        self.chroot("grub-script-check", "/iso-grub/grub.cfg")
        menu = (destination / "grub.cfg").read_text()
        # Check that the ISO contains each entry requested by the live mode list.
        script = (PROJECT / "aports/uflinux/uflinux-boot-menu").read_text()
        live = re.search(r"^[ \t]+modes='([a-z -]+)'$", script, re.M).group(1).split()
        rendered = re.findall(r"--id uflinux-([a-z-]+) ", menu)
        if rendered != live:
            raise RuntimeError(f"{arch}: installer ISO menu offers {rendered}, "
                               f"the packaged menu asks for {live}")
        settings = {line.strip() for line in menu.splitlines()}
        if not {"set uflinux_menu=1", "set timeout=30", "set timeout_style=menu"} <= settings:
            raise RuntimeError(f"{arch}: installer media must offer a visible 30-second GRUB menu")
        theme = destination / "themes/uflinux"
        packaged = self.root / "opt/uflinux/defaults/usr/share/uflinux/grub-theme"
        for path in packaged.rglob("*"):
            if path.is_file() and sha(theme / path.relative_to(packaged)) != sha(path):
                raise RuntimeError(f"{arch}: GRUB theme differs from the packaged asset {path.name}")
        self.chroot("grub-script-check", "/iso-grub/themes/uflinux/fonts.cfg")
        if arch in {"x86_64", "aarch64"} and (destination / "memtest86plus").read_bytes() != (
                self.root / "opt/uflinux/memtest86plus").read_bytes():
            raise RuntimeError(f"{arch}: installer ISO has the wrong Memtest86+ payload")

    def verify_image_compression(self):
        compression_dir = self.root / "compression-check"
        compression_dir.mkdir(exist_ok=True)
        flavor = live_flavor(self.args.arch)
        initramfs, modloop = f"initramfs-{flavor}", f"modloop-{flavor}"
        for name in (initramfs, modloop):
            (compression_dir / name).unlink(missing_ok=True)
            self.chroot("xorriso", "-osirrox", "on", "-indev",
                        "/image-out/uflinux-" + self.args.version + "-" + self.args.arch + ".iso",
                        "-extract", "/boot/" + name, "/compression-check/" + name)
        compression = image_compression(compression_dir / initramfs, compression_dir / modloop)
        listing = self.chroot("unsquashfs", "-ll", "/compression-check/" + modloop,
                              stdout=subprocess.PIPE, text=True).stdout
        check_modloop_firmware_listing(listing)
        compression["modloop_device_firmware"] = False
        self.chroot("zstd", "--test", "/compression-check/" + initramfs)
        self.chroot("sh", "/project/profiles/check-splash.sh", "zstd", "/compression-check/" + initramfs)
        report = self.out / "checks" / self.args.arch / "compression.json"
        report.parent.mkdir(parents=True, exist_ok=True)
        report.write_text(json.dumps(compression, indent=2) + "\n")

    def device_bootstrap(self, device, kernel_repo, kernel_key):
        """Prepare an installed rootfs for *device*: repos, keys and /project."""
        arch = self.args.arch
        root = self.root
        fingerprint = hashlib.sha256(json.dumps([LOCK, DEVICE_LOCK, kernel_fingerprint(), device],
                                                sort_keys=True).encode()).hexdigest()
        marker = root / ".uflinux-bootstrap"
        if marker.exists() and marker.read_text() != fingerprint:
            raise RuntimeError("Device build inputs changed: use a new --workdir")
        root.mkdir(parents=True, exist_ok=True)
        if not marker.exists():
            if any(root.iterdir()):
                raise RuntimeError("Incomplete device rootfs: remove only this device's "
                                   "workdir and retry")
            archive = download(LOCK["rootfs"][arch], self.cache / "downloads")
            run(["tar", "--numeric-owner", "-xpf", archive, "-C", root])
        marker.write_text(fingerprint)
        resolv = root / "etc/resolv.conf"
        resolv.unlink(missing_ok=True)
        resolv.write_bytes(Path("/etc/resolv.conf").read_bytes())
        shutil.copy2(apk3.binary(self.args.arch), self.root / "sbin/apk")
        # Executing apk is also a check of the kernel's binfmt registration.
        self.chroot("apk", "--print-arch")
        nura = DEVICE_LOCK["nura"] if device["nura"] else None
        if nura and arch not in nura["arches"]:
            raise ValueError(f"the Nura repository has no {arch} suite")
        keys = root / "etc/apk/keys"
        keys.mkdir(parents=True, exist_ok=True)
        for source in Path("/usr/share/apk/keys").glob(arch + "/*"):
            shutil.copy2(source, keys / source.name)
        public = self.out / "repository" / (SIGNING_KEY + ".pub")
        if not public.is_file():
            raise RuntimeError("Missing signed repository; run the sign stage first")
        self.put(TRUSTED_KEY, public.read_text())
        self.put("etc/apk/keys/device-kernels.pub", kernel_key.read_text())
        if arch in LOCK["apps"]["arches"]:
            self.stage_apps_index()
        if nura:
            # The key file name is what apk records in the signature check.
            name = urllib.parse.urlparse(nura["repository_key"]).path.rsplit("/", 1)[-1]
            key = self.cache / "downloads" / ("nura-" + name)
            download_pinned(nura["repository_key"], nura["repository_key_sha256"], "sha256", key)
            (keys / name).write_bytes(key.read_bytes())
            (keys / name).chmod(0o644)
            # The Nura index is deliberately not pinned: postmarketOS rebuilds a
            # release branch's index regularly, so the branch itself is the pin.
            # apk fetch --repository below downloads the current index itself, so
            # there is nothing to cache here.
        # The published repository only carries this architecture once a release
        # has been published, so build against the signed repository we just made,
        # copied in exactly as the ISO assembly stage does.
        final = self.out / "repository" / arch
        repo = root / "repo" / arch
        if repo.exists():
            shutil.rmtree(repo)
        shutil.copytree(final, repo)
        shutil.copytree(kernel_repo, root / "device-kernels" / arch, dirs_exist_ok=True)
        self.put_apps_keys()
        self.put("etc/apk/repositories", device_repositories("/repo", arch))
        for name in DEVICE_PROJECT_DIRS:
            destination = root / "project" / name
            shutil.rmtree(destination, ignore_errors=True)
            shutil.copytree(PROJECT / name, destination,
                            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
        (root / "project/LICENSE").write_bytes((PROJECT / "LICENSE").read_bytes())
        self.put("project/repository-url", self.url + "\n")
        # No other stage refreshes the indexes: apk 3 needs them before the first add.
        self.chroot("apk", "update")

    def device_image(self):
        """Assemble one installed GPT disk image for the selected device."""
        name = self.args.device
        device = device_target(DEVICES, name, self.args.arch)
        arch = self.args.arch
        tools = ["dosfstools", "mtools", "zstd", "util-linux", "e2fsprogs",
                 "lvm2", "thin-provisioning-tools", "xfsprogs"]
        self.tools(*tools)
        uuids = device_uuids(f"{self.args.version}:{name}:{arch}")
        layout = device_partitions(device["img_size_bytes"], bios=device["boot"] == "pc")
        args = argparse.Namespace(**vars(self.args))
        args.workdir = str(Path(self.args.workdir).resolve() / "device" / name)
        # The device rootfs pulls kernels and firmware that no other stage uses;
        # keeping them out of the shared cache keeps the ISO inputs unchanged.
        args.cache = str(Path(self.args.cache).resolve() / "device" / name)
        root = Builder(args)
        public = self.out / "repository" / (SIGNING_KEY + ".pub")
        if self.args.release and public.read_bytes() != APPS_BUNDLED_KEY.read_bytes():
            raise RuntimeError("Wrong signing key for device repository")
        kernel_repo = self.root / "device-kernels" / arch
        if kernel_repo.exists():
            shutil.rmtree(kernel_repo)
        kernel_targets = {device["kernel"].format(arch=arch)}
        # stage_kernels verifies upstream APKs, then signs a local-only index.
        # Its disposable key never signs packages or ships in the installed root.
        kernel_key = self.signing_key(release=False)
        stage_kernels(self, arch, kernel_repo, kernel_targets)
        root.device_bootstrap(device, kernel_repo, kernel_key)
        root.stage_memtest()
        with root.mounted():
            if name == "qcs6490":
                root.build_q6a_grub()
            root.chroot("mkdir", "-p", DEVICE_ESP)
            root.chroot("sh", "/project/profiles/device-rootfs.sh", extra_env=dict(
                device_environment(name, device, arch, self.args.version, uuids["root"].lower(),
                                   DEVICE_ESP),
                features_dir="/project/aports/uflinux /etc/mkinitfs/features.d",
                complevel_zstd="-" + str(LOCK["image"]["initramfs_level"])))
            root.verify_musl_installed()
            root.chroot("/usr/libexec/uflinux-launchers.py", "--verify")
            root.device_info = {"device": name, "device_label": device["label"],
                                "device_status": device["status"]}
            root.manifest("device")
            # The build read packages from the copied signed repository, which is
            # not part of the image; the shipped system points at the published
            # release repository instead, as uflinux-release advertises.
            root.put("etc/apk/repositories", device_repositories(self.url, arch))
            for scratch in ("image-apps.adb", "unified.adb", "etc/apk/keys/image-apps.pub",
                            "etc/apk/keys/device-kernels.pub"):
                (root.root / scratch).unlink(missing_ok=True)
            remove_tree(root.root / "image-apps")
            remove_tree(root.root / "index-trust")
            snapshot = self.root / "device-image" / name
            remove_tree(snapshot)
            staging = snapshot / "rootfs"
            esp = snapshot / "esp"
            device_snapshot(root.root, staging, rootfs=True)
            device_snapshot(root.root / DEVICE_ESP.lstrip("/"), esp)
        disk = snapshot / "disk"
        run(["truncate", "-s", str(device["img_size_bytes"]), disk])
        is_pc = device["boot"] == "pc"
        run(["sfdisk", "--quiet", "--force", str(disk)],
            input=device_partition_script(layout, uuids, bios=is_pc), text=True)
        run(["mkfs.vfat", "-n", "UFLINUX", "-i", uuids["serial"], "-F", "32", "-S", "512",
             "--offset", str(layout["esp_start"]), str(disk), str(layout["esp_size"] // 2)],
            stderr=subprocess.DEVNULL)
        mcopy = ["mcopy", "-s", "-n", "-i", f"{disk}@@{layout['esp_start']}s"]
        mcopy += sorted(str(path) for path in esp.iterdir())
        run(mcopy + ["::/"], env=dict(os.environ, MTOOLS_SKIP_CHECK="1"))
        if is_pc:
            modules = root.root / "usr/lib/uflinux/grub/lib/grub/i386-pc"
            shutil.copytree(modules, esp / "boot/grub/i386-pc", dirs_exist_ok=True)
            run(["mcopy", "-s", "-i", f"{disk}@@{layout['esp_start']}s",
                 esp / "boot/grub/i386-pc", "::/boot/grub/"])
            early = root.root / "tmp/bios.cfg"
            fat_id = uuids["serial"][:4] + "-" + uuids["serial"][4:]
            early.write_text(f"search.fs_uuid {fat_id.upper()} root\n"
                             'set prefix="($root)/boot/grub"\n')
            shutil.copy2(modules / "boot.img", snapshot)
            root.chroot("/usr/lib/uflinux/grub/bin/grub-mkimage", "-O", "i386-pc", "-p", "/boot/grub",
                        "-c", "/tmp/bios.cfg", "-o", "/tmp/core.img", "biosdisk", "part_gpt",
                        "fat", "search_fs_uuid", "normal")
            shutil.copy2(root.root / "tmp/core.img", snapshot)
            loop = run(["losetup", "--find", "--show", "--partscan", disk],
                       stdout=subprocess.PIPE, text=True).stdout.strip()
            try:
                run(["grub-bios-setup", "--skip-fs-probe", "-d", snapshot, loop])
            finally:
                run(["losetup", "--detach", loop])
        device_write_rootfs(disk, staging, uuids, is_pc)
        report = device_verify_image(disk, device, arch, uuids, layout)
        target = self.out / "devices" / arch
        target.mkdir(parents=True, exist_ok=True)
        image = target / device_image_name(self.args.version, name, arch)
        partial = image.with_name(image.name + ".partial")
        with partial.open("wb") as handle:
            run(["zstd", "-q", "-f", f"-{DEVICE_IMAGE_ZSTD_LEVEL}", "-T0", "-c", str(disk)],
                stdout=handle)
        partial.replace(image)
        digest = sha(image)
        (target / (image.name + ".sha256")).write_text(f"{digest}  {image.name}\n")
        report.update({"device": name, "image": str(image.relative_to(self.out)),
                       "sha256": digest, "bytes": image.stat().st_size,
                       "uncompressed_bytes": layout["total"] * SECTOR})
        checks = self.out / "checks" / arch / f"device-{name}.json"
        checks.parent.mkdir(parents=True, exist_ok=True)
        checks.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        remove_tree(snapshot)

    def verify(self):
        (self.out / "checks" / self.args.arch / "verified.json").unlink(missing_ok=True)
        # Test the package closure without libraries or defaults from earlier builds.
        with temporary_tree(prefix="verification-", dir=self.root.parent) as directory:
            args = argparse.Namespace(**vars(self.args))
            args.workdir = str(directory)
            runtime = Builder(args)
            runtime.bootstrap()
            with runtime.mounted():
                runtime.verify_installed()

    def verify_musl_media(self, extracted, repo):
        for name in ("musl", "musl-utils"):
            filename = name + "-" + LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"] + ".apk"
            if sha(extracted / filename) != sha(repo / filename):
                raise RuntimeError("Live media does not contain the signed UFLinux " + filename)

    def verify_musl_installed(self):
        version = LOCK["musl"]["version"] + "-r" + LOCK["musl"]["revision"]
        self.chroot("apk", "info", "-e", "musl=" + version, "musl-utils=" + version)
        self.chroot("busybox", "true")
        self.chroot("apk", "--version")

    def verify_nvidia(self):
        arch = self.args.arch
        release = kernels()
        module = "linux-uflinux-nvidia-nvidia-open"
        asset = release["packages"].get(arch, {}).get("nvidia", {}).get("nvidia")
        if asset is None:
            raise RuntimeError(f"{release['tag']} is missing the x86_64 NVIDIA kernel modules")
        expected = asset["name"].removeprefix(module + "-").removesuffix(".apk")
        directory = self.root / "verify-kernels" / arch
        # Verify uses the public release key only. Sign the temporary kernel
        # index with a disposable key and keep the original archive signatures.
        with tempfile.TemporaryDirectory(dir=self.root) as temp:
            private = Path(temp) / "kernel-index"
            run(["openssl", "ecparam", "-name", "secp384r1", "-genkey", "-noout", "-out", private])
            run(["openssl", "pkey", "-in", private, "-pubout", "-out",
                 self.root / "etc/apk/keys/verify-kernels.pub"])
            stage_kernels(self, arch, directory, {"nvidia", "nvdriver"},
                          signing_key="/" + private.relative_to(self.root).as_posix())

        mesa = self.chroot("apk", "query", "--installed", "--format", "json", "--fields", "version",
                           "mesa", stdout=subprocess.PIPE)
        mesa_version = json.loads(mesa.stdout)[0]["version"]
        # The desktop and its Mesa packages are already installed in this root.
        # Exercise replacement of the legacy NVIDIA link during installation.
        # Skip boot triggers because the verifier has no target boot partition.
        self.chroot("apk", "add", "--no-scripts", "libva-vdpau-driver")
        self.chroot("apk", "add", "--no-scripts", "--repository", f"/repo/{arch}/Packages.adb",
                    "--repository", kernel_index("/verify-kernels", arch), "uflinux-nvidia")
        result = self.chroot("apk", "query", "--installed", "--format", "json", "--fields", "name,version",
                             "mesa", "uflinux-nvidia", module, stdout=subprocess.PIPE)
        installed = {item["name"]: item["version"] for item in json.loads(result.stdout)}
        if installed.get("mesa") != mesa_version:
            raise RuntimeError(f"NVIDIA changed the desktop's Mesa from {mesa_version} to {installed.get('mesa')}")
        driver = installed.get("uflinux-nvidia", "")
        if installed.get(module) != expected or driver.rsplit("-r", 1)[0] != expected.rsplit("-r", 1)[0]:
            raise RuntimeError(f"NVIDIA userspace {driver} does not match {release['tag']} open modules {expected}")
        dispatch = "/usr/lib/uflinux-nvidia"
        env = {"LD_LIBRARY_PATH": dispatch}
        self.chroot("ldd", f"{dispatch}/libGLX.so.0", extra_env=env)
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "nvidia", extra_env=env)
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "vaapi", extra_env=env)
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "mesa")
        return {"driver": driver, "mesa": installed["mesa"], "kernel_release": release["tag"],
                "kernel_modules": expected, "nvidia_egl": True, "nvidia_vaapi": True, "software_egl": True}

    def verify_nvdriver(self):
        arch = self.args.arch
        assets = kernels()["packages"].get(arch, {}).get("nvdriver", {}).get("driver_assets", {})
        if not assets:
            return {"available": False}
        index = ("--repository", f"/repo/{arch}/Packages.adb",
                 "--repository", kernel_index("/verify-kernels", arch))
        # This runs after verify_nvidia in the same disposable installation.
        # Exercise the package solver swap used by Settings and then remove it.
        self.chroot("apk", "add", "--no-scripts", *index, "uflinux-nvdriver", "!uflinux-nvidia")
        for package, asset in assets.items():
            version = asset["name"].removeprefix(package + "-").removesuffix(".apk")
            self.chroot("apk", "info", "-e", f"{package}={version}")
        env = {"LD_LIBRARY_PATH": "/usr/lib/uflinux-nvidia"}
        self.chroot("ldd", "/usr/lib/libcuda.so.1", extra_env=env)
        self.chroot("ldd", "/usr/lib/libnvidia-ml.so.1", extra_env=env)
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "nvidia", extra_env=env)
        # Older pinned kernel releases can predate the bundled backend.
        vaapi = self.root / "usr/lib/dri/nvidia_drv_video.so"
        bundled_vaapi = vaapi.is_file() and not vaapi.is_symlink()
        if bundled_vaapi:
            self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "vaapi", extra_env=env)
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "mesa")
        self.chroot("apk", "del", "--no-scripts", "uflinux-nvdriver", "uflinux-nvidia")
        if vaapi.is_file() and not vaapi.is_symlink():
            raise RuntimeError("The NVIDIA VA-API driver remained after removing both drivers")
        self.chroot("python3", "/project/tests/nvidia-egl-smoke.py", "mesa")
        return {"available": True, "kernel_release": kernels()["tag"], "egl": True,
                "nvidia_vaapi": bundled_vaapi, "software_egl": True}

    def verify_installed(self):
        (self.out / "checks" / self.args.arch / "verified.json").unlink(missing_ok=True)
        self.tools("pax-utils", "file", "dbus", "shadow", "wayland-utils", "gstreamer-tools", "gst-plugins-good", "procps", "pulseaudio-utils", "libnotify", "py3-gobject3", "py3-atspi", "wtype", "gcc", "musl-dev", "wayland-dev", "libxkbcommon-dev", "desktop-file-utils")
        self.put(TRUSTED_KEY, (self.out / "repository" / (SIGNING_KEY + ".pub")).read_text())
        repo = self.root / "repo" / self.args.arch
        if repo.exists():
            shutil.rmtree(repo)
        shutil.copytree(self.out / "repository" / self.args.arch, repo)
        if self.args.arch in LOCK["apps"]["arches"]:
            self.stage_apps_index()
            repositories = self.root / "etc/apk/repositories"
            text = repositories.read_text()
            if "/image-apps.adb" not in text:
                repositories.write_text(text + "/image-apps.adb\n")
            self.chroot("apk", "update")
        self.chroot("apk", "upgrade", "--repository", f"/repo/{self.args.arch}/Packages.adb")
        self.verify_musl_installed()
        # Check the setup dependency closure before adding live media packages.
        self.chroot("apk", "add", "--repository", f"/repo/{self.args.arch}/Packages.adb", "uflinux-oobe")
        self.chroot("test", "-x", "/usr/bin/uflinux-compositor")
        for helper in ("apply", "console", "prepare", "session"):
            self.chroot("test", "-x", f"/usr/libexec/uflinux-oobe-{helper}")
        for path in ("/usr/libexec/uflinux-live-session", "/var/lib/uflinux/oobe/pending", "/etc/doas.d/uflinux-oobe.conf",
                     "/usr/sbin/uflinux-install", "/usr/bin/uflinux-installer", "/usr/bin/uflinux-installer-tui",
                     "/usr/libexec/uflinux-installer-backend", "/usr/share/applications/org.uflinux.Installer.desktop"):
            self.chroot("test", "!", "-e", path)
        # Only the live session should pull in the installation tools.
        self.chroot("apk", "add", "--repository", f"/repo/{self.args.arch}/Packages.adb",
                    "uflinux", *browser_packages(self.args.arch))
        self.chroot("sh", "-ec", """
            for package in xdg-desktop-portal-gnome nautilus papers-nautilus gnome-keyring; do
                if apk info -e "$package"; then
                    echo "Default desktop pulled in $package" >&2
                    exit 1
                fi
            done
        """)
        self.chroot("sh", "-ec", "! apk info -e uflinux-install")
        self.chroot("sh", "-ec", "! apk info -e uflinux-ananicy")
        self.chroot("apk", "add", "--repository", f"/repo/{self.args.arch}/Packages.adb", ananicy_sources.PACKAGE)
        self.verify_ananicy()
        self.chroot("/usr/libexec/uflinux-launchers.py", "--verify")
        self.chroot("apk", "add", "--repository", f"/repo/{self.args.arch}/Packages.adb", "uflinux-live")
        self.chroot("test", "-x", "/usr/bin/uflinux-compositor")
        self.chroot("apk", "info", "-e", "uflinux-install")
        self.chroot("sh", "-ec", """
            for file in /usr/sbin/uflinux-install /usr/bin/uflinux-installer /usr/bin/uflinux-installer-tui \
                        /usr/libexec/uflinux-installer-backend /usr/share/applications/org.uflinux.Installer.desktop \
                        /usr/share/locale/cs/LC_MESSAGES/uflinux-install.mo /usr/share/locale/cs/LC_MESSAGES/uflinux-installer.mo; do
                apk info --who-owns "$file" | grep -q 'uflinux-install-[0-9]'
            done
        """)
        self.chroot("test", "-x", "/usr/libexec/uflinux-live-session")
        self.chroot("/usr/libexec/uflinux-launchers.py", "--verify")
        # Check the bundled entry points and split packages in the installed root.
        self.chroot("apk", "info", "--installed",
                    "gpu-screen-recorder", "uflinux-screencapture",
                    "gnome-text-editor", "amberol", "papers", "hylki", "key-rack",
                    "oo7-server", "oo7-pam", "oo7-portal",
                    "uflinux-files", "uflinux-files-desktop", "uflinux-files-searchd",
                    "uflinux-files-mount-helper", "uflinux-software", "uflinux-software-system",
                    "uflinux-software-data", "uflinux-hardinfo2", "mission-center",
                    "uflinux-rds", "uflinux-rds-server", "uflinux-rds-web",
                    "uflinux-rds-system", "uflinux-rds-vaapi", "uflinux-rds-moonlight",
                    "sshfs", "fuse3", "rclone", "poppler-utils", "unzip", "fwupd", "vulkan-tools")
        self.chroot("sh", "-ec", "id keyring-smoke >/dev/null 2>&1 || adduser -D keyring-smoke; "
                    "install -d -m700 -o keyring-smoke \"/run/user/$(id -u keyring-smoke)\"")
        self.chroot("su", "-s", "/bin/sh", "keyring-smoke", "-c", "sh /project/tests/keyring-smoke.sh")
        for program in ("gpu-screen-recorder", "gsr-kms-server", "uflinux-screencapture"):
            self.chroot("test", "-x", f"/usr/bin/{program}")
        for mime, desktop in (
            ("inode/directory", "org.uflinux.Files.desktop"),
            ("text/plain", "org.gnome.TextEditor.desktop"),
            ("application/pdf", "org.gnome.Papers.desktop"),
            ("audio/mpeg", "io.bassi.Amberol.desktop"),
            ("audio/ogg", "io.bassi.Amberol.desktop"),
            ("audio/flac", "io.bassi.Amberol.desktop"),
            ("x-scheme-handler/mailto", "co.hyprlab.Hylki.desktop"),
            ("message/rfc822", "co.hyprlab.Hylki.desktop"),
        ):
            result = self.chroot("gio", "mime", mime, stdout=subprocess.PIPE, text=True,
                                 extra_env={"LC_ALL": "C", "XDG_CURRENT_DESKTOP": "UFlinux",
                                            "XDG_DATA_DIRS": "/usr/share/uflinux/desktop-session:/usr/share"}).stdout
            default = result.partition("\n")[0].partition(": ")[2]
            if default != desktop:
                raise RuntimeError(f"{mime}: expected {desktop}, got {default or 'no default'}")
        # Check the package trigger seeded both remotes before any user opens Flatpak.
        flatpak_repo = (self.root / "var/lib/flatpak/repo/config").read_text()
        for remote in ("flathub", "flatpark"):
            if f'[remote "{remote}"]' not in flatpak_repo:
                raise RuntimeError(f"Flatpak remote {remote} was not seeded")
        # Damaging a signed archive must fail verification before installation.
        sample = sorted(repo.glob("uflinux-defaults-*.apk"))[0]
        damaged = bytearray(sample.read_bytes())
        damaged[-12] ^= 1
        (self.root / "tmp/tampered.apk").write_bytes(damaged)
        try:
            self.chroot("apk", "verify", "/tmp/tampered.apk")
        except subprocess.CalledProcessError:
            pass
        else:
            raise RuntimeError("apk accepted a damaged signed archive")
        sysctl = "etc/sysctl.d/60-uflinux.conf"
        if (self.root / sysctl).read_bytes() != (PROJECT / "aports/uflinux/uflinux-sysctl.conf").read_bytes():
            raise RuntimeError(f"/{sysctl} differs from the packaged UFLinux defaults")
        defaults = {
            sysctl: "\n# UFLinux upgrade preservation check\n",
            "etc/xdg/xdg-desktop-portal/uflinux-portals.conf": "\n# UFLinux upgrade preservation check\n",
        }
        original_defaults = {name: (self.root / name).read_text() for name in defaults}
        try:
            for name, marker in defaults.items():
                (self.root / name).write_text(original_defaults[name] + marker)
            self.chroot("apk", "fix", "--reinstall", "--repository", f"/repo/{self.args.arch}/Packages.adb", "uflinux-defaults")
            for name, marker in defaults.items():
                if not (self.root / name).read_text().endswith(marker):
                    raise RuntimeError("apk replaced modified system defaults: " + name)
        finally:
            for name, original in original_defaults.items():
                (self.root / name).write_text(original)
        self.chroot("sh", "-ec", "id smoke >/dev/null 2>&1 || adduser -D -u 2000 smoke; addgroup smoke netdev")
        # Restore the private mount's sticky, writable mode after apk setup.
        self.chroot("chmod", "1777", "/dev/shm")
        report = self.out / "checks" / self.args.arch
        report.mkdir(parents=True, exist_ok=True)
        try:
            with self.verification_services(report):
                smoke_env = f"UFLINUX_TEST_ARCH='{self.args.arch}' "
                if self.args.arch == "x86_64":
                    smoke_env += "UFLINUX_TEST_PORTALS=1 "
                self.chroot("su", "-s", "/bin/sh", "smoke", "-c",
                            smoke_env + "UFLINUX_TEST_CONNMAN_FIXTURE=1 sh -x /project/tests/desktop-smoke.sh")
        finally:
            results = self.root / "tmp/uflinux-smoke-results"
            if results.exists():
                shutil.copytree(results, report / "desktop", dirs_exist_ok=True)
            results = self.root / "tmp/uflinux-settings-smoke-results"
            if results.exists():
                shutil.copytree(results, report / "settings", dirs_exist_ok=True)
        self.put("project/repository/feed.py", (PROJECT / "repository/feed.py").read_text())
        self.chroot("python3", "-m", "unittest", "discover", "-s", "/project/tests", "-p", "test_installer*.py")
        self.chroot("python3", "/project/tests/power-acpid-smoke.py")
        self.chroot("scanelf", "--needed", "/usr/bin/uflinux-desktop", stdout=(report / "elf.txt").open("w"))
        shell_libraries = self.chroot("ldd", "/usr/bin/uflinux-desktop",
                                      stdout=subprocess.PIPE).stdout.decode()
        (report / "libraries.txt").write_text(shell_libraries)
        if "libadwaita" not in shell_libraries:
            raise RuntimeError("The desktop is missing libadwaita for Quick Settings")
        binary = self.root / "usr/bin/uflinux-desktop"
        header = binary.read_bytes()[:64]
        if header[:4] != b"\x7fELF":
            raise RuntimeError("Desktop is not an ELF executable")
        byte_order = "<" if header[5] == 1 else ">"
        elf_type, machine = struct.unpack_from(byte_order + "HH", header, 16)
        expected = {"x86_64": 62, "aarch64": 183,
                    "ppc64le": 21, "riscv64": 243}[self.args.arch]
        if machine != expected or elf_type != 3:
            raise RuntimeError("Desktop must be a position-independent executable for the target architecture")
        settings_binaries = {}
        for relative in ("usr/bin/uflinux-lockscreen", "usr/bin/uflinux-oobe", "usr/bin/uflinux-oobe-tui", "usr/libexec/uflinux-oobe-backend",
                         "usr/bin/uflinux-installer", "usr/bin/uflinux-installer-tui",
                         "usr/libexec/uflinux-installer-backend", "usr/bin/uflinux-settings", "usr/bin/uflinux-settingsctl",
                         "usr/libexec/uflinux-settings-system", "usr/libexec/uflinux-ai-service", "usr/sbin/connmand",
                         "usr/sbin/connman-vpnd"):
            path = self.root / relative
            data = path.read_bytes()[:64]
            order = "<" if data[5] == 1 else ">"
            if data[:4] != b"\x7fELF" or struct.unpack_from(order + "HH", data, 16) != (3, expected):
                raise RuntimeError("Wrong architecture or non-PIE settings executable: " + relative)
            libraries = self.chroot("ldd", "/" + relative, stdout=subprocess.PIPE).stdout.decode()
            if (relative.startswith("usr/libexec/") or relative.endswith("-tui")) and any(name in libraries for name in ("libgtk-4", "libadwaita")):
                raise RuntimeError("A background settings service links GTK")
            if relative in ("usr/bin/uflinux-lockscreen", "usr/bin/uflinux-settings", "usr/bin/uflinux-installer", "usr/bin/uflinux-oobe") and "libadwaita" not in libraries:
                raise RuntimeError("The desktop application does not link libadwaita")
            (report / (path.name + "-libraries.txt")).write_text(libraries)
            settings_binaries[path.name] = {"sha256": sha(path), "bytes": path.stat().st_size}
        nvidia = {}
        if self.args.arch == "x86_64":
            nvidia = {"nvidia": self.verify_nvidia(), "nvdriver": self.verify_nvdriver()}
        (report / "verified.json").write_text(json.dumps({"arch": self.args.arch, "version": self.args.version,
            "desktop": "headless smoke passed", "desktop_bytes": binary.stat().st_size, "elf_machine": machine,
            "signature_rejection": True, "configuration_preserved_on_reinstall": True, "binary_sha256": sha(binary),
            "verified_packages": {p.name: sha(p) for p in sorted(repo.glob("*.apk"))},
            "settings_binaries": settings_binaries,
            **nvidia,
            "signing": "release" if self.args.release else "development"}, indent=2) + "\n")
        self.manifest("verify")

    @contextlib.contextmanager
    def verification_services(self, report):
        """Own exact child PIDs; never kill unrelated host D-Bus processes by name."""
        processes = []
        logs = []
        try:
            (self.root / "run/dbus").mkdir(parents=True, exist_ok=True)
            # The system settings service owns a bus name that a privileged
            # operation activates on demand. Under qemu-user that activation
            # cannot elevate through the target setuid helper, so run it as a
            # managed resident process here, exactly like the D-Bus fixtures,
            # instead of letting the bus daemon start it.
            for name, command in (("system-bus", ["dbus-daemon", "--system", "--nofork", "--nopidfile"]),
                                  ("connman-fixture", ["python3", "/project/tests/mock-connman.py"]),
                                  ("bluez-fixture", ["python3", "/project/tests/mock-bluez.py"]),
                                  ("login1-fixture", ["python3", "/project/tests/mock-login1.py"]),
                                  ("settings-system", ["/usr/libexec/uflinux-settings-system", "--resident"])):
                log = (report / (name + ".log")).open("w")
                logs.append(log)
                process = subprocess.Popen(["chroot", str(self.root), "/usr/bin/env", "-i",
                    *[f"{key}={value}" for key, value in self.env.items()], *command], stdout=log, stderr=log)
                processes.append(process)
                time.sleep(0.4)
                if process.poll() is not None:
                    raise RuntimeError("Verification service failed to start: " + name)
            yield
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
            for log in logs:
                log.close()

    def verify_ananicy(self):
        runlevel = self.root / "etc/runlevels/default/ananicy-cpp"
        if not runlevel.is_symlink() or not (self.root / "etc/init.d/ananicy-cpp").is_file():
            raise RuntimeError("Ananicy is missing its default OpenRC runlevel entry")
        ananicy = self.built_ananicy_sources()
        if ananicy is not None:
            source = self.root / ananicy_sources.PROVENANCE
            if json.loads(source.read_text()) != ananicy:
                raise RuntimeError("Installed uflinux-ananicy differs from the selected upstream sources")

        def loaded_rules():
            output = self.chroot("ananicy-cpp", "dump", "rules", stdout=subprocess.PIPE).stdout.decode()
            return json.loads(output[output.index("\n{") + 1:])

        rules = loaded_rules()
        shipped = PROJECT / "aports" / ananicy_sources.PACKAGE / "desktop.rules"
        for line in shipped.read_text().splitlines():
            if not line.startswith("{"):
                continue
            expected = json.loads(line)
            actual = rules.get(expected["name"], {})
            if any(actual.get(key) != value for key, value in expected.items()):
                raise RuntimeError(f"Unexpected Ananicy rule for {expected['name']}")
        if "pipewire" not in rules:
            raise RuntimeError("Ananicy did not load the CachyOS audio rules")
        override = self.put("etc/ananicy.d/90-local/verify.rules", '{"name":"uflinux-compositor","nice":-1}\n')
        try:
            if loaded_rules()["uflinux-compositor"].get("nice") != -1:
                raise RuntimeError("Ananicy did not honor the administrator's override")
        finally:
            override.unlink()
            override.parent.rmdir()
        self.chroot("rc-update", "del", "ananicy-cpp", "default")
        self.chroot("apk", "fix", "--reinstall", "--repository", f"/repo/{self.args.arch}/Packages.adb",
                    ananicy_sources.PACKAGE)
        if runlevel.is_symlink():
            raise RuntimeError("Reinstalling the rules re-enabled Ananicy")
        self.chroot("rc-update", "add", "ananicy-cpp", "default")

    def built_ananicy_sources(self):
        record = self.out / "metadata" / self.args.arch / "compile.json"
        if record.is_file():
            saved = json.loads(record.read_text()).get("ananicy_sources")
            if saved is not None:
                ananicy_sources.validate(saved)
                if self.ananicy is not None and saved != self.ananicy:
                    raise ValueError("Ananicy source bundle differs from the package build")
                return saved
        return self.ananicy

    def manifest(self, stage):
        directory = self.out / "metadata" / self.args.arch
        directory.mkdir(parents=True, exist_ok=True)
        # Several devices share an architecture, so their records must not overwrite
        # each other when the release job merges the per-device artifacts.
        name = stage
        if stage == "device" and getattr(self.args, "device", None):
            name = stage + "-" + self.args.device
        with (directory / (name + "-packages.txt")).open("w") as record:
            self.chroot("apk", "info", "-v", stdout=record)
        files = {}
        for base in (self.packages_dir, self.out / "repository" / self.args.arch, self.out / "apk-cache" / self.args.arch):
            if base.exists():
                for path in base.glob("*.apk"):
                    files[str(path.relative_to(self.out))] = {"sha256": sha(path), "bytes": path.stat().st_size}
        metadata = {"schema": 1, "arch": self.args.arch, "version": self.args.version,
                    "stage": stage, "package": getattr(self.args, "package", None), "source_date_epoch": int(self.epoch), "sources": LOCK,
                    "repository_url": self.url, "signing": "release" if self.args.release else "development",
                    "files": files, "host": platform.platform(), "source_commit": os.environ.get("GITHUB_SHA", "local")}
        ananicy = self.ananicy if stage == "compile" else self.built_ananicy_sources()
        if ananicy is not None:
            metadata["ananicy_sources"] = ananicy
        if stage == "compile" and getattr(self.args, "settings_pgo", False):
            metadata["settings_pgo"] = True
        if stage == "image":
            if hasattr(self, "local_kernel"):
                metadata["local_kernel"] = self.local_kernel
            iso = self.out / "images" / self.args.arch / f"uflinux-{self.args.version}-{self.args.arch}.iso"
            metadata["iso_sha256"] = sha(iso)
            metadata["iso_bytes"] = iso.stat().st_size
        if stage == "device":
            metadata.update(getattr(self, "device_info", {}))
            metadata["image_format"] = "raw-gpt"
        (directory / (name + ".json")).write_text(json.dumps(metadata, indent=2, sort_keys=True) + "\n")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=ARCHES, required=True)
    parser.add_argument("--version", default=LOCK["distribution"]["version"])
    parser.add_argument("--outdir", default=str(PROJECT / "out"))
    parser.add_argument("--package", choices=PACKAGE_NAMES, help="Compile one independent package origin (packages/bootstrap stages only)")
    parser.add_argument("--device", choices=sorted(DEVICES), help="Build a device disk image instead of an ISO (--stage device, or --stage all)")
    parser.add_argument("--workdir")
    parser.add_argument("--cache")
    parser.add_argument("--ananicy-inputs", type=Path, help="Reuse a previously resolved Ananicy source bundle")
    parser.add_argument("--repository-url", default=os.environ.get("APK_REPOSITORY_URL"))
    parser.add_argument("--stage", choices=["bootstrap", "packages", "sign", "image", "device", "verify", "all"], default="all")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--local-kernel", type=Path,
                        help="Directory with the kernel project's signed generic APK pair for a development ISO")
    parser.add_argument("--local-kernel-key-sha256",
                        help="SHA-256 of the public APK signing key from that kernel build")
    parser.add_argument("--settings-pgo", action="store_true", help="Build the native Settings shard with PGO and BOLT")
    parser.add_argument("--settings-pgo-profiles", type=Path, help="Replay archived Settings training profiles")
    parser.add_argument("--clang-aport-profiles", type=Path, help="Replay archived ConnMan, GPU Screen Recorder and compositor profiles")
    musl_profiles = parser.add_mutually_exclusive_group()
    musl_profiles.add_argument("--musl-bolt-profiles", type=Path, help="Replay an archived musl BOLT profile")
    musl_profiles.add_argument("--refresh-musl-bolt-profile", action="store_true", help="Record a fresh musl BOLT profile")
    args = parser.parse_args(argv)
    if args.local_kernel is not None or args.local_kernel_key_sha256 is not None:
        if (args.release or args.stage not in {"all", "image"} or args.device or args.arch not in LIVE_TARGET):
            parser.error("--local-kernel requires a development ISO build (--stage image or all)")
        if not args.local_kernel or not re.fullmatch(r"[a-f0-9]{64}", args.local_kernel_key_sha256 or ""):
            parser.error("--local-kernel and --local-kernel-key-sha256 must be supplied together")
    if args.clang_aport_profiles and (
            args.stage not in {"packages", "all"} or args.package not in CLANG_APORTS | {None}
            or args.arch not in PROFILE_ARCHES):
        parser.error("--clang-aport-profiles requires a ConnMan, GPU Screen Recorder or compositor package build on x86_64 or aarch64")
    if (args.musl_bolt_profiles or args.refresh_musl_bolt_profile) and (
            args.stage not in {"packages", "all"} or args.package not in {None, "musl"}
            or args.arch not in PROFILE_ARCHES):
        parser.error("musl profiling requires a musl package build on x86_64 or aarch64")
    if args.settings_pgo and (args.stage != "packages" or args.package != "uflinux-settings"
                              or args.arch not in PROFILE_ARCHES or platform.machine() != args.arch):
        parser.error("--settings-pgo requires the Settings package stage on native x86_64 or aarch64")
    if args.settings_pgo_profiles and not args.settings_pgo:
        parser.error("--settings-pgo-profiles requires --settings-pgo")
    if args.package and (args.stage not in {"bootstrap", "packages"} or args.release):
        parser.error("--package requires --stage packages or bootstrap, without --release")
    if args.stage == "device" and args.device is None:
        parser.error("--stage device requires --device")
    if args.device is not None and args.stage not in {"device", "all"}:
        parser.error("--device is used by --stage device and by --stage all only")
    if args.device:
        try:
            device_target(DEVICES, args.device, args.arch)
        except ValueError as exc:
            parser.error(str(exc))
    args.workdir = args.workdir or str(PROJECT / ".state" / args.package if args.package else PROJECT / ".state")
    args.cache = args.cache or str(PROJECT / ".cache/build" / args.package if args.package else PROJECT / ".cache/build")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:_(?:alpha|beta|rc)[0-9]+)?", args.version):
        parser.error("Use an Alpine-compatible version, e.g. 0.1.0 or 0.1.0_rc1")
    if os.geteuid() != 0:
        parser.error("Run on a disposable Linux build host as root (sudo scripts/build.sh ...)")
    if (args.stage in {"packages", "all"} and args.package in {None, ananicy_sources.PACKAGE}
            and not (args.ananicy_inputs or os.environ.get("UFLINUX_ANANICY_INPUTS"))):
        args.ananicy_inputs = Path(args.cache).resolve() / "ananicy-sources"
        try:
            ananicy_sources.resolve(args.ananicy_inputs)
        except RuntimeError as error:
            parser.exit(1, f"{error}\n")
    builder = Builder(args)
    try:
        builder.bootstrap()
        with builder.mounted():
            stages = ["packages", "sign", "image", "verify"]
            if args.device is not None:
                # A device build replaces the ISO: verify_installed() exercises the
                # live media and the installer, neither of which is on a board image.
                stages = ["packages", "sign", "device"]
            for stage in (stages if args.stage == "all" else [args.stage]):
                if stage != "bootstrap":
                    try:
                        getattr(builder, STAGE_METHODS.get(stage, stage))()
                    finally:
                        if args.release and stage in {"sign", "image", "device"}:
                            (builder.root / "var/lib/uflinux/keys" / SIGNING_KEY).unlink(missing_ok=True)
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"uflinux-build: {exc}", file=sys.stderr)
        return 1
    finally:
        if args.release:
            # Verification executes the packaged binary after the release key is gone.
            (builder.root / "var/lib/uflinux/keys" / SIGNING_KEY).unlink(missing_ok=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
