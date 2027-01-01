# Installation

Boot a matching ISO using firmware supported for that architecture. Choose **Try or install UFlinux**
to launch the graphical installer as `live`. Serial consoles use **live / live**.
The account can run `doas` without a password. Use the network button in the
installer toolbar to configure ConnMan and iwd. On the desktop, use the taskbar
or Settings → Network. `connmanctl` is available on the console.

Board images for Raspberry Pi, QCOM, SpacemiT K1 and virtual machines skip this
page entirely: they are written to the whole disk and already installed, see
[device images](device-images.md).
The live desktop and its core packages boot from the media without a network.
The live image and installed system include Alpine’s `linux-firmware` collection
except the Snapdragon-only `linux-firmware-qcom`, which only ships in the Arrow
Dragon Q6A device image, together with the `linux-firmware-nouveau` package the
apps repository extracts from NVIDIA's driver so that video decoding works on a
Tesla, Fermi or Kepler card out of the box; see
[the firmware list](../config/firmware-packages.txt).
The installer always uses the signed repository on the installation media for
the base system. If the media repository is missing, installation stops.

The Network step follows the time zone in the graphical boot session. It uses
the Settings Network page, including hidden and enterprise Wi-Fi, manual
addressing, additional routes and WireGuard. Use **Continue offline** to skip
networking. The toolbar also lets you reconnect before confirming installation.
When the installer runs on the live desktop, its toolbar opens Settings →
Network. Use **Check again** to refresh software availability.

An installation needs room for the packages twice: once as the `.apk` copies that
apk keeps in its cache, and once as the installed files. The installer pins that
cache to the target and clears the copies when it finishes. Live ISOs read a compressed desktop from the boot medium and keep
changes in RAM. Leave the medium attached until shutdown. Changes disappear
on reboot. Keep 8 GiB available for the full installer and signed APK recovery
path. PowerPC uses the Adwaita icon
theme by default.

## Installer package

The live image includes `uflinux-install`. This single APK provides the
graphical installer (`uflinux-installer`), text installer (`uflinux-installer-tui`),
privileged backend and mounted-target CLI (`uflinux-install`). The commands and
arguments are unchanged. The former `uflinux-installer`, `uflinux-installer-ui`,
`uflinux-installer-tui` and `uflinux-installer-backend` package names resolve
to this APK. Use `uflinux-install` in new package lists.

The installed system omits the live installer. OEM installations and device
images use the separate [first-boot package](first-boot.md).

## Desktop defaults

Live sessions skip unattended update checks and notifications. Use Refresh in
Software to check manually. New accounts and live sessions receive sample
photos, music, a video and nine file templates in their configured XDG folders.
Existing accounts are left alone. See `/usr/share/licenses/uflinux-defaults/samples-NOTICE`
for credits and redistribution terms. The first launch of Amberol from the
menu loads Music unless a playlist already exists or a file was opened first.

## Graphical live session

The welcome screen offers **Install UFlinux**, **Try UFlinux** and
**OEM installation**. Select a language and keyboard before continuing.
The keyboard layout takes effect immediately in the live installer. Test it on
the regional settings page. Changing layouts clears the account password and
its confirmation. Your other choices stay in the wizard.

The live greetd initial session runs `uflinux-live-session` from the
`uflinux-live` package. It starts `uflinux-installer --live-session` under `uflinux-compositor`
on a private D-Bus session. The compositor signals [Plymouth](bootsplash.md)
after presenting the installer. The desktop, panel and audio services start only when
requested. If graphics initialization fails, the launcher tries software
rendering before falling back to the desktop.

**Try UFlinux** and **Continue live session** close the setup compositor and open the desktop in
the same login. Language, region and keyboard choices apply to the temporary
live account. Reopen **Install UFlinux** from the application menu to install
in a window. The desktop stays running. The BIOS and UEFI VM checks record
startup times, live process lists, proportional memory use and idle CPU usage
in `live-session.json`. These measurements cover the live user's processes.
The boot time includes waiting for the serial login and splash handoff.
The UEFI test also drives the graphical installer through its accessibility
interface, boots the newly installed disk and signs in as the new user.

