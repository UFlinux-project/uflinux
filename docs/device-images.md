# Device images

Besides the generic live ISOs, UFLinux builds **installed** GPT disk images for
specific machines and boards. A device image writes straight to the disk, SD
card or eMMC, boots to the login screen, and uses an installed root filesystem.
Both XFS volumes share a thin pool that grows with the disk.

Device images are **supplementary**: they are built on tags and attached to the
same release as the ISOs, but a failing or missing image never blocks publication
of the ISOs and the signed APK repository.

## Targets

| Id | Boards | Alpine arch | Kernel | Boot | Root fs | Status |
| --- | --- | --- | --- | --- | --- | --- |
| `pc-xfs` | PCs with a hard drive or SSD | x86_64 | `linux-uflinux-x86_64` | BIOS and UEFI GRUB | XFS | supported |
| `qcs6490` | Arrow Dragon Q6A and similar QCS6490 boards | aarch64 | `linux-uflinux-dragon-q6a` | board UEFI + GRUB | XFS | experimental |
| `rpi` | Raspberry Pi 3, 4 and 5 | aarch64 | `linux-uflinux-rpi` | VideoCore firmware | XFS | supported |
| `spacemit-k1` | SpacemiT K1 boards (Orange Pi RV2, Orange Pi R2S, BananaPi-F3) | riscv64 | `linux-uflinux-orangepi-rv2` | U-Boot distro boot (`extlinux`) | XFS | experimental |
| `vm` | QEMU, KVM and other hypervisors | x86_64, aarch64 | `linux-uflinux-virt-<arch>` | UEFI + GRUB | XFS | supported |

Every kernel in the table is installed as two packages, since each flavour
publishes its modules separately and the kernel depends on them by exact
version; `device_packages()` asks for both, so the rootfs records the pair.

The table, the per-board package list, the root filesystem, the serial console and
the kernel command line come from `config/devices.json`; the optional Nura
repository is pinned in `config/devices.lock.json`. Both files are validated by
`python3 scripts/check.py`, and every package name is checked against the live
Alpine index by `python3 scripts/check-packages.py`.

The `pc-xfs` image supports BIOS and UEFI on x86_64. Both bootloaders load AMD and Intel microcode before the kernel.

Starting with builds after v0.3.2, the PC image ships the stock kernel.
On first boot, Setup checks for supported NVIDIA display adapters using the
ISO installer’s compatibility list. When online it downloads the driver and
adds its kernel to GRUB. Restart to use the driver. The stock kernel remains
available. Offline users and anyone who skips a failed download can install
the driver later under **Settings → NVIDIA Graphics**.

The SpacemiT K1 image uses the Orange Pi RV2 kernel. Its extlinux menu defaults
to graphical first-run setup on the RV2. This entry uses `/dev/mmcblk0p2` as
the SD root filesystem and shows the boot console over HDMI and the debug UART.
The Debug and TTY-only entries use the same SD boot settings. The RV2 entries
keep unused clocks enabled and skip two vendor driver initializers that blocked
boot. This can affect onboard audio and auxiliary processor features.

The menu includes a separate Orange Pi R2S entry. The Banana Pi F3 entry relies
on a firmware-provided device tree. Boot on the F3 is unverified and the kernel
APK does not include an F3 device tree.

Dragon Q6A boots the EFI stub and Q6A device tree from its kernel APK.
The image carries Nura's `dtbloader` EFI driver at `EFI/uflinux/dtbloader.efi`
and starts it from GRUB before loading the board DTB. GRUB applies any advertised
EFI DT fixups. This GRUB path still needs physical board validation.
Raspberry Pi firmware loads the packaged `kernel8.img`, Broadcom device trees,
and overlays from the boot partition.

Device images pin the kernel version in APK world. Updating a prebuilt image
in place requires updating the kernel, its matching initramfs, and any device
trees together on the separate boot partition before rebooting. New images
already contain the corresponding boot files.

## Building one locally

```sh
sudo env APK_REPOSITORY_URL=https://repo.uflinux.org/apk/v3.25/uflinux \
  bash scripts/build.sh --arch aarch64 --version 0.1.0 --device rpi --stage all
```

`--device` is accepted only together with `--stage device` (or `--stage all`) and
only for an architecture the board supports. The stage reuses the ordinary
`bootstrap`, `packages` and `sign` stages, so the packages must already be built
and collected for that architecture (`scripts/merge-packages.py`) exactly as for
an ISO. Each device gets its own work and cache directory below
`.state/device/BOARD` and `.cache/build/device/BOARD`, so kernels and firmware do
not leak into the ISO inputs.

Outputs:

