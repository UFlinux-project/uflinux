# UFLinux

A minimal Alpine Linux desktop with labwc and a Windows 10-inspired taskbar built in
plain GTK4. The initial source baseline is Alpine **3.25.0**.

The repository builds Alpine packages and ISO images for `x86_64`, `aarch64`,
`ppc64le`, and `riscv64`.
On release tags it additionally builds installed disk images for four device
targets: Dragon Q6A-class QCOM boards, Raspberry Pi 3–5, SpacemiT K1 boards such
as the Orange Pi RV2, and virtual machines.
The [startup animation](docs/bootsplash.md) uses the simplified leaf logo from [uflinux.org](https://uflinux.org/).

```sh
python3 scripts/check.py
sudo env APK_REPOSITORY_URL=https://repo.uflinux.org/apk/v3.25/uflinux \
  bash scripts/build.sh --arch x86_64 --version 0.1.0 --outdir out
```

`APK_REPOSITORY_URL` is optional: builds default to the custom Pages domain
`https://repo.uflinux.org/apk/v3.25/uflinux` for this repository (forks derive
a `github.io` URL from `GITHUB_REPOSITORY`).

Images additionally subscribe to UFLinux's apps repository
`https://apps-repo.uflinux.org/`, which publishes the desktop's own software —
`uflinux-files`, the software centre `uflinux-software`, the hardware inspector
`uflinux-hardinfo2` and the system monitor `mission-center` — and installs it by
default on the four architectures it indexes. It has its own signing key and
its own pins in `config/sources.lock.json` (see `docs/building.md`).

Run privileged builds on a disposable Linux host. Other architectures require
QEMU binfmt registration. Local builds use development signing keys unless
`--release` and the release signing secrets are supplied. Add
`--device rpi --stage all` (or `qcs6490`, `spacemit-k1`, `vm`) to build an
installed board image instead of an ISO.

GitHub Actions compiles packages without release secrets, signs and assembles
images in separate jobs, checks the desktop, boots the x86_64 ISO in QEMU in both
BIOS and UEFI mode, installs onto preformatted XFS, and reboots from the installed
disk. Tagged releases publish only after the full package matrix and both x86_64
boot tests pass. Device disk images are built on tags as a
supplementary artifact and cannot block a release. A configured test is not evidence of a
successful run: use the workflow results and attached build records to determine
which architectures have actually passed.

The desktop includes Ptyxis, UFLinux Files, the UFLinux Software centre, Hardinfo2, Mission Center, Loupe, htop, Mako, Transmission, Celluloid, GNOME Disks, File Roller,
and ConnMan with iwd, PipeWire with
pipewire-pulse, WirePlumber, and UFLinux Settings in Rust and plain GTK4. ConnMan's
SNTP client handles time synchronization. The taskbar opens a combined quick-settings
flyout with Wi-Fi, Ethernet, Bluetooth and WireGuard VPN tabs, and separate Output and
Input audio tabs. Mako shows GNOME-like notification cards above the clock at the bottom
right, and the clock opens a calendar with a notification centre. Taskbar buttons can be
pinned, reordered by dragging and previewed on hover, and a first session starts with the
web browser, Files and Software pinned, in that order. Print Screen opens a GNOME-style screenshot and recording tool that saves WebP
images to your Pictures folder, copies them to the clipboard and records video through a
patched GPU screen recorder; only the Settings tab for it is always available, the capture
tool itself runs on demand. GTK3 and GTK4 apps use Alpine’s adw-gtk3 dark theme.
Every image installs Alpine's Firefox ESR as its web browser: the UFLinux web
browser is the desktop's own, but the apps repository builds it for `x86_64` and
`aarch64` alone, so Firefox ESR, which Alpine publishes for all four target
architectures, stands in until that gap closes. Alpine's uBlock Origin xpi fits only
`/usr/lib/firefox`, so no ad blocker is installed for now; the UFLinux browser brings its
own as `uflinux-webbrowser-ublock`.
Firefox uses a streamlined toolbar with horizontal tabs and a hidden
bookmarks bar; users can change these defaults.
Settings offers TLP Power saver, Balanced and Performance modes. Physical
power-button actions are configured in Settings and handled by BusyBox acpid.
Printing and scanning (CUPS, SANE and GNOME Document Scanner) ship installed but
disabled: the Printing page's single switch starts the services, grants the
account printer and scanner device access and reveals the scanner app, and
nothing runs until it is turned on.
All live ISOs and board/VM disk images provide **user / user**, with
password-authenticated `sudo` and `doas` access and the UFLinux graphical session.
The live ISO also retains **live / live**, with passwordless local `doas`; root is locked
and SSH is disabled. Installation creates a new password-protected user and does
not copy the live account or its autologin settings.

Installation uses an existing **XFS `/`** and a separate `/boot`: a **FAT32 ESP**
for UEFI, or **ext4** for native BIOS and other non-UEFI boot. The installer does not partition
or format disks. Architecture boot requirements still apply. Board images skip the
installer entirely: they are written to the whole SD card or eMMC and carry their
own bootloader, kernel and root partition.

- [GitHub setup and publishing](docs/github.md)
- [This repository’s signing and Pages setup](docs/github-setup.md)
- [Build stages, outputs, and source verification](docs/building.md)
- [Parallel package build validation](docs/parallel-build-validation.md)
- [Boot-image compression](docs/compression.md)
- [Memory compression (zram and zswap)](docs/memory-compression.md)
- [Optimization audit](docs/optimization-audit.md)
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