## Text installer

From the ISO boot menu, choose **Text installer** (`t`) to open the
installer on the attached monitor and the configured serial console. On the
installer's welcome screen, choose **Open Live Shell** to use an interactive shell
as `live` on that console.
Exiting the shell or installer returns that console to its live login prompt.

You can also run `uflinux-installer-tui` from a local or serial console.

In the terminal, use Up and Down to move between controls, Left and Right to
change a choice or browse drives, and Enter or Space to activate the focused
control. Use the on-screen Back and Next controls or the shortcuts F3 and F2.
Alt+1 through Alt+7 jumps to a step you have reached. Enter opens a text field
and Tab leaves it; a field that opens with a suggestion, like the computer name,
keeps what you type after it, so Ctrl-U clears the field first. The installation
log stays visible during the install. Use Up and Down to scroll it during
progress.

After creating your account in the graphical installer, leave **Use defaults** on
for dark mode with the UFlinux layout and theme. Turn it off to choose a
[desktop layout, palette and light or dark mode](themes.md).
The session applies these choices on first login. Existing saved preferences take precedence.

## Software suites

Choose the language, keyboard, time zone, drive and account. On **Software
suites**, select any combination or leave everything unchecked. The installer
downloads these optional packages after installing the base system.

| Suite | Software |
| --- | --- |
| Photography & Design | PhotoCraft, LightCraft and VectorCraft |
| Layout and Publishing | DesignCraft, FigCraft and PDFCraft |
| Video, Animation and Audio | FilmCraft, AniCraft, EffectCraft, SoundCraft, LoopCraft and OBS Studio |
| 3D CAD and Fabrication | CADCraft, SolidCraft, StencilCraft, TextureCraft, MaterialCraft and Blender |
| Office and Productivity | WordCraft, GridCraft, DeckCraft and NoteCraft |
| Email client | Hylki for email and calendar |
| Development | GNOME Builder, Git, GCC, G++, Make and other build tools |
| HTPC | Kodi for Wayland |
| Compatibility | UFlinux Bridge for Windows programs and Debian containers on all four architectures |
| Gaming | Steam and Discord from Flathub, installed system-wide on x86_64 only |
| Virtualization | Virtual Machine Manager, libvirt and native QEMU/KVM tools |

The APK suites use packages from UFlinux and Alpine. OBS Studio and Blender
are included on x86_64, aarch64 and ppc64le. The Gaming download estimate
allows about 1.5 GiB for Steam, Discord and typical shared runtimes on a fresh
installation. The actual download depends on the runtimes already installed
and the graphics driver.
Virtualization enables libvirtd and adds the new account to the libvirt group.
KVM acceleration requires hardware and kernel support. Download sizes are
approximate and shared dependencies can reduce the total.

On x86_64 with an internet connection, the installer also downloads the UFlinux
NVIDIA packages if every NVIDIA graphics card supports the open kernel modules
(Turing, including GTX 16 and RTX 20, or newer). Review shows the driver plan.
The NVIDIA kernel boots by default. Choose **Advanced options** in GRUB to
start the standard kernel. An offline installation keeps the stock kernel. You can install the
driver later in Settings. Mixed supported and older NVIDIA cards stay on the
stock driver.

The progress bar tracks installation stages and available package counts.
If a download fails, retry it or skip that item and finish installing.
In the terminal, press R to retry or S to skip.

Review the proposed changes. Nothing is written to the selected drive until you
acknowledge the changes and select **Install**. A review is of the drive itself
— its node, size and hardware identifiers — so a partition that gets formatted
or mounted while the review is on screen does not invalidate it, and installing
stops only if the drive is replaced or resized. Which partitions and filesystems
to write to is verified again at the moment of writing.

Guided installation erases the entire selected disk. The installer creates a 1 GiB boot
filesystem and two XFS logical volumes for `/` and `/home` in one LVM thin pool.
Both draw from the same physical capacity as files are written. There is no fixed split.
Guided installation accepts disks from 9,544 MiB through 32 TiB. The minimum
allows at least 8 GiB for the root volume after boot partitions, alignment,
thin-pool metadata, its repair spare and emergency reserves. The pool keeps about 2% of
the volume group (up to 2 GiB) in reserve for emergencies. Each filesystem
reports its own virtual capacity. Check Settings for shared free space.
Back up your home directory before reinstalling. The installer erases both volumes.