| Path | Contents |
| --- | --- |
| `out/devices/ARCH/uflinux-VERSION-DEVICE-ARCH.img.zst` | Raw GPT disk image, Zstandard level 12 |
| `out/devices/ARCH/…img.zst.sha256` | Checksum sidecar |
| `out/metadata/ARCH/device-DEVICE.json` | Build record: geometry, GUIDs, boot file sizes, installed package list |
| `out/checks/ARCH/device-DEVICE.json` | Verification report for the assembled disk |

## Disk layout and boot

Every image has a GPT with a FAT32 boot partition and an LVM partition.
The PC image includes a BIOS boot partition between them.

| Partition | Start (512 B sectors) | Size | Filesystem |
| --- | --- | --- | --- |
| ESP | 2048 | 1 048 576 (512 MiB) | FAT32, label `UFLINUX` |
| BIOS (PC only) | 1 050 624 | 2048 (1 MiB) | GRUB BIOS boot partition |
| LVM | 1 050 624, or 1 052 672 on PC | remaining space minus alignment | shared XFS root and home |

The builder needs loop devices, device mapper, LVM2, thin-provisioning-tools and xfsprogs.

The disk, partition and FAT volume identifiers are derived from the version, board
id and architecture, so a rebuild produces the same GUIDs. The kernel command line
uses `root=UUID=<ROOT filesystem UUID> rootwait rootfstype=<fs> rootflags=ro`, plus
the CPU mitigation token from `mitigations_policy` in `uflinux-boot-menu`
(`mitigations=off` unless `/etc/uflinux/boot.conf` asks for the kernel's own
choice). GRUB images default to a hidden menu. Settings can restore it.
Raspberry Pi and extlinux images retain firmware-specific recovery entries.
The formatters set the filesystem UUID to the root partition GUID too. Alpine's
initramfs passes root to BusyBox `mount`, which resolves filesystem `UUID=` and
`LABEL=`. The initramfs includes LVM, thin_check and XFS. The ESP carries
the kernel as `boot/vmlinuz` and the initramfs as `boot/initramfs`, plus whatever
the boot scheme needs:

- `efi` — a GRUB fallback EFI executable, `boot/grub/grub.cfg`, and any
  board device tree under `dtbs/`.
- `rpi` — native VideoCore firmware, `config.txt`, and the Standard profile in
  `cmdline.txt`. To change modes, copy `cmdline-debug.txt` or `cmdline-tty.txt`
  into place on the boot partition. Back up the Standard file first.
- `extlinux` — U-Boot loads `extlinux/extlinux.conf` and the selected board tree.
- `pc` — BIOS GRUB embeds its core in a dedicated GPT BIOS boot partition.
  UEFI uses the removable-media fallback executable. Both use the same
  GRUB menu, kernel, microcode, and initramfs on the FAT boot partition.

Nothing mounts that boot partition once the system is up, so Settings →
Performance reaches these files through the root helper, which mounts the
partition for the duration of one rewrite and unmounts it again. Rewriting the
file in place is also why a package upgrade that replaces the kernel does not
undo the recorded choice: no `grub-mkconfig` hook regenerates the entries.
Settings → NVIDIA Graphics takes the same route when it installs the driver's
kernel, since the same reason applies to the kernel files apk leaves in the
unmounted `/boot` of the root filesystem.

The initramfs is generated by `profiles/device-rootfs.sh` with an explicit feature
set including XFS and LVM and an explicit kernel version, rather than through
`update-kernel`, because that helper always passes `--media` and would build the
live ISO's squashfs modloop. The image builder uses the installed kernel's
`/lib/modules/<version>` tree to generate the initramfs. Its compression is
verified against the board's `initramfs_compression` setting (gzip for
`qcs6490`, Zstandard by default). This is independent of the `.img.zst`
compression used to distribute the complete disk image.

mkinitfs collects firmware by scanning the `.ko` files it copies into the
initramfs, so firmware needed by a driver that is **built into** the kernel has
no `.ko` to declare it and would be left out. `qcs6490` hits exactly that: its
QUP I2C driver (`i2c-qcom-geni`) is built in, probes while the initramfs is
still the running system, and asks for `qcom/qcm6490/qupv3fw.elf` before the
root filesystem is mounted — without it the I2C bus feeding the HDMI bridge
never appears and HDMI stays black. A board therefore lists such files in
`initramfs_files` in `config/devices.json`; the profile passes them to mkinitfs
as `custom_files` and fails the build when a listed file is not installed.

The Adreno driver is built in too. The same list includes `a660_sqe.fw`,
`a660_gmu.bin` and the board's `qcom/qcs6490/a660_zap.mbn`, supplied as compressed
`.zst` files. Without early firmware, the kernel can report
`adreno_request_fw: failed to load a660_sqe.fw` before mounting root; rendering
startup may fail even though the text console works. Supplying firmware removes
that known failure, but a successful accelerated graphical session still needs
hardware verification.

