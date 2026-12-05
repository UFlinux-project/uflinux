# UFLinux Settings

Settings is a Rust workspace that draws one set of pages two ways. The window uses
libadwaita at the same API floor as the file manager: `AdwPreferencesGroup` cards of
`AdwActionRow`s inside an `AdwNavigationSplitView`, `AdwDialog` for the questions a
page asks halfway through, and the user's GTK theme throughout. The taskbar popups
and the resident desktop shell compile the same page sources against a plain GTK4
backend with application-local CSS, so the process that stays up for a whole session
links no Adwaita; the split is by crate, because a cargo feature cannot keep a
dependency out of a library another crate in the same build already pulls in.
Neither interface depends on GNOME Settings or GNOME Settings Daemon. Super+I opens
the thirteen-page interface: the navigation sidebar stays visible and the header bar
carries the settings search field plus minimize, maximize and close. Dynamic network
lists use GtkListView; pages are constructed on demand and discarded when left.
Image previews are bounded; arbitrary remote wallpapers are not downloaded.
The Appearance page holds the wallpaper, the accent and the colour scheme. A scheme
chosen there is saved with the rest of the appearance and applied to the window by
`AdwStyleManager`, the one route that takes precedence over the image's own
`color-scheme` setting; the taskbar popups follow the session theme either way.

```sh
uflinux-settings --page network
uflinux-settings --panel network --output DP-1
uflinux-settings --panel sound --output DP-1
uflinux-settings --panel power --output DP-1
uflinux-desktop --start-menu --output DP-1
uflinux-settingsctl status
uflinux-settingsctl volume -5
uflinux-settingsctl brightness 5
uflinux-settingsctl mute
uflinux-settingsctl power-profile balanced
uflinux-settingsctl mitigations status
```

Other page names are `displays`, `audio`, `power`, `performance`, `default-apps`, `datetime`, `appearance`,
`remote-desktop`, `printing`, `nvidia`, `screen-capture` and `about`. The Network panel provides connection selection, credentials and
radio controls, split into Wi-Fi, Ethernet, Bluetooth and VPN tabs. Audio and the
Sound panel split devices into Output and Input tabs;
Power provides battery status, brightness and power modes. Tabs share one fixed
frame, so switching them never resizes the window or the flyout, and a tab is
built only once its hardware appears in a snapshot. Controls for absent
hardware are hidden; use the arrow beside an input or output volume slider to
choose its audio device. Advanced options are
available from each panel's Settings link. `--quick-settings` is an alias for the
Network panel. Escape, an outside click or a repeated taskbar click dismisses the
active panel. The taskbar draws the flyout on the monitor that owns it. The GUI reuses its
process and exits after its last window closes; no shell processes poll status.

Screen Capture configures `uflinux-screencapture`, the tool launched by Print Screen. It
sets the screenshot format and folder, clipboard copying, flash, cursor capture and delay,
plus the recording target, quality preset, audio source and frame rate. The remaining
recording options live behind an Advanced expander, mirroring the backend's own frontend;
the expander state is itself a preference. The page also reports whether the
`gpu-screen-recorder` backend was detected and can re-run that probe. Print Screen opens
the dimmed capture overlay with Screen, Window, and Area modes. Record supports Screen
and Area. Shift or Ctrl plus Print Screen starts a screen recording directly when Screen
is selected in Settings. Click the red timer in the taskbar to stop the recording, or
right-click it to pause and resume.
Hardware encoding needs a VA-API driver; the desktop meta ships the Mesa gallium driver
plus both Intel VA-API drivers (x86_64) so recording works out of the box on AMD and Intel GPUs.
On boards whose encoder is the Qualcomm Iris/Venus V4L2 device (for example the Arrow
Dragon Q6A), the capture buffer is aligned to 128 by 32 before it reaches the encoder,
which is what that device requires and what removes the padding artefact seen at other
alignments.