The installers exclude mounted, in-use, read-only, and live-media drives.
Before erasing, the installer also rejects incomplete LVM volume groups and
groups spanning other disks, even when their logical volumes are inactive.
Choose an account name that is free on the installed system. Alpine and
service accounts such as `guest`, `mail` and `messagebus` are reserved.

DASD and board-specific U-Boot layouts are outside the ISO installer. During installation the
dedicated session keeps progress visible and disables its power menu. On the
desktop, closing the installer temporarily hides it. Reopen **Install UFlinux**
to see its progress.

## OEM installation and first boot

Choose **OEM installation** on the graphical or text welcome screen to prepare a
computer for another person. Select the target disk, review the disk changes
and confirm installation. Choose **Shut Down** and remove the installation
media before handing over the computer. The mounted-target CLI accepts `--oem`
in place of `--user`. Leave out `--hostname` and `--suite`.

On the next boot, **UFlinux Setup** asks the owner to choose language, region,
keyboard, time zone and networking, create an administrator account and select
optional software. The system is already installed. No disk selection is needed.
You can finish offline or retry or skip a failed download. **Get Started** opens
the desktop once. Later logins require the new password.

The same [first-boot setup](first-boot.md) runs on new [device images](device-images.md). Text setup is
available on tty2 and the serial console. Return to Welcome to switch consoles.
An interrupted setup runs again on the next boot. Re-enter your choices and
use the same username if account creation started. Completed software suites
are retained. Updates and ordinary installations keep their existing login flow.

## Command-line installation

For the CLI installer, prepare and mount the partitions yourself. Formatting
commands destroy data; the CLI installer intentionally does not run them.

Required layout:

Mount two distinct, writable, empty XFS thin volumes from the same pool at
`/mnt` and `/mnt/home`. Mount the boot filesystem at `/mnt/boot`. Allow room for
the installed files and package cache. The CLI preserves the partition table.
- UEFI: a FAT32 EFI system partition mounted at `/mnt/boot`; 1 GiB is a practical default.
- BIOS: FAT32 at `/mnt/boot` and a separate 1 MiB BIOS boot partition on GPT. MBR disks need 1 MiB before the first partition.
- PowerPC: a separate ext4 filesystem at `/mnt/boot` and a PReP partition.
- BIOS on GPT: set the `LegacyBIOSBootable` attribute on the `/boot` partition.
- BIOS on MBR: use a primary partition for `/boot` and set its bootable (active) flag.
  It must be the only partition with that flag.
- PowerPC: an existing PReP boot partition in addition to root and `/boot`.

The installer accepts only an empty root, apart from `home`, `boot` and `lost+found`.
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
`--hostname NAME` and `--boot-mode uefi|bios|native|auto`. Use `bios` for legacy BIOS and `native` for PowerPC
firmware. Repeat `--suite` to request downloads, for example
`--suite office-productivity --suite photography-design`. The available names
are `photography-design`, `layout-publishing`, `video-animation-audio`,
`3d-cad-fabrication`, `office-productivity`, `email-client`, `development`, `htpc`,
`virtualization`, `compatibility` and, on x86_64, `gaming`.
The dry run lists the suites and any automatic NVIDIA installation.

The live ISO and fresh installation use the matching UFlinux project kernel
on x86_64, aarch64, riscv64 and ppc64le. The SpacemiT K1 device image uses the Orange Pi RV2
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

