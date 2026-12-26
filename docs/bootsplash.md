# Startup animation

On supported displays Plymouth keeps the firmware logo when BGRT is available,
with a spinner and UFLinux logotype below it. Installed GRUB configurations
default to a hidden menu to preserve the firmware mode. Settings → Performance
can restore the five-second menu. Firmware resets, GPU driver changes, display
link training and compositor mode changes may still produce visible transitions.

The theme uses Plymouth's `two-step` module with `UseFirmwareBackground=true`,
which is the only Plymouth plugin that reads
`/sys/firmware/acpi/bgrt/{status,xoffset,yoffset,image}`. On machines without
BGRT — BIOS firmware, most ARM boards, virtual machines — `bgrt-fallback.png`
occupies exactly the same slot, so the simplified website leaf logo appears
where the firmware logo would have been and nothing shifts. The firmware
supplies its own logo. The leaf and logotype use pinned upstream artwork;
provenance is in
`config/artwork.lock.json` and `artwork-NOTICE`.

Packaging keeps the upstream bootloader splash unaltered as
`uflinux-splash-original.png`. `uflinux-boot-assets.py` (standard library only)
copies only its logotype box to `watermark.png`, converting the black background
into alpha without resampling. The old leaf in the splash is not used.
`rsvg-convert` renders the simplified website SVG into `bgrt-fallback.png` at its
native 220 × 220 size, retaining the white circle and black leaf. The spinner is
rasterized into 24 `throbber-NNNN.png` frames at a 15-degree step, which the
`two-step` module animates itself; `lock.png`, `entry.png` and `bullet.png`
cover the passphrase and filesystem-check dialogs. `rsvg-convert` is build-only.
The theme lives in `/usr/share/plymouth/themes/uflinux`; its packaged
configuration is `/etc/plymouth/plymouthd.conf`.

## Boot menu

GRUB on new images uses the Setup colours, leaf, Dark Ivy wallpaper and
Ubuntu Sans. The build freezes the variable fonts at weights 450 and 650 and
Ubuntu Sans Mono at 400, then converts printable ASCII to PF2. The menu
needs no access to the installed root filesystem. GRUB chooses a compact,
normal or large layout from the actual framebuffer dimensions and the
number of available entries. Both BIOS and UEFI can use the graphical menu.

When video setup fails, theme files are unavailable or the screen is
smaller than 640×480, GRUB offers the same choices on the console. The
console uses the terminal's own glyphs. Small or limited terminals retain
GRUB's standard text viewer. GRUB probes COM1 only when early platform
configuration sets `uflinux_serial=1`. Kernel serial logging and serial
logins work independently.

