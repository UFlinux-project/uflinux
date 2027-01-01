# UFLinux

A minimal Alpine Linux desktop with a [libmutter compositor](docs/compositor.md) and [five desktop layouts](docs/themes.md) built in
GTK4 with independent libadwaita quick settings. The initial source baseline is Alpine **3.25.0**.

The repository builds Alpine packages and ISO images for `x86_64`, `aarch64`,
`ppc64le`, and `riscv64`.
On release tags it also builds installed disk images for six targets. They cover
x86_64 PCs with XFS on thin LVM, Dragon Q6A-class boards, Raspberry Pi 3–5,
SpacemiT K1 boards, and virtual machines.
The [startup animation](docs/bootsplash.md) uses the simplified leaf logo from [uflinux.org](https://uflinux.org/).

```sh
python3 scripts/check.py
sudo env APK_REPOSITORY_URL=https://repo.uflinux.org/apk/v3.25/uflinux \
  bash scripts/build.sh --arch x86_64 --version 0.1.0 --outdir out
```

Existing installations need the new P-384 key and Zstandard-enabled apk-tools. Follow the [verified installation and upgrade guide](https://github.com/UFlinux-project/uflinux/blob/main/docs/apkv3.md) before using this feed, or install a fresh image.

UFLinux publishes applications, system packages, GPU drivers and kernels together.
Keep the Alpine 3.25 main and community entries. On an existing 3.25 system,
replace all previous UFLinux entries in `/etc/apk/repositories` and
`/etc/apk/repositories.d/*.list` with this single line.

```text
v3 https://repo.uflinux.org/apk/v3.25/uflinux
```

Check the signing keys in `/etc/apk/keys` against the distribution source before
running `doas apk update` and `doas apk upgrade`. The signed index for each
architecture is `Packages.adb`. Old repository addresses have no redirects.

Run privileged builds on a disposable Linux host. Other architectures require
QEMU binfmt registration. Local builds use development signing keys unless
`--release` and the release signing secrets are supplied. Add
`--device rpi --stage all` (or `qcs6490`, `spacemit-k1`, `vm`) to build an
installed board image instead of an ISO.

GitHub Actions compiles packages without release secrets, signs and assembles
images in separate jobs, checks the desktop, boots the x86_64 ISO in QEMU in both
BIOS and UEFI mode, installs onto preformatted XFS, and reboots from the installed
disk. Tagged releases require the full package matrix and the configured ISO
boot and installation jobs on all four architectures. Device disk images are built on tags as a
supplementary artifact and cannot block a release. A configured test is not evidence of a
successful run: use the workflow results and attached build records to determine
which architectures have actually passed.

The desktop includes Ptyxis, UFLinux Files, the UFLinux Software centre,
Hardinfo2, Mission Center, Loupe, htop, Fragments, Celluloid, GNOME Disks,
File Roller, GNOME Text Editor, GNOME Snapshot, GNOME Calculator, GNOME Characters,
GNOME Fonts, Amberol, GNOME Papers, ConnMan with iwd,
PipeWire with pipewire-pulse, WirePlumber, and UFLinux Settings in Rust with libadwaita. ConnMan's
SNTP client handles time synchronization. The taskbar has dedicated Network, Sound and Power menus.
[Bluetooth](docs/bluetooth.md) appears on systems with a radio and starts off
on new installations. Its menu includes pairing and connected device controls. The desktop shows notification cards above the clock at the bottom
right, and the clock opens a calendar with a notification centre. Taskbar buttons can be
pinned, reordered by dragging and previewed on hover, and a first session starts with the
web browser, Files and Software pinned, in that order. Print Screen opens a GNOME-style screenshot and recording tool that saves WebP
images to your Pictures folder, copies them to the clipboard and records video through a
patched GPU screen recorder; only the Settings tab for it is always available, the capture
tool itself runs on demand. GTK3 and GTK4 apps use Alpine’s adw-gtk3 dark theme.
Select **Email client** in the [installer](docs/installing.md#software-suites)
or first-boot setup to download Hylki for mail and calendar. Existing installations
keep it when upgrading.

Every image installs the UFLinux web browser as its web browser: the apps
repository indexes it for all four target architectures. It carries its own
uBlock Origin as `uflinux-webbrowser-ublock`, and a codec filter that tells a web
page only what the machine can really decode, so no separate ad blocker package is
asked for.
Firefox uses a streamlined toolbar with horizontal tabs and a hidden
bookmarks bar. Open **Key Rack** from Start to manage saved passwords and
app secrets. oo7 unlocks the Login keyring on password sign-in through the
local greeter, RDP or Moonlight. The Chromium-based UFLinux Web Browser and
Alpine Chromium use it by default. If you have multiple desktops open under
one account, the first desktop owns the keyring until it signs out. After that,
another desktop can open it and may prompt for its password.
Settings offers TLP Power saver, Balanced and Performance modes. Physical
power-button actions are configured in Settings and handled by BusyBox acpid.
Printing and scanning (CUPS, SANE and GNOME Document Scanner) ship installed but
disabled: the Printing page's single switch starts the services, grants the
account printer and scanner device access and reveals the scanner app, and
nothing runs until it is turned on.
Boot **Standard** on a live ISO to open the [installer](docs/installing.md)
directly. Choose **Install UFlinux** to install without starting the desktop, or
**Try UFlinux** to open the desktop and explore the system. The application menu
lets you reopen the installer in a window while your other apps stay open.

Live ISOs provide **live / live** with passwordless local `doas` and **user / user**
with password-authenticated `sudo` and `doas`. Root is locked and SSH is disabled.
Preinstalled PC, board and VM images open [UFlinux Setup](docs/first-boot.md) on first boot.
Create your own administrator account on the display or a local or serial console.
Choose **OEM installation** on the ISO to prepare a computer for someone else
with the same first-boot experience. Ordinary installations create the account
during installation.

The graphical and text installers erase the selected disk. The CLI accepts prepared volumes.
Use XFS on thin LVM for root and home, with a separate FAT32 boot partition for UEFI or
x86 BIOS. Native POWER uses ext4 for boot. See the [installation guide](docs/installing.md)
for additional boot partitions. Board images overwrite the whole target device.

- [GitHub setup and publishing](docs/github.md)
- [This repository’s signing and SFTP setup](docs/github-setup.md)
- [Build stages, outputs, and source verification](docs/building.md)
- [Parallel package build validation](docs/parallel-build-validation.md)
- [Boot-image compression](docs/compression.md)
- [Memory compression (zram and zswap)](docs/memory-compression.md)
- [Optimization audit](docs/optimization-audit.md)
- [Desktop frame pacing and resource usage plan](docs/desktop-smoothness-plan.md)
- [Installation and updates](docs/installing.md)
- [Device disk images for boards and virtual machines](docs/device-images.md)
- [Architecture coverage and validation](docs/architectures.md)
- [Initial local validation results](docs/validation.md)
- [Unified desktop prototype measurements](docs/desktop-prototype-validation.md)
- [Settings architecture, controls and resource targets](docs/settings.md)
- [Settings validation results](docs/settings-validation.md)
- [Start menu controls](docs/start-menu.md)
- [Start menu validation](docs/start-menu-validation.md)
- [Physical hardware validation and evidence](docs/hardware-validation.md)
- [Original UFLinux artwork and attribution](docs/artwork.md)
- [Maintenance, signing, and key rotation](docs/maintenance.md)

UFLinux scripts, Settings and configuration use GPL-3.0-only, matching this
repository’s license. The simplified UFLinux logo comes from uflinux.org; see the artwork notice for provenance.
Wallpapers retain their CC BY-SA 3.0 or CC0 licenses; Papirus is supplied by Alpine.
Vendored files and distributed packages retain their upstream licenses and
attribution. See the artwork guide and the ISO APK inventory.