Remote Desktop administers `uflinux-rds`, the IronRDP-based server the apps repository
publishes and every image installs, disabled until this page turns it on. The
page turns the service on and off, sets the native RDP port and the web-client port, restricts
logins to a user or group list, and caps concurrent sessions; each connected user gets a private
headless `labwc` session inside `cage`, so the machine behaves like a terminal server rather than
sharing one desktop. The codec section chooses H.264 (`auto`, `force` or `off`), RemoteFX and the
frame-rate cap. `auto` prefers the out-of-process `ffmpeg -c:v h264_vaapi` encoder, which needs
the optional `uflinux-rds-vaapi` package, and falls back to software OpenH264 and then RemoteFX.
The web client on port 3390 can be disabled entirely, switched from HTTPS to HTTP, and given a
custom certificate instead of the generated self-signed one. Changes are written to
`/etc/uflinux/rds.json` and pushed to the running broker, so applying them does not drop live
sessions. Enabling the service, starting it and disconnecting a session go through
`org.uflinux.rds.configure` and therefore through polkit.

**Moonlight streaming**

In **Remote Desktop**, enable **Moonlight (GameStream)** and start pairing in
Moonlight. Enter its PIN on the corresponding request in Settings. To use the
Moonlight Qt command line, select **Show PIN** and run
`moonlight pair HOST --pin PIN` on the client before the PIN expires.

Moonlight lists **Desktop**. Start it to sign in through ReGreet with a UFLinux
account. Disconnecting leaves the desktop running for five minutes so the same
paired client can resume it. Quit in Moonlight or log out to end the desktop.
The settings for account access and maximum sessions apply to Moonlight and RDP.


Printing administers CUPS and SANE, which ship installed but completely inert:
`cupsd` and `avahi-daemon` are in no runlevel, and GNOME Document Scanner is
hidden. One "Enable printing" switch adds the interactive accounts to the `lp`
and `scanner` groups, puts both services in the default runlevel and starts
them, and reveals the scanner app; turning it off stops and disables both
services and hides the app again. Group changes and the app shortcut take
effect at the next login. The page lists the configured queues with their
state and lets a queue be printed to, paused, made the default or removed; it
lists the devices CUPS discovered over USB, DNS-SD and the other browse
protocols, with an Add button per device and an Add printer dialog that takes a
name, address and driver (an empty driver uses IPP Everywhere, falling back to
a raw queue). A share switch maps to `cupsctl`'s `_share_printers`. Detected
scanners are listed from `scanimage -L`, run against a curated `SANE_CONFIG_DIR`
that excludes the backends which abort without a session bus, and the page
launches Document Scanner directly. Everything privileged goes through
`org.uflinux.settings.printing`, so an unprivileged user authenticates with
their own password in the same graphical prompt the other pages use; reading
status needs no polkit action because the daemon only stats the runlevel and
started markers. Driver packages such as `hplip` or `gutenprint` are not
shipped and install on demand.