Alpine's `setup-disk` receives a clean overlay and writes UUID-based mounts and
initramfs configuration for the selected filesystem. UFLinux writes the boot
loader for every supported firmware. UEFI uses GRUB with its kernel and
initramfs directly on the ESP, so package updates update the files that firmware
will actually boot. On PowerPC GRUB's core image goes to the PReP partition,
which is where Open Firmware looks for it. The installed system gets a new
regular user, password-authenticated `doas`, locked root, and a
UFlinux sign-in screen. After authentication, greetd starts the UFLinux desktop directly. Live credentials, live autologin, and live-only services are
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
system. Personal installs from live media copy saved network profiles and
credentials to the new system's root-owned network storage. This includes saved
Wi-Fi passwords, enterprise certificates and keys, WireGuard profiles and
additional routes. For an OEM installation, the owner sets up their network
during first boot.

## Updates and configuration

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

Do not mix edge packages or another Alpine release branch into this system. A
branch upgrade requires an explicitly tested UFLinux release for the new branch.
Review `.apk-new` files after upgrades if you have edited system defaults.

The shell prompt is one of those defaults: `/etc/profile.d/30-uflinux-prompt.sh`
sets it for every account, and a personal `~/.profile` or `~/.ashrc` overrides it.

Use Settings to configure [the compositor](compositor.md), displays and input devices.
Legacy compositor preferences are ignored.
The taskbar has separate Network, Sound and Power menus. The Power icon shows
battery status where available and a bolt on desktops.

- Tap either Super key or press Super+Space, Super+R, Super+S or the Search key
  to open Start with search focused. Super+Enter opens a terminal, Super+E opens
  Files, Super+I opens Settings and Super+L locks the session.
- Super+Left or Right snaps a window to half the screen. Super+Up maximizes it,
  Super+Down restores it and Super+M minimizes it. Super+Shift+Left or Right moves
  it to an adjacent monitor. Alt+Tab and Alt+Shift+Tab cycle through windows.
- Super+Ctrl+Left or Right switches between four workspaces. Add Shift to take
  the focused window with you. Selecting an open window on the taskbar brings
  you to its workspace. Super+D shows the desktop.
- The display key or Super+P opens Displays. The WLAN key opens Network Settings.
  The screen-lock key locks the session. These hardware shortcuts depend on the
  Linux key events the keyboard reports.
- The volume, speaker mute, microphone mute and display brightness keys show
  their current state briefly above the taskbar. Speaker mute, volume and
  display brightness also work while locked. Playback keys control a running
  MPRIS-compatible player, such as Celluloid or a supported browser.
- Print Screen opens the screenshot and recording tool. Shift or Ctrl plus
  Print Screen starts a screen recording.

To roll back a custom package, inspect the retained versions with `apk policy`,
then explicitly select the matching older package and dependency versions. For
larger rollbacks, use the immutable signed repository snapshot from that UFLinux
release. Installed XFS roots have no automatic filesystem snapshots.


Fresh installations hide the boot menu by default, including on NVIDIA.
Tap **Esc** repeatedly as the firmware splash ends to open GRUB. Holding
**Shift** also works on some systems. The hidden menu adds no countdown.
Enable **Show the boot
menu** in Settings → Performance or run `doas uflinux-settingsctl boot-menu show`
to display it for five seconds at startup.

- **Start UFlinux** boots the desktop, using the NVIDIA kernel when installed.
- **Advanced options** opens **Debug mode** for verbose startup and **Console only**
  for a text login. With NVIDIA installed, this menu also offers the standard
  kernel and separate debug and console choices for each kernel.
- **UEFI firmware** opens setup on machines that support it.

Use the arrow keys to move and Enter to select. Esc returns from Advanced
options without restarting the countdown. On the installation media,
**Test memory (Memtest86+)** appears directly in the menu when available.
The installer leaves the memory tester off the installed disk. Device images
that include it offer it under **Advanced options**.

[Memtest86+ source](https://memtest.org/download/v9.10/mt86plus_9.10.src.zip)

Every entry also carries `mitigations=off`, UFLinux's default, which trades
speculative-execution workarounds for speed. Turn the workarounds back on in
Settings → Performance, or with `doas uflinux-settingsctl mitigations on`; either
way the choice is recorded in `/etc/uflinux/boot.conf`, the boot entries are
rewritten at once, and the new setting applies on the next restart. Reinstalling
keeps the choices already recorded in the target. See
[Settings](settings.md#cpu-vulnerability-mitigations) for what each state means.
