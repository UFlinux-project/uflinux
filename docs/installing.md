# Installation

Boot a matching ISO using firmware supported for that architecture. The desktop
logs in as `live`; serial consoles use **live / live**. The account can run `doas`
without a password. Use the taskbar Network menu or Settings → Network to
configure ConnMan+iwd networking. `connmanctl` is available on the console.
Board images for Raspberry Pi, QCOM, SpacemiT K1 and virtual machines skip this
page entirely: they are written to the whole disk and already installed, see
[device images](device-images.md).
The live desktop and its core packages boot from the media without a network.
The live image and installed system include Alpine’s `linux-firmware` collection
except the Snapdragon-only `linux-firmware-qcom`, which only ships in the Arrow
Dragon Q6A device image; see [the firmware list](../config/firmware-packages.txt).
Installation
uses the signed media repository by default. Add
`--online` to allow official Alpine mirrors for packages absent from the media.

An installation needs memory as well as disk. The live session holds the packages
it is installing in its own memory, on the target's behalf, and a desktop is well
over a gigabyte of them; the target only receives the files at the end of each
package. 4 GiB is enough to install x86_64, and the same set costs more where the
binaries are larger: a PowerPC installation stopped inside the icon theme with `No
space left on device' on a target that still had 19 GiB free, because the media had
run out of memory rather than the disk of room. 8 GiB installs anywhere.

The graphical installer opens automatically in the live desktop. You can also open
**Install UFLinux** from the application menu. Choose a language, keyboard, source,
disk, account and time zone, then review the proposed changes. Nothing is written
to the target until you acknowledge the changes and select **Install**. Network
configuration is managed separately through Settings before starting an online
installation.

The guided option erases the whole selected disk and creates an XFS root and a 1 GiB
boot filesystem. On PowerPC it also creates a PReP partition. The prepared option
uses an existing empty XFS root and a compatible boot partition on the same disk;
it does not format or repartition them, but boot files and bootloader sectors may
be replaced. The GUI excludes mounted, in-use and live-media disks. DASD and
board-specific U-Boot layouts are not supported. Closing the window during an
installation hides it; reopen **Install UFLinux** to see its progress.

## Command-line installation

For the CLI installer, prepare and mount the partitions yourself. Formatting
commands destroy data; the CLI installer intentionally does not run them.

Required layout:

- `/mnt`: a writable, empty XFS filesystem, normally at least 8 GiB for use. The
  VM smokes record how much an installed root actually occupies, per
  architecture, in `installed_root_used_mib`.
- UEFI: a FAT32 EFI system partition mounted at `/mnt/boot`; 1 GiB is a practical default.
- BIOS: FAT32 at `/mnt/boot` and a separate 1 MiB BIOS boot partition on GPT. MBR disks need 1 MiB before the first partition.
- PowerPC: a separate ext4 filesystem at `/mnt/boot` and a PReP partition.
- BIOS on GPT: set the `LegacyBIOSBootable` attribute on the `/boot` partition.
- BIOS on MBR: use a primary partition for `/boot` and set its bootable (active) flag.
  It must be the only partition with that flag.
- PowerPC: an existing PReP boot partition in addition to root and `/boot`.

The installer accepts only an empty root, apart from `boot` and `lost+found`.
Existing boot files may be replaced, and BIOS/PReP boot sectors are written on the
explicitly selected boot disk. This does not promise preservation of another
distribution's bootloader. Other mounted filesystems and unrelated partitions
are not selected for formatting or repartitioning.

```sh
doas uflinux-install --target /mnt --user alice --dry-run
# For BIOS or PowerPC, also supply the whole boot disk:
doas uflinux-install --target /mnt --user alice --boot-disk /dev/sda --dry-run
```

After checking the displayed devices, run the corresponding command without
`--dry-run`. Type the confirmation containing the root filesystem UUID, then
choose and repeat a password of at least eight characters. Optional flags:
`--hostname NAME`, and `--boot-mode uefi|bios|native|auto`. Use `bios` for
x86_64 legacy BIOS and `native` for PowerPC firmware.

The live ISO and fresh installation use the matching UFlinux project kernel
on x86_64 and aarch64. The generic riscv64 and ppc64le ISOs and installers use
Alpine's `linux-lts`. The SpacemiT K1 device image uses the Orange Pi RV2
kernel. Each ISO includes its kernel package, with the modules package the
kernel depends on, for offline installations.

While installing from media, the installer temporarily selects its package
repositories and restores the live repository file on success or failure. The
installed system receives the full stable update repository list. Concurrent
installations are rejected with a lock; `--dry-run` does not change repositories.

UEFI is detected from the running firmware by default. ARM and RISC-V
installations in this version require UEFI; board-specific U-Boot and Raspberry Pi
installation are outside this ISO installer. An ESP must be FAT32 and have the EFI system partition type. The installer
registers UFLinux in UEFI firmware as well as installing its fallback boot path.

Alpine's `setup-disk` receives a clean overlay, writes UUID-based mounts and XFS
initramfs configuration, and installs the appropriate bootloader. UEFI uses
GRUB with its kernel and initramfs directly on the ESP, so package updates
update the files that firmware will actually boot. The installed
system gets a new regular user, password-authenticated `doas`, locked root, and a
a ReGreet login using the adw-gtk3 dark theme. ReGreet starts the UFLinux desktop directly without a session selector. Live credentials, live autologin, and live-only services are
excluded. If installation fails, do not boot the partial target; inspect the
reported failure and clean/reprepare the target before retrying.

The installed initramfs includes the graphics drivers active during installation
and their dependencies, limiting the firmware needed for early graphics. Other
drivers and the rest of the firmware collection remain available after the root filesystem
mounts. If the graphics hardware changes, the system may use the firmware
framebuffer during early boot; reinstalling or updating
`/etc/mkinitfs/features.d/uflinux-graphics.modules` and rebuilding the initramfs
restores early loading for the new graphics driver.

Unmount target filesystems and remove the live media before booting the installed
system. Reconnect through Settings if Wi-Fi credentials are needed; live network secrets are
not copied by the installer.

## Updates and configuration

The installed repository list contains UFLinux's signed custom repository, the
matching Alpine stable `main` and `community` repositories, and UFLinux's apps
repository (`https://apps-repo.uflinux.org/`, which publishes the desktop's own
software and is signed by its own `uflinux3.ec384.pub` key that
`uflinux-release` installs).