NVIDIA Graphics installs the open NVIDIA driver, which is published as the
optional `uflinux-nvidia` package rather than shipped on the ISO. One switch
runs `apk add`, and because the package pins `linux-uflinux-nvidia-nvidia-open`
to its own version, the transaction also pulls the matching `nvidia` kernel
flavour, so the shared libraries and the GPU kernel modules always agree. The
page is the supported way to install the package: an `apk add` in a terminal
resolves and runs the triggers, but it adds no boot entry, so the machine keeps
booting the stock kernel and the driver stays unloaded. Nothing else in the
system can pick that kernel up: the boot partition is only mounted while the
machine is being installed, and the boot entries are a static file the
installer wrote for the one kernel the image shipped with, so the same switch
also copies the new kernel and initramfs onto the boot partition and adds an
entry for them. That entry comes from the same generator the installer used, so
it offers the same three boot modes, reuses the root device, microcode files
and arguments of the entry already there, and picks up the mitigation policy
the Performance page maintains. It is inserted as a fenced block ahead of the
stock entries, and that position is what makes it the entry GRUB selects: the
configuration opens with `set default=0`, and that index counts entries in the
order they are defined, so the first defined entry is the default. Nothing else
in the file is rewritten: the preamble the installer wrote, including the line
that decides whether a menu is drawn at all, is left alone rather than
duplicated, the three stock entries are left alone, and the fence is replaced
rather than added again, so installing twice does not offer the kernel twice. Removing the block restores the previous default on its own. The
page asks for a restart afterwards: the running kernel is still the stock one
until the machine boots the new flavour. Removing the driver takes the entry
and the two files away before it runs `apk del` on that one package name, and
apk prunes the `nvidia` kernel flavour with it because the flavour was pulled
in as a dependency and is now orphaned; the stock kernel was part of the image,
so it is no orphan and stays. The machine therefore returns to nouveau on the
next start. A boot partition that cannot be written does not hold up the
removal, since a machine left on the stock kernel with the package gone is a
working machine. The page lists each detected card with its PCI id and says
whether the open module supports it. The open kernel module only drives Turing
and newer GPUs, so a Maxwell, Pascal or Volta card is matched against a
vendored denylist of PCI device ids, the page recommends staying on nouveau,
and the switch is disabled. The kernel-side package it pulls in also carries
the gpu-unlock module, which restores the full tensor core rate on RTX 20, 30
and 40 cards. It stays inert until the machine opts in twice, by adding the
`gpu-unlock` mkinitfs feature and `gpu_unlock.targets=` on the kernel command
line, and the page edits neither the feature list nor the arguments of the
entries it writes, so it neither offers nor needs that. The driver is built for
64-bit x86 alone, so on the other architectures the page reports that no driver
is published instead of offering an install that cannot resolve. Reading state
costs the daemon one sysfs listing and one read-only round trip; installing and
removing go through `org.uflinux.settings.nvidia`, and the kernel-side modeset
requirement is satisfied by a modprobe drop-in rather than a boot argument,
which is what keeps the new entry a copy of the stock one. Suspend works the
same way: the driver ships an elogind `sleep.conf.d` drop-in that turns on
elogind's own `HandleNvidiaSleep`, so the GPU is quiesced before sleep without
a vendor sleep hook, and `apk del` takes the drop-in away again. An option left
enabled with the driver unloaded makes elogind abort the suspend, which is why
the file belongs to the driver package rather than to the base system.

## Services and authorization

`uflinux-settingsd` is a headless GLib/GIO session service. A sleeping Wayland
worker handles output protocols; libpulse integrates asynchronously with GLib.
ConnMan and Pulse subscriptions update a shared snapshot that the desktop shell, the
Settings GUI and `uflinux-settingsctl` read over D-Bus. Audio reconnects after server restarts. Clock state is rechecked every
15 seconds and published when synchronization or policy changes.

Session D-Bus interface `org.uflinux.Settings1` at `/org/uflinux/Settings` exposes
`GetState`, typed `Execute` requests and `Changed` subscriptions. Version 1 JSON
types are defined in `settings/core/src/model.rs`; unknown fields and requests
larger than 256 KiB are rejected. This is a project interface, not a general
command or D-Bus forwarding API. `uflinux-settingsctl request` reads its request
from standard input. Never pass credentials as command arguments.

The system helper is a separate root D-Bus service, authorized per typed operation
with polkit. Its allowed actions are clocks/timezones and time synchronization,
protected Wi-Fi
profiles, exact additional routes, identity-checked DDC brightness, the boot-time
CPU mitigation setting and the printing administration above. It accepts
no shell commands or arbitrary paths. It normally exits after 45 idle seconds;
saved routes keep its ConnMan subscription alive. Only the open GTK4 UI registers
a libpolkit-agent-1/PAM authentication agent. Wheel administrators authenticate
with their own password; the root account remains locked. Backlights use elogind.
Authorization without an active local session can be denied; console `doas` is
available for administration.

## Networking and clocks

The small ConnMan 2.0-r4 package retains Alpine’s musl/D-Bus fixes and adds a
checksum-pinned iwd credential-delegation patch. ConnMan 2.0 otherwise rejects
iwd-managed enterprise connections when no duplicate ConnMan EAP configuration
exists. Only the iwd driver enables this internal flag; iwd still enforces its
CA and server-name checks. No immutable provisioning workaround or duplicate
enterprise password store is introduced. Legacy supplicant, modem and
Bluetooth plugins stay disabled in this core-networking build; the separate
`connman-vpn` package builds only the WireGuard backend and runs it as the
`connman-vpnd` service.