Live media shows the menu for 30 seconds. New installations and GRUB disk
images use hidden mode with a zero timeout, including the NVIDIA entries.
Tap **Esc** repeatedly as firmware hands over to GRUB. Holding **Shift**
also works on some keyboards and firmware. Esc can bring up GRUB's text
menu. The [boot menu setting](settings.md#startup-menu) enables the regular
five-second graphical menu. The hidden path skips loading the theme, keeps
UEFI scanout and requests the preferred BIOS VBE mode with 32-bit fallbacks.
BIOS still needs to switch out of text mode. Firmware output, including
virtual firmware's boot-device messages, precedes GRUB.

## Boot lifecycle and fallback

Only the standard graphical entries generated for new installs and disk images
carry `uflinux.smooth_boot=1`. Existing boot partitions are left alone. Debug
mode, Console only, live sessions and the RV2's special command line keep their
own startup paths. Use Debug mode for verbose kernel and service output.

1. The initramfs prepares `/run` after devtmpfs, sysfs and procfs are available.
   Plymouth can start on the firmware framebuffer before probing storage or
   loading large native drivers. For virtual adapters with small firmware-free
   drivers the hook binds the adapter before the first frame to avoid clearing
   the spinner during the first modeset.
2. Alpine loads the boot modules. The installer includes active DRM modules
   and checks the target kernel's PCI aliases for unbound display controllers.
   Ambiguous matches wait for normal hardware discovery. Generic PC images
   use firmware graphics and the existing small KMS set. Board images keep
   their board-specific drivers. On the NVIDIA kernels the driver helper
   includes the matching modules, options and firmware. The early probe runs
   after `modules=` so any configured `gpu_unlock` loads first.
3. Before udev is available the daemon uses direct device access. When the
   native driver leaves only card1, the helper temporarily aliases it as card0.
   The hooks recheck the device and driver at the later boot checkpoints,
   update Plymouth's root at `switch_root` and recheck after OpenRC hardware
   discovery. A working renderer stays in place. If the init wrapper cannot
   recognize Alpine's script, it runs the original and OpenRC can start Plymouth.
4. On a graphical boot the installed inittab sends OpenRC output to
   `/run/uflinux-splash/openrc.log`. Before greetd starts, the private two-step
   plugin freezes the spinner and redraws only the public theme assets into a
   fresh buffer. Password prompts and console contents are excluded. The
   root-owned frame files under `/run/uflinux-handoff` are readable by the
   greeter group. After Plymouth deactivates, a one-use marker lets the first
   greetd greeter on active VT1 skip the text-mode reset and screen clear.
   Greeter diagnostics go to `/run/uflinux-splash/greeter.log`.
5. The greeter or first-run compositor covers matching displays with the
   saved splash until its first window has painted and been presented. It
   fades the cover over 180 ms, then acknowledges the uncovered presentation
   so Plymouth can quit with `--retain-splash`. The fade respects an explicit
   reduced-motion setting for the greeter. Missing frames or a display change
   allow an immediate handoff. A ten-second cover timeout and a fifteen-second
   daemon timeout bound failures. Temporary frame files are removed on exit.

Machines without a local VT or graphics device skip the splash. A serial login
remains available where configured. Add `splash=no`, `nosplash` or
`plymouth.enable=0` to skip Plymouth. Single-user and initramfs recovery
paths leave the console available.

Daemon startup and client calls are bounded. Renderer failure continues boot and
records a short message; details are in `/run/uflinux-splash/daemon.log`. Runtime
state is private to root. Cleanup records the daemon's PID and process start
time at launch and waits for that process to exit before marking the handoff
complete, including when Plymouth was started in the initramfs.

## Validation

Fast tests run the production lifecycle with isolated fake devices/commands,
covering opt-out flags, serial-only boot, renderer failure, private runtime state,
idempotent start/stop and cleanup. They never open host DRM devices.

The x86_64 VM test requires a moving spinner during the original live and installed boots, temporarily stops greetd inside
the disposable live guest, starts the splash, and captures two QMP screenshots.
It requires moving frames, blue spinner pixels and the original white logo, then
checks daemon exit and restarts greetd. The installed 512 MiB acceptance test also
runs through the normal splash-to-greetd handoff. Other graphics hardware requires
separate validation; architecture support does not guarantee a usable local GPU.

Installed QMP capture targets one sample every 25 ms. The
`installed-frames.json` report records the first spinner, largest sampling
gap, mode changes, and times of black or text-like frames after the spinner.
The test saves suspect images for review and checks that greetd acknowledged
presentation and temporary frames were removed. The text test looks for a
sparse bright strip on the left of the stock black theme. Review flagged
frames and check physical displays with a camera. Sampling can miss brief
interruptions.

### Installed boot checks, 26 December 2026

Disposable x86_64 installations from the 24 December development ISO were
updated with the changed boot files and locally built binaries. QEMU/KVM
with SeaBIOS and OVMF, VirtIO VGA and standard VGA, and 512 MiB reached the
greeter with a visible crossfade. The final samples showed no black or
console frames from the first spinner to sign-in. BIOS still went blank
briefly before the first spinner. Both VirtIO guests completed graphical
password login. These checks cover the installed path on emulated displays.
Physical GPUs, board firmware and the first-run wizard need separate testing.

### Isolated early boot checks, 15 December 2026

QEMU with SeaBIOS and OVMF, standard VGA and VirtIO graphics showed a moving
spinner with Alpine linux-virt 7.3.9. A separate minimal ext4 root exercised
the installed GRUB configuration, switch_root, renderer check and simulated
first-paint handoff. These tests do not cover the full installer, physical
firmware or the ThinkPad T430.

### Isolated early boot checks, 12 December 2026

A 512 MiB x86_64 QEMU guest with Alpine linux-virt 7.3.8, mkinitfs 3.15
and UFLinux assets produced animated 1280 × 800 frames with both VirtIO GPU
and standard VGA. The test deliberately omitted a root disk to exercise serial
recovery. Another boot simulated the first-paint marker and verified Plymouth
deactivation and exit. This leaves real greeter, physical display transitions,
and complete ISO and board boots for the release matrix.

## Historical results

Completed locally on 8 November 2026, against the 22 custom APKs of that build and
the Ironbar taskbar it shipped: 48 Python regression checks, ShellCheck,
actionlint, package availability checks for all seven targets, native UFLinux
package compilation, and fresh-root signature/ELF/library/headless desktop checks.
Existing unchanged ConnMan, Ironbar and Settings APKs were
reused and their original signatures verified before development signing.

Both x86_64 BIOS and UEFI runs passed animation capture, live and installed
handoff, XFS installation/reboot and unrelated-partition preservation. Settings,
flyout, GTK authorization, TLP and ACPI tests passed at 512 MiB with no swap or OOM.
These runs did not repeat hwsim network tests or validate physical GPU coverage.
The other six architecture images have not been rebuilt/boot-tested locally for
this change. No boot-speed or byte-identical rebuild claim is made.

Development ISO: `.cache/splash-final-out/images/x86_64/uflinux-0.1.0-x86_64.iso`
(987,758,592 bytes, 942 MiB).

SHA-256: `c7bee52757977e453d1610a283d7d07b7d84eaad517fcb269c5ac528aa485b4c`.

Reports, captured PPM frames and consoles are in
`.cache/splash-vm/x86_64/{native,uefi}/`; a PNG preview is
`.cache/splash-vm/x86_64/native/bootsplash.png`. Fresh-root reports are under
`.cache/splash-final-out/checks/x86_64/`. Build logs use `.cache/splash-final-*.log`.