An ARM64 initramfs assembled with Alpine mkinitfs 3.14.1, the Q6A module tree
and Alpine's `linux-firmware-qcom-20260519-r0` was inspected on 2026-11-17.
All four configured early firmware files were present under
`usr/lib/firmware`, with `/lib -> usr/lib`, matched the source package bytes,
and passed Zstandard integrity checks. The kernel's embedded configuration
enables `CONFIG_RD_GZIP` and `CONFIG_FW_LOADER_COMPRESS_ZSTD`. The device-tree
ADSP/CDSP firmware paths also resolved in the unpacked root filesystem.
This is archive-level verification of a reconstructed initramfs, not a
successful hardware-loading result or inspection of a flashed disk image.

`tests/test_qcs6490_kernel_inputs.py` can check a generated archive by setting
`UFLINUX_TEST_QCOM_INITRAMFS` to its path and
`UFLINUX_TEST_QCOM_FIRMWARE_APK` to the firmware APK. That check verifies the
ARM64 init binary, firmware contents and compression integrity, rather than
only the filenames in the board configuration. Runtime acceptance by the GPU
and secure firmware must still be checked on the board.

A third check runs the profile's real kernel-preparation section against the
modules of the current release. Set `UFLINUX_TEST_QCOM_MODULES` to the unpacked
contents of `linux-uflinux-dragon-q6a-modules` (the directory, or a tar of it).
The package payload is an ADB stream rather than a tar, so unpack it with the
repository tooling: after `kernel_packages.deflate_package()` has rewritten the
downloaded asset to raw deflate, `apk extract --allow-untrusted --destination
<dir> <apk>` in the build container yields `lib/modules/<version>`.

After unpacking the kernel, the profile always runs `depmod -a <version>`. The
current modules package already ships a usable `modules.dep`, but the profile
does not rely on it: regeneration is what guarantees that the text and binary
indexes describe the tree that is actually installed, so mkinitfs and the
installed modprobe can load prerequisites first. On the checked release the
WireGuard entry lists `libcurve25519`, `udp_tunnel` and `ip6_udp_tunnel`, and
`r8152` lists `mii`.

For the Dragon Q6A, networking support depends on the interface. The USB
RTL8153 Ethernet device (`0bda:8153`) is supported by `r8152`, which is why the
regenerated index matters for it too. The onboard AIC USB Wi-Fi device
(`a69c:8d80`) has no matching driver in the checked module package. Installing
firmware or enabling iwd alone does not supply that missing driver. Onboard
Wi-Fi is not currently supported by this image's selected kernel package.

The same `custom_files` mechanism also carries the boot files of the splash
wrapper. The profile builds the initramfs with `-i aports/uflinux/uflinux-initramfs-init`,
and mkinitfs only *replaces* `/init` with it — it does not copy Alpine's
`/usr/share/mkinitfs/initramfs-init`, which is what the wrapper execs. On the ISO
and the installed system that file arrives through the `uflinux-plymouth` feature,
but a device image deliberately leaves that feature out, so without help the
generated `/init` execs a path that is not in the archive, init exits, and the
kernel panics before the display shows anything. The profile therefore always
appends `usr/share/mkinitfs/initramfs-init` and the two `/usr/libexec/uflinux-*`
helpers the wrapper calls to `custom_files`, and checks that all three are
installed before running mkinitfs.

Being copied into the initramfs is not the same as being loaded. The `kms`
feature pulls in everything under `kernel/drivers/gpu`, but `initramfs-init`
only probes what the kernel command line, its own built-in list, and
`/etc/modules` name, and this kernel has no `simpledrm` to fall back on. On
`qcs6490` the whole HDMI chain is loadable modules — the Dragon Q6A's bridge is
described in the device tree as `radxa,ra620`, which the generic `simple-bridge`
driver claims — so nothing brings up a display until something asks for them,
and `mdev` only handles devices registered after the initramfs starts. A board
lists such drivers in `initramfs_modules`; the profile writes them to
`/etc/modules` (which no package owns), adds that file to `custom_files`, and
checks it exists before running mkinitfs. The installed system loads the same
set later through the ordinary module cold-plug.

## Package sources

While an image is built, its rootfs reads packages from the signed repository that
the `sign` stage just produced, copied into the rootfs as `/repo`, together with
Alpine and the apps repository. The published Pages URL is not used at build time,
because it only lists an architecture after a release has been published. That copy
is a build artefact and is excluded from the image; the shipped
`/etc/apk/repositories` lists the published UFLinux repository, Alpine and the apps
repository, so `apk update` on the board works as soon as the release is public.

The device stage verifies the signed repository index and selects the required
application packages. The installed system uses the shared UFLinux P-384 key
and the Zstandard-enabled package manager supplied with the image.