ConnMan controls Ethernet/Wi-Fi connections, DHCP, IPv4/IPv6, DNS, proxies and
autoconnect. Its iwd plugin is selected explicitly; wpa_supplicant and
NetworkManager are absent from the desktop dependency set. iwd's independent IP
configuration is disabled. Do not enable networking, dhcpcd or another resolver
manager alongside ConnMan. BusyBox-backed boot services are retained.
The DNS proxy stays enabled and `ResolvConf` in `/etc/connman/main.conf` points at
`/etc/resolv.conf`, so the file lists the loopback proxy rather than the name
servers the rootfs was built with. No separate resolver manager is installed.

Network settings provide scans, radio-block reporting, personal and hidden
networks, saved connections, reconnect/disconnect/forget, addressing, DNS/search
domains and ConnMan proxy controls. Additional routes use protocol 242 and a
root-protected per-connection database. Updates are serialized with restoration,
rolled back on failure and remove only exact UFLinux-owned routes. They never
flush routing tables. Current IPv4 and IPv6 routes can be inspected in the UI.

Enterprise Wi-Fi supports EAP-TLS, PEAP/MSCHAPv2 and TTLS/PAP. Supply a valid CA,
expected server domain and the appropriate identity/password or client
certificate/private key. A protected iwd profile performs authentication while
ConnMan remains the connection controller. Profiles and imported certificates
are machine-wide and root-readable; secrets are excluded from shared snapshots
and preferences. Forgetting a connection removes its owned certificate files.
The Bluetooth tab appears when a Bluetooth adapter is available and talks to BlueZ
directly over the system bus: adapter power,
scanning, pairing, unpairing, trusting and connecting devices, with signal and
battery where the device reports them. Pairing uses BlueZ's default agent-less
flow, so devices requiring an exchange of I/O capabilities can still fail to
pair. The VPN tab manages `connman-vpnd` WireGuard tunnels: importing a client
configuration creates the tunnel through the typed `vpn-import` request. The VPN
tab stays available in Settings for setup and appears in quick settings when at
least one tunnel is configured. Each
listed tunnel can be connected, disconnected or removed. Private keys stay
in the daemon; shared snapshots and preferences never echo them. Hotspots,
tethering and virtual interfaces remain outside this UI.

ConnMan's built-in SNTP client is the only synchronizer; no `ntpd`, `chronyd` or
`openntpd` runs. Before ConnMan starts, its persisted TimeUpdates policy is
initialized to `auto` and TimezoneUpdates to `manual`. Clock mutation is
restricted to root, so an ordinary user cannot bypass polkit by toggling
synchronization directly; the Settings helper reaches it only after polkit
authorizes the request. ConnMan adjusts the clock with `adjtimex()`, slewing small
offsets and stepping larger ones. Settings shows the timeservers ConnMan would
actually query — those announced by the active connection first, then the
configured fallback list — and offers manual time only while automatic
synchronization is off. The RTC
uses UTC. Synchronization comes from the kernel's actual state, not a successful
DNS lookup or a running daemon.

## Power modes and the physical power button