```sh
doas apk update
doas apk upgrade
```

Do not mix edge packages or another Alpine release branch into this system. A
branch upgrade requires an explicitly tested UFLinux release for the new branch.
Review `.apk-new` files after upgrades if you have edited system defaults.

The shell prompt is one of those defaults: `/etc/profile.d/30-uflinux-prompt.sh`
sets it for every account, and a personal `~/.profile` or `~/.ashrc` overrides it.

Use `~/.config/labwc/` for personal compositor overrides. Defaults live in
`/etc/xdg`. The desktop shell uses its packaged defaults when user files are absent. The Power icon
shows battery status where available and a bolt on desktops. Super+Space opens the
launcher; Super+Enter opens a terminal; Super+E opens files; Super+D shows the
desktop. Super+I opens Settings; the taskbar has separate Network, Sound and Power menus.
Print Screen opens the screenshot and recording tool, and Shift or Ctrl plus Print Screen
starts a screen recording. Audio and brightness hotkeys use the same settings backend.

To roll back a custom package, inspect the retained versions with `apk policy`,
then explicitly select the matching older package and dependency versions. For
larger rollbacks, use the immutable signed repository snapshot from that UFLinux
release. Installed XFS roots have no automatic filesystem snapshots.


An installed machine shows no boot menu at all: the firmware hands over, the
kernel starts, and the startup animation is the first thing drawn. The entries
still exist — Standard (Plymouth and desktop), Debug (verbose startup and
desktop), and TTY only (local and serial login), plus Firmware Settings on
compatible UEFI systems — and `Show the boot menu` in Settings → Performance,
or `doas uflinux-settingsctl boot-menu show`, lists them for five seconds on the
next restart. Hiding them again is what makes the boot flickerless, since GRUB
then loads no font, video driver or theme on the way.

Memtest86+ is a feature of the installation media rather than of an installed
machine: the media always shows its menu, because a machine that has not been
installed yet is the one worth testing the memory of.
[Memtest86+ source](https://memtest.org/download/v9.10/mt86plus_9.10.src.zip)

Every entry also carries `mitigations=off`, UFLinux's default, which trades
speculative-execution workarounds for speed. Turn the workarounds back on in
Settings → Performance, or with `doas uflinux-settingsctl mitigations on`; either
way the choice is recorded in `/etc/uflinux/boot.conf`, the boot entries are
rewritten at once, and the new setting applies on the next restart. Reinstalling
keeps the choices already recorded in the target. See
[Settings](settings.md#cpu-vulnerability-mitigations) for what each state means.