The Q6A image fetches and unpacks `dtbloader` from the pinned Nura suite.
Keeping Nura outside the configured repositories avoids its conflicting
`postmarketos-mkinitfs` provider. The kernel and its modules package are both
installed from the signed UFlinux kernel index and are recorded in the APK
database; the modules are what `/lib/modules/<version>` and the `depmod` run
below operate on.

## First boot

The rootfs snapshot excludes build-time `/dev`, `/proc`, `/sys` and `/run`
contents, but recreates those directories empty with mode 0755 before formatting
the image. They must already exist when the initramfs mounts root read-only:
Alpine moves its runtime mounts there before `switch_root`, and cannot create
missing directories on a read-only filesystem. Without them, OpenRC loses its
device nodes and kernel interfaces, and udev, gettys and the greeter fail.

After mounting both filesystems, the OpenRC service `uflinux-device` checks for
additional space on every boot. On images and whole-disk installations it expands
the final partition, physical volume, shared thin pool, both logical volumes and
both XFS filesystems. It retries incomplete expansion on reboot. Prepared layouts
stay under administrator control.

Check physical usage with `doas lvs -o vg_name,lv_name,lv_size,data_percent,metadata_percent`.
The two free-space figures from `df` overlap. Settings shows the shared capacity.
At 80% and 90% usage, check the system log and free space. At 95%, managed pools
can use an emergency reserve of 2% (up to 2 GiB). A full pool can interrupt writes
to both filesystems. Delete unnecessary files and run `doas fstrim /` and
`doas fstrim /home` to return unused blocks. If expansion fails, check the disk
layout and run `doas rc-service uflinux-device restart` after correcting the cause.

Device images also enable `uflinux-zram`, which sizes compressed swap from the
memory the board actually has and picks the compressor from its CPU. MMC, USB and removable roots skip disk swap by default. See
[memory compression](memory-compression.md).

### Create your account

On first boot, [UFlinux Setup](first-boot.md) opens before sign-in. Choose the language,
regional formats, keyboard and time zone. You can connect to Wi-Fi or Ethernet
or continue offline. Create your administrator account and choose optional
software. Select **Finish setup**, then **Get Started** to open your desktop.
Use your new password for subsequent sign-ins, `sudo` and `doas`.

Without a display, use the board's serial console (`ttyMSM0`, `ttyAMA0` or
`ttyS0` at 115200 8n1) or switch to `tty2` for text setup. Press F2 or Ctrl-N
to advance and F3 to go back. Only one console can proceed beyond Welcome at
a time. Completing setup here opens your console session once. Later boots use
the normal login prompt. The live ISO credentials apply only to live media.

The shared desktop package installs `util-linux-login`, whose PAM-enabled
`/bin/login` replaces the BusyBox login applet. Alpine's PAM `base-session`
opens an elogind session and provides `XDG_RUNTIME_DIR` for a fresh local TTY
login. With D-Bus and elogind running, log in with your new account, stop greetd if needed,
and run `uflinux-session` without sudo. Installing the login package while
already logged in requires logging out and back in; it does not retrofit the
current shell's session. Do not replace this with a shared runtime directory
or a manually exported `/tmp` path.

## Writing an image

```sh
zstd -d < uflinux-0.1.0-rpi-aarch64.img.zst | sudo dd of=/dev/sdX bs=8M oflag=direct status=progress
sync
```

The uncompressed image is 6144 MiB, so any larger card, eMMC
or disk works. Verify the checksum sidecar and the
GitHub attestation first:

```sh
sha256sum -c uflinux-0.1.0-rpi-aarch64.img.zst.sha256
gh attestation verify uflinux-0.1.0-rpi-aarch64.img.zst --repo OWNER/REPO
```

## Continuous integration

`device-images` is a matrix job that runs only on version tags (and on manual runs
with full matrix and **Build device images**, or the two-PC test). It reuses
the signed packages and application snapshot from the ISO job and assembles
one image per board/architecture pair,
with at most four at a time. Experimental entries use `continue-on-error`, so their
logs and artifacts are published without failing the release.

`device-assets` runs after `publish` and uploads the images, their checksums and
their build attestations to the already-published release. Failures are visible in Actions and leave the ISO release available.
For rejected images, follow the complete download links in the release notes.

## Status of the evidence

The device stage has unit tests for the geometry, identifiers, package set, boot
configuration contract and the post-build disk verification, and every package name
is checked against the live Alpine and Nura indexes. The `qcs6490` image has
been booted on an Arrow Dragon Q6A from a USB stick: the board's firmware reaches
`systemd-boot` and the entry loads, but with Alpine's `linux-lts` the HDMI output
stayed black, which is what prompted the switch to the Nura mainline kernel. The
Orange Pi RV2 has reached the text and graphical first-run wizards on physical
hardware with the SD boot workarounds and a non-BOLT musl loader. The board remains
experimental while those settings are verified on fresh release images. The
device images are separate from the QEMU ISO boot tests.