The three modes are **Power saver**, **Balanced** and **Performance**, using TLP's
profile commands introduced in 1.9. Alpine 3.25 supplies TLP 1.11.0; this integration
tracks that series and its observed runtime state. Balanced is the default.
The selection persists across reboot and charger changes using
`/etc/tlp.d/90-uflinux-profile.conf`; unsupported hardware tunables are left to TLP.
An active profile is reported only when TLP's runtime record confirms it. The
[TLP profile documentation](https://linrunner.de/tlp/usage/tlp.html) describes the
underlying commands and their hardware-dependent effects.

Select a profile in Settings → Power. Its current-mode label and selection
markers update through the shared backend and IPC. There is no resident tlp-pd, power-profiles-daemon or radio-device
wizard. TLP's OpenRC startup and udev hooks apply the chosen policy without a
new persistent scripting process. Upstream TLP requires Perl and grep for its
short-lived operations; they do not form an additional background service.

**Physical power-button behavior is configurable only in Settings → Power**.
Choose Shut down, Suspend or Do nothing independently for AC and battery power.
Changes require administrator authorization. Suspend is rejected when unavailable.
The default short-press action is Shut down; firmware-controlled long presses
cannot be changed by the app. Ordinary suspend/restart/shutdown actions remain
available in Start and do not edit the physical-button policy.

`uflinux-acpid` explicitly invokes `/bin/busybox acpid`, using the same OpenRC
pattern as Alpine's BusyBox service. Its private mapping accepts KEY_POWER press
events only, with a bounded, debounced root hook. The hook reads the root-owned
typed policy in `/etc/uflinux/power.json`, checks shutdown/sleep inhibitors and asks
elogind to perform the action. Elogind's `HandlePowerKey=ignore` drop-in prevents
duplicate physical-key handling. Other keys and lid policy retain elogind defaults.
External acpid and power-profile daemons conflict with this package's ownership.
The BusyBox listener discovers event devices at startup; restart its service after
changing physical input-device topology if a newly added power key is not observed.

The helper accepts only typed profile/button operations. CLI console automation
can submit a `SystemAction` through `uflinux-settingsctl system-request` on stdin;
polkit authorization still applies. Administrator overrides in `/etc/tlp.conf`
take precedence over drop-in defaults and may override the saved boot selection;
the UI continues to show the actual reported profile.

## CPU vulnerability mitigations

UFLinux boots with `mitigations=off`, which trades speculative-execution
workarounds for speed. Settings → Performance flips that choice; the change is
written to `/etc/uflinux/boot.conf` and applied to the boot entries immediately,
but it only takes effect on the next restart, and the page says so while the
running kernel and the recorded policy disagree.

`/etc/uflinux/boot.conf` is the single source of truth. The boot-entry generator
in `uflinux-boot-menu` reads it whenever it writes a kernel command line, so a
freshly generated GRUB configuration, Raspberry Pi `cmdline.txt`, extlinux menu
and the installer's entries all carry the current token without any caller
passing it on. `uflinux-settingsctl mitigations status|on|off` reads and changes
the same state; changing it goes through `org.uflinux.settings.boot-options` and
therefore through polkit. The helper rewrites the boot files in place, rolling
the policy back when the entries do not come back as expected, and mounts a
device image's unmounted boot partition for the duration of one operation.

Only two states are offered. **Off** appends `mitigations=off`; **On** appends
`mitigations=auto`, which lets the kernel pick the mitigations it considers
appropriate for the CPU. Anything else in the policy file is read as **Off**.
A boot entry with no token at all is reported as the kernel default rather than
as **Off**, and a system whose entries disagree about the token shows the
setting as unavailable instead of guessing. Editing the boot entries by hand
remains possible; the next change from Settings rewrites them from the policy.

## Startup menu

The same page owns the second decision the boot entries carry: whether they are
drawn at all. An installed machine records `boot_menu=hidden`, which is what lets
the firmware's own picture survive until the startup animation takes the display
over — a GRUB configuration with the menu hidden loads no font, no video driver
and no theme, so nothing is painted between the firmware and the kernel. `Show
the boot menu` lists the entries for five seconds on the next restart, which is
how you reach the verbose startup, a text-only start when the graphics driver
misbehaves, or the firmware's own setup screen. `uflinux-settingsctl boot-menu
status|show|hide` reads and changes the same state through the same polkit
action.

The two halves of `/etc/uflinux/boot.conf` are changed apart, so switching the
menu never rewrites the mitigation token and vice versa. The installation media
records `boot_menu=menu`, because a machine that has not been installed yet is
the one worth choosing an entry on; its menu also offers Memtest86+, which is a
feature of the media rather than of an installed machine.

The menu line is a GRUB idea, so a device image whose entries are an extlinux
menu or a Raspberry Pi `cmdline.txt` reports the switch unavailable with the
reason, rather than recording a choice no boot loader would act on. A
configuration written before the switch existed is refused the same way, with a
message saying so; regenerating the entries from the installer puts the line
there. Anything in the file but `hidden` is read as a menu, so a hand-edited
policy cannot hide the recovery entries by accident.

## Displays and other panels

Display settings use the compositor's output-management protocol for advertised
resolution/refresh modes, fractional scale, transforms, placement and enablement.
The compositor tests a configuration before applying it. The session service
requires confirmation within 15 seconds and restores the previous layout after
timeout, caller loss or output loss. It rejects disabling the final display.
Confirmed layouts are saved by display identity and restored at login/hotplug.
Missing outputs, duplicate identities, unavailable modes and invalid saved layouts
recover to a usable preferred-mode display. A rejected saved combination receives
one bounded fallback attempt. Compositor rejection is reported as an error.

VRR controls require protocol support and still need compatible physical hardware.
HDR is labwc's global “Use HDR where supported” request; it is not a per-monitor
activation report. No mirroring is simulated by overlapping displays. These
limitations follow the packaged compositor's capabilities. See the
[labwc configuration manual](https://labwc.github.io/labwc-config.5).

The session wrapper probes hardware Vulkan, then hardware OpenGL, then pixman.
It skips Vulkan on Sandy Bridge, Ivy Bridge and Bay Trail Intel graphics because
their Vulkan support is incomplete.
It skips software Vulkan, respects explicit renderer overrides and limits startup
fallback attempts. A normal logout or a crash after desktop startup does not
restart the session with another renderer. On software rendering, GTK uses Cairo
unless explicitly overridden. Cairo quick-settings cards omit the blurred shadow
to reduce software-rendering allocations.
DDC uses bounded asynchronous ddcutil VCP 0x10
operations against a connected DRM/EDID identity; unsupported monitors show an
unavailable state. Backlight values and device hotplug refresh through filtered
eudev events; display changes and resume coalesce DDC rescans. DDC hardware-button
changes need a rescan because the protocol supplies no push event. No hardware
response is fabricated.

Audio controls use the PulseAudio client protocol against **pipewire-pulse**;
PipeWire and WirePlumber remain the audio stack, without a PulseAudio server.
Devices, profiles, ports, defaults, volume, balance, mute and application streams
share state with the flyout. Default applications use GIO/XDG associations and
preserve unrelated mappings. The shell draws wallpapers itself on background
surfaces, from local files up to 32 MiB/16 megapixels, with fit/color and
per-output preferences.
About provides copyable information and tolerates unavailable hardware data.
User preferences live under `$XDG_CONFIG_HOME/uflinux` (normally `~/.config/uflinux`)
and personal labwc/GTK/XDG files; APK upgrades preserve user files.

## Resource and validation scope

The reference target is an **installed x86_64 system with 512 MiB, one display and
no swap**. Live images load an APK-based root into RAM and need more memory.
High resolutions, physical GPU drivers and other architectures need separate
measurements. Targets are ≤16 MiB PSS for background Settings components,
≤80 MiB for the full UI and ≤64 MiB for the flyout; cold usable frame ≤1.5 seconds
and warm ≤500 ms are native reference targets, not emulated timing guarantees.
The flyout budget includes GTK/Mesa's mapped shared libraries; their PSS share
varies with the other desktop processes using them.

Headless tests exercise real labwc output management, rollback and caller
isolation, PipeWire controls, UI pages and process lifetime. A separate D-Bus
fixture tests ConnMan credential/cancellation and property transitions; it does
not certify wireless association. The disposable x86_64 VM adds mac80211_hwsim,
hostapd personal/hidden/enterprise tests, DHCP/route restoration, ConnMan SNTP and
the installed memory acceptance test. Test-only hostapd/dnsmasq packages are not
desktop dependencies. Missing test facilities fail the gate rather than silently
claiming coverage. Physical HDR, VRR, DDC/CI, suspend and GPU support remain
separate hardware validation. See [recorded results](settings-validation.md).

The resident [Start menu](start-menu.md) runs inside the taskbar's `uflinux-desktop`
process and launches Settings when requested. See its [validation record](start-menu-validation.md) for launcher tests
and measurements.
