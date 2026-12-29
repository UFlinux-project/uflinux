# UFLinux Settings

The Settings window and the four taskbar panels share native libadwaita
controls. The full window uses a collapsible navigation sidebar, preference
groups and dialogs. The desktop builds each quick panel on first use and
releases hidden panels under memory pressure. Network and Sound use rounded
inline tabs with symbolic icons and translated labels.
Neither interface depends on GNOME Settings or GNOME Settings Daemon. Super+I
opens the Settings window. The split sidebar collapses at narrow widths.
Use Back to return from a detail page or reveal the sidebar.

Press **Ctrl+F** to search pages and individual settings. Type a setting or
related term, use the arrow keys to select a result, and press **Enter**.
For example, “microphone” opens Sound → Input, “sleep” opens Power → Inactivity,
and “codec” finds both recording and remote desktop options. **Escape** clears
the query. Typing keeps the current page and edits intact. Selecting a result
opens its page, tab or subpage and highlights the relevant control or group.
A missing device or service can make a result unavailable.

The index uses local labels and keywords. Searching does not build pages or
contact the settings service. Dynamic network lists use GtkListView. Pages are
constructed on demand and released when left. Image previews are bounded and
arbitrary remote wallpapers are never downloaded.

Appearance previews Dark and Light over the selected wallpaper or solid color. The choice updates the session's
color scheme and applies to the Settings window and the taskbar and its menus.
The managed GTK theme follows the same choice. Personal
themes and hand-edited decoration overrides remain in control. Window previews
affects taskbar thumbnails and Alt+Tab together.
Dark is the default. Choose a shipped wallpaper from the preview grid, add a
local picture, or pick a solid color. A display-specific background takes
precedence over the shared background.

**Appearance → Text** previews the interface and terminal fonts. Balanced lets
GTK choose its rendering automatically and uses slight hinting in Fontconfig.
Natural disables hinting. Sharp aligns glyphs to pixels with full hinting.
Text size changes from 80% to 200% in five percentage point steps, independently
of display scale. Reset restores Balanced and 100%. Reopen applications that
load their font settings only at startup.

The session reads the scale from `org.gnome.desktop.interface text-scaling-factor`.
It saves the preset in `uflinux/appearance.json` under the XDG configuration
directory. It updates its own Fontconfig files and creates a GTK 4
settings file for hint metrics only when one is absent. Existing personal
GTK settings files take precedence over generated defaults.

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

Other page names are `bluetooth`, `displays`, `audio`, `power`, `performance`, `default-apps`, `datetime`, `appearance`, `tiling`,
`remote-desktop`, `printing`, `nvidia`, `screen-capture` and `about`.

Each taskbar panel has a gear that opens its page in Settings. Short lists fit
their contents. Long lists grow to about three quarters of the screen before
scrolling. The scrollbar has its own space beside the controls. Device and
connection names wrap, and switching tabs keeps the panel size stable.

* **Network** shows Wi-Fi, Ethernet and VPN tabs when multiple connection types
  are available. The switch in the Wi-Fi view controls only that radio.
  Select a Wi-Fi or Ethernet connection to open its configuration in Settings.
  Use the adjacent **Connect** or **Disconnect** button to change its connection state.
  Opening the Wi-Fi tab or switching the radio on starts a scan. Existing
  results stay visible. When the spinner stops, select **Refresh** to scan
  again. Use **More options** to join hidden or enterprise networks.
  Settings and Quick Settings show the current link speed beside **Connected**.
  When available, Ethernet shows the negotiated mode and Wi-Fi shows the
  generation and band. Wi-Fi uses the transmit rate, falling back to the
  receive rate. The speed refreshes every five seconds while the row is visible.
  A VPN connection's menu includes **Remove**. To import a WireGuard
  configuration, open **Network Settings → VPN**.
* **Bluetooth** puts the radio switch beside the title. Choose **Add Device**
  to scan, **More options** to receive files or a device name to see its controls.
  While open, the panel refreshes every two seconds. Device details can use
  the full height available above the taskbar.
* **Sound** has Output and Input tabs. Select the device name to open the
  device list. A checkmark identifies the default. Choosing a device returns
  you to the volume controls on the same tab. Select a speaker or microphone
  icon to mute that device or application. Applications appear while they
  have active audio streams.
* **Power** shows battery levels and brightness for controllable displays.
  On GNOME and Ubuntu, it also offers **Suspend**, **Restart** and **Shut down**.
  Restart and Shut down ask for confirmation. On UFlinux, Eleven and Gate,
  these actions are in Start.
  Under **Power mode**, choose the green leaf for **Power saver**, the
  scales for **Balanced** or the red speedometer for **Performance**.
  The filled circle and the name above the controls identify the active mode.
  A **Power limit** slider appears when hardware exposes an adjustable cap.
  It defaults to the CPU, and a picker switches between devices on systems
  with more than one limit.
  Radeon cards are identified by model using libdrm's device and revision
  table. Matching cards also show their PCI addresses.

**Power → Power limits** shows the current cap in watts for each supported
device. Drag the slider or use its arrow keys to change the cap. The restore
button returns a device to its driver default or to the value recorded before
its first change during this boot. Firmware, sleep, reboots, or a power-mode
change can reset a limit. UFLinux reads the current hardware value when you
open the controls and after waking with the controls open.

Support includes writable hwmon power caps, Intel RAPL sustained package caps,
and compatible GPUs using the official NVIDIA driver. On a Ryzen APU without
a hwmon package cap, install the optional `ryzenadj` package and load a
compatible `ryzen_smu` module built for the running kernel. A device appears
when its driver reports an adjustable power limit.

`--quick-settings` is an alias for the Network panel. In the Sound device list
and Bluetooth details, **Back** or Escape returns to the main panel. Escape
on the main panel, an outside click or a repeated taskbar click dismisses it. The taskbar
draws the flyout on the monitor that owns it. The GUI reuses its process
and exits after its last window closes. No shell processes poll status.

Screen Capture configures `uflinux-screencapture`, the tool launched by Print Screen. It
sets the screenshot format and folder, clipboard copying, flash, cursor capture and delay,
plus the shared capture target, quality preset, audio source and frame rate. The remaining
recording options live behind an Advanced expander, mirroring the backend's own frontend;
the expander state is itself a preference. The page also reports whether the
`gpu-screen-recorder` backend was detected and can re-run that probe.

Print Screen opens the capture toolbar. Choose Screenshot or Record and then
Screen, Window or Area. Select a display or window thumbnail, or drag an area
and adjust its handles. Use the gear for a one-time cursor, delay or audio
change. Press Enter or click the shutter to start. Escape dismisses the chooser.
If Settings is unavailable, the chooser defaults to Area.

Both modes use Save location. Clear the path to restore Screenshots under
Pictures. Shift or Ctrl plus Print Screen starts recording directly for Screen
and opens the corresponding selector for Window or Area. The built-in tool
uses the selected Mutter stream without a second chooser. Third-party apps
still request access through the desktop portals.

The taskbar shows elapsed recording time with pause, resume and stop controls.
The timer excludes pauses. Its tooltip identifies software encoding.
Automatic encoding prefers hardware and falls back to software H.264.
On boards whose encoder is the Qualcomm Iris/Venus V4L2 device (for example the Arrow
Dragon Q6A), the capture buffer is aligned to 128 by 32 before it reaches the encoder,
which is what that device requires and what removes the padding artefact seen at other
alignments.

Remote Desktop administers `uflinux-rds`, the IronRDP-based server the apps repository
publishes and every image installs, disabled until this page turns it on. The
page turns the service on and off, sets the native RDP port and the web-client port, restricts
logins to a user or group list, and caps concurrent sessions; each connected user gets a private
headless Mutter session with a private Wayland display and D-Bus session.
The codec section chooses H.264 (`auto`, `force` or `off`), RemoteFX and the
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

Moonlight lists **Desktop**. Start it to sign in through `uflinux-lockscreen` with a UFLinux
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

On compatible x86_64 hardware the installer downloads `uflinux-nvidia` when
online. On an installed PC, **Settings → Graphics → NVIDIA Graphics** selects the driver
for the next boot. **Nouveau** uses the stock kernel. **NVIDIA** uses the open
NVIDIA kernel modules. **NVDRIVER** uses its own kernel and matching NVIDIA
userspace. It is experimental and offered for selected PCI IDs, including
Maxwell, Pascal, Volta, and GSP-based devices. Its packages come from the signed
kernel feed. If the stack is unavailable, the page reports it and retains the
current selection. Apply the selection and restart to use it.
To reach the stock kernel, tap Escape repeatedly as firmware hands over to
GRUB and choose **Advanced options**. New installations add no countdown
for NVDRIVER. Older NVDRIVER configurations retain their recovery interval.

The `uflinux-nvidia` package depends on the bootable `linux-uflinux-nvidia` kernel and pins
`linux-uflinux-nvidia-nvidia-open` to the userspace driver version. The NVIDIA
session uses a private GLVND dispatcher with NVIDIA's EGL and GLX libraries.
Alpine's `mesa-gbm` provides the GBM loader for NVIDIA's backend. For a desktop
driven by an integrated GPU, use the standard boot to select Alpine's Mesa EGL
renderer.
The installer builds the initramfs on the mounted boot partition.
When installing later, Settings copies the kernel and initramfs there.
Both paths add a boot entry, which running `apk add` alone would omit.
On new installations **Start UFlinux** boots NVIDIA. **Advanced options**
keeps the standard kernel available and lists the debug and console modes
for both kernels. Settings uses the installer's generator and preserves
the root device, microcode, kernel arguments and menu visibility. It replaces
one marked block on reinstall. Removing that block restores the original
configuration. Older installations keep their existing flat menu. Restart
to boot the new kernel. Removing the driver takes the entry
and the two files away before it runs `apk del` on that one package name, and
apk prunes the `nvidia` kernel flavour with it because the flavour was pulled
in as a dependency and is now orphaned; the stock kernel was part of the image,
so it is no orphan and stays. The machine therefore returns to nouveau on the
next start. A boot partition that cannot be written does not hold up the
removal, since a machine left on the stock kernel with the package gone is a
working machine. The page lists each detected card with its PCI id and says
whether the open module supports it. The open kernel module only drives Turing
and newer GPUs, so a Maxwell, Pascal or Volta card is matched against a
vendored denylist of PCI device ids and the NVIDIA choice is disabled. The
NVDRIVER choice uses a separate PCI ID list. The NVIDIA kernel package carries the
`gpu-unlock` module for supported GeForce GPUs. UFLinux includes the module and
firmware in the NVIDIA initramfs and requests `gpu_unlock.targets=all` in the
default NVIDIA entry. **Debug mode (NVIDIA)** and **Console only (NVIDIA)**
bypass the unlock.
On upgrade, UFLinux preserves an explicit target list or opt-out from the
existing NVIDIA entries.

The **GPU unlock** switch in Settings saves the policy for the next Standard
boot. The current boot's result appears beside each card. A green checkmark
means the module reported a successful unlock, a warning means the card was
outside this boot's unlock targets, and an error means the unlock failed or
could not be verified. Cards with the same model are identified by their full
PCI addresses. Changing the switch uses the same `org.uflinux.settings.nvidia`
authorization as installing or removing the driver. The driver is published
for 64-bit x86. Its modeset setting comes from a modprobe drop-in. The driver
also ships an elogind `sleep.conf.d` drop-in that turns on
elogind's own `HandleNvidiaSleep`, so the GPU is quiesced before sleep without
a vendor sleep hook, and `apk del` takes the drop-in away again. An option left
enabled with the driver unloaded makes elogind abort the suspend, which is why
the file belongs to the driver package rather than to the base system.

## AI and semantic search

Choose **Settings → AI** or select the magic wand on the desktop. On a new
installation the wand opens setup. You can also finish setup in the installer
or on first boot. Skipping it leaves the wand available and the AI service
stopped. Turn off **Enable AI** to hide the buttons and stop the worker. Turn
it back on to use your saved configuration.

| Option | What to provide |
| --- | --- |
| Cloud | Choose a chat provider and model. Select **Sign in with ChatGPT** to use an eligible plan, or **OpenAI** for an API key. Other providers use their own key or token. File search is optional. |
| Remote | Enter an OpenAI-compatible API base URL including `/v1`, a chat model and a multimodal embedding model. The embedding base URL may use another port or path on the same host. Use HTTPS beyond the loopback interface. |
| Local | Allow the UFlinux AI package and about 4.4 GB of model downloads. Setup tests both models before saving. |

For Cloud, choose **Skip for now** to use chat alone. For file search, use
the same provider where available, a separate search account, your own
multimodal server or local Qwen3 VL. The local search download omits Spark.
Setup tests a short streamed reply and a harmless tool. A model that can
only reply in text can still chat. In **Settings → AI**, choose **Manage
usage** to review ChatGPT plan usage.

Local requires a GPU supported by llama.cpp’s Vulkan backend and at least
4 GiB of device-local memory. Integrated graphics also needs 4 GiB of
available device-local budget.
Spark handles chat. Qwen3 VL and its vision projector embed text and pictures.
Switching tasks can take a moment because only one model is loaded at a time.

### Find a document or photo

1. Open **Settings → AI → Add folder** and select a local folder.
2. Enable **Text and documents**, **Images**, or both. For Cloud and Remote,
   the search provider receives the selected content and search queries.
   The chat provider receives matching filenames and text excerpts when
   chat uses search. Local search with cloud chat keeps indexing on the
   device and shares those matches with the chat provider.
3. Choose the magic wand in desktop search or Files. Try a phrase such as
   “recipe for chocolate biscuits”. Select the wand again for ordinary search.

Indexing runs when you approve content, when you use AI search, or when you
choose **Refresh index**. Give a large folder time to finish. A later search
picks up changes. Hidden files, symbolic links and several sensitive file
types are skipped. The local index stores paths, file metadata and vectors.
Remove a folder by selecting its minus button.

### Chat and permissions

Choose the wand on the right of the taskbar search field to open chat.
On compact taskbars, the wand sits beside the search button. When you
open search, the wand in the editable field toggles semantic file search.

Start a conversation with **Ctrl+N**. Press **Enter** to send and
**Shift+Enter** for a new line. Use **Ctrl+F** to search saved titles and
messages on this device. Choose a result to resume that chat. On small
screens use the back arrow to browse chats. **F9** switches the sidebar.

For questions about approved documents or photos, the assistant can search
by meaning. Select **Search files** beside **Tools** to run a search before
the next message. Expand **Sources** to open a matching file or show its
folder. A matching photo is a search result. It does not mean the chat
model has inspected the picture. Other conversations are excluded.

Chat formats Markdown replies as they arrive. Your prompts stay literal.
Use the copy button above a code block to copy its contents. Numbered
links below a response show their web addresses before you open them.
Chat does not automatically download images from replies.

Open **Tools → Visual answers** to try a chart, fact sheet or expandable
guide. Choose an example to put it in the message field, then edit it
before sending. Examples start with `/visual`, which uses only this
message and the model's own knowledge. It skips previous messages and
disables tool calls for this reply. Your configured provider still receives
the message.

For a chart or fact sheet based on live readings, ask without the prefix.
Try “Check my CPU, GPU and power profile and show a fact sheet”.

Use a bar chart to compare amounts or a line chart for values in time
order. Expand **All values** under a line chart to read each point.
**Copy data** copies the title and rows as text. Visual answers show what
the assistant reported at the time. Ask again for current readings.

Ask a question or request an action. Try “Find the
UFlinux documentation for keyboard shortcuts” or “Show me the current power
profile”. Review the target of each proposed change before choosing **Allow
once**. System actions can also ask for your normal authorization.

Select **Tools** in the chat header to browse available controls. Expand a
category and choose **Use example** to put a question in the message field.
You can edit it before sending. Try “Set speaker volume to 40 percent” or
“Which screenshot format am I using?”

You can combine tasks in one message. For example, ask “Check my speaker
volume, set it to 37%, then change the screenshot format to PNG and verify
both changes.” Chat checks results between steps. Expand **Tool activity**
to review each operation. Each change needs its own **Allow once**.

**Verified** means Settings reported the requested value after the change.
**Could not verify** means the request was accepted but the new value could
not be confirmed. The agent stops at that point. Check Settings before
trying again. You can also choose **Stop** to end a run.
Stopping or denying a later step leaves earlier changes in place.

Check the activity line above the reply. **No tools used** means the assistant
did not call a system tool. **Request accepted** means the tool accepted the
request. Some jobs, such as a package update, can still be in progress.
**Deny** ends the request. A later change needs a new approval.

For Cloud and Remote, review the prompt before sharing device information.
Access to files follows your folder settings. Account credentials, pairing
codes and some advanced changes still require the corresponding app.

To try a display mode, ask “Switch my resolution to 1920 × 1080 at 60 Hz”.
The agent stops at the preview so you can select the monitor and mode.
Select **Change resolution…**, review the selection, and choose
**Preview**. Choose **Keep settings** to save it or **Revert** to go back.
If you do nothing for 15 seconds, Settings restores the previous mode.

To share a browser page, ask AI to read a tab. Choose a regular tab in the
browser and confirm. Only that page is shared. A new navigation, closing the
tab or chat, or five minutes passing ends access. Private tabs are excluded.
Page text may contain personal information.

New setups save completed conversations locally. Existing opt-outs stay
off. Choose **Enable history** in a new chat to start saving. Use a chat's
menu to rename or delete it. Turning off **Save chat history on this device**
lets you keep earlier chats hidden or delete them. Switching the chat
provider, account or model clears saved conversations. Changing only the
search provider preserves chats and resets folder permissions. Turning off
AI keeps downloaded models and local data.

## Services and authorization

The session Settings service runs inside `uflinux-desktop`. A sleeping Wayland
worker handles output protocols and libpulse integrates asynchronously with GLib.
The quick controls share the typed settings snapshot directly. The Settings
window and `uflinux-settingsctl` use the same session D-Bus API. Audio reconnects
after server restarts, and clock status refreshes on request. About and external
monitor brightness probes start on demand. A full state request also triggers
these probes. Without Wayland, a separate GTK-free `uflinux-settingsd` handles
Settings requests.

Session D-Bus interface `org.uflinux.Settings1` at `/org/uflinux/Settings` exposes
`GetState`, typed `Execute` requests and `Changed` subscriptions. Version 1 JSON
types are defined in `settings/core/src/model.rs`; unknown fields and requests
larger than 256 KiB are rejected. This is a project interface, not a general
command or D-Bus forwarding API. `uflinux-settingsctl request` reads its request
from standard input. Never pass credentials as command arguments.

The system helper is a separate root D-Bus service. It authorizes changes with
polkit or verifies the current password for self-service password changes.
Its actions include local accounts, sign-in privacy, clocks and synchronization,
protected Wi-Fi profiles, exact additional routes, identity-checked DDC brightness,
the boot-time
CPU mitigation setting and the printing administration above. It accepts
no shell commands or arbitrary paths. It normally exits after 45 idle seconds;
saved routes keep its ConnMan subscription alive. The desktop registers a
libpolkit-agent-1/PAM authentication agent on demand. When several administrators
are eligible, choose the account to authenticate with. The root account stays
locked. Backlights use elogind.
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
The [Buttplug page](haptics.md) appears while a supported haptic device
is connected. Use Bluetooth for BLE or Pointing Devices for USB and serial.
Groups, virtual controllers, physical gamepad links and a local application
server are managed on the page.

The [Bluetooth page and quick menu](bluetooth.md) appear with compatible
hardware. Bluetooth is off by default. The desktop provides a pairing agent,
file transfers, battery and audio integration, and on-demand device modules.
The VPN tab manages `connman-vpnd` WireGuard tunnels: importing a client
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
Energy preferences in `/etc/tlp.d/10-uflinux-balanced.conf` are `performance`,
`balance_performance` and `power` for Performance, Balanced and Power saver respectively.

At TLP startup, the OpenRC hook in `/etc/conf.d/tlp` checks all CPUFreq policies.
It writes `/run/uflinux-tlp-governors.conf`, linked from
`/etc/tlp.d/11-uflinux-governors.conf`. Profile switches reuse these choices.

| Scaling driver | Performance | Balanced | Power saver |
|---|---|---|---|
| `intel_cpufreq`, `amd-pstate`, `acpi-cpufreq` | performance | ondemand, then schedutil | schedutil, then ondemand |
| `intel_pstate`, `amd-pstate-epp` | performance | powersave | powersave |

Only governors available on every policy are selected. Unknown drivers, missing
policies or no common dynamic governor leave governor selection to the kernel.
Later TLP configuration files can override the defaults. Restart TLP after
changing CPU driver modes so the hook can detect the new driver.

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

New installations default to `boot_menu=hidden`. GRUB skips the graphical menu
and keeps the firmware display mode where possible. Tap **Esc** repeatedly as
the firmware splash ends for a one-time recovery menu. Holding **Shift** works
on some systems. **Show the boot menu** lists the entries for five seconds at
each boot. **Advanced options** includes verbose and text-only startup.
**UEFI firmware** opens setup on compatible machines. The command
`uflinux-settingsctl boot-menu status|show|hide` manages the same setting.

The two halves of `/etc/uflinux/boot.conf` are changed apart, so switching the
menu never rewrites the mitigation token and vice versa. The installation media
records `boot_menu=menu`, because a machine that has not been installed yet is
the one where you choose how to install. Its menu also offers Memtest86+
when available.

The menu line is a GRUB idea, so a device image whose entries are an extlinux
menu or a Raspberry Pi `cmdline.txt` reports the switch unavailable with the
reason, rather than recording a choice no boot loader would act on. A
configuration written before the switch existed is refused the same way, with a
message saying so; regenerating the entries from the installer puts the line
there. Anything in the file but `hidden` is read as a menu, so a hand-edited
policy cannot hide the recovery entries by accident.

## Reduced motion

UFLinux enables reduced motion for new profiles. In **Settings → Desktop**,
choose **Automatic** to follow the renderer or **Off** to enable animations.
The preference applies to Mutter, the desktop shell, and applications that use
the GTK or desktop portal animation setting.

## Pointing Devices

Open **Settings → Pointing Devices** or run `uflinux-settings --page mouse`.
Only device types connected to the current Mutter session appear. In **Mouse**,
select a card under **Connected mice** to configure that device. The other tabs
still share their settings by device type. Mouse and trackball acceleration
defaults to **Flat**.

Mouse profiles follow a device with a unique hardware identifier. A mouse
identified by its connection path needs to return to the same port. UFlinux
shows the shared defaults when it cannot identify a mouse separately.

Mutter handles native tablet input. Trackballs identified
by udev or by a name containing “trackball” get a Trackball tab. A local udev
rule can tag other models with `UFLINUX_INPUT_TRACKBALL=1`. Hardware without
either hint appears under Mouse.

The session service saves profiles to `uflinux/pointing.toml` under
`$XDG_CONFIG_HOME`. Existing `[input.mouse]` entries supply the shared baseline.
Individual overrides are stored as `[input.mice."<profile-id>"]` and apply over
that baseline. **Restore Defaults** clears the selected mouse’s
overrides so it inherits the shared baseline again.

## Window Tiling

Drag a resizable window toward the indicator at the top center of a display.
Point at a tile to preview the placement and release to snap. The very top
edge still maximizes. Press **Escape** to cancel. For keyboard placement,
press **Super+Z**, navigate with the arrow keys, **Tab** or **Shift+Tab**,
then press **Enter** or **Space**. **Super+Down** restores a snapped window.

Open **Settings → Window Tiling** or run `uflinux-settings --page tiling`.
You can change activation sensitivity, hide the indicator or preview, and
turn off the shortcut or the whole flyout. Window gaps also apply to ordinary
snapping and maximized windows. Mutter applies saved changes during the session.

The gallery starts with eight presets. Use the checkboxes to choose which
layouts appear and each card's menu to reorder or duplicate a layout. To
customize a preset, edit a copy. **New Layout** starts with one empty area.
Select a tile and split it vertically or horizontally. Drag a divider or
enter its position as a percentage. **Merge** rejoins two tiles from the
same split. Use **Undo** to back up, then name and save the layout.

Keep at least one layout visible. You can have up to 24 layouts, each with
2–12 tiles spanning at least 10% of the width and height. Mutter dims tiles
that cannot fit the window. **Restore Defaults** removes custom layouts
after confirmation.

## Displays and other panels

Select a numbered display in the preview or its matching tab. Drag to align
edges and centers, or expand **Position** to enter exact horizontal and vertical
coordinates. Drag the **Scale** slider or use the arrow keys to step through
the scales the compositor supports for the selected resolution and refresh rate.
Changing the display mode or variable refresh setting updates the choices.
If the previous scale is unavailable, the draft uses the nearest supported
value. With only one choice, the slider is disabled. Cancel discards the
draft and Apply tests it.

Display settings use Mutter DisplayConfig for advertised
resolution/refresh modes, fractional scale, transforms, placement and enablement.
The compositor tests a configuration before applying it. The session service
requires confirmation within 15 seconds and restores the previous layout after
timeout, caller loss or output loss. It rejects disabling the final display.
Confirmed layouts are saved by display identity and restored at login/hotplug.
Missing outputs, duplicate identities, unavailable modes and invalid saved layouts
recover to a usable preferred-mode display. A rejected saved combination receives
one bounded fallback attempt. Compositor rejection is reported as an error.

Search for **HDR** or **VRR** to open the corresponding row on a compatible
monitor. VRR appears in search only when a connected display supports it.
Displays without HDR show an explanation in place of the HDR switch.

HDR requires a display that advertises a compatible color mode. Some monitors
only advertise HDR with DisplayPort set to SST. Switching from MST to SST can
disconnect daisy-chained displays. The **6-bit
color** switch requests a lower link depth on supporting SDR outputs. Actual
modes depend on the driver, cable and panel. Turn HDR off before requesting
six bits per channel.

The **Variable refresh rate** switch appears only on displays that advertise
adaptive sync. A high fixed refresh rate alone does not indicate VRR support.
The switch is locked for timings that only have a fixed or a variable variant.
See the [compositor integration notes](compositor.md) for hardware limitations.

UFLinux discovers external I²C and USB DDC/CI monitors with libddcutil. In
**Displays → Monitor controls**, each monitor shows its hardware information and
available picture, input, and power controls. Advanced VCP controls provide
feature codes, reported values, and metadata. The page also exports diagnostics
and saves or restores picture profiles. Quick settings shows brightness with the
monitor model as its label and the connection in its tooltip.

On DisplayPort MST systems with libddcutil 3.0.2, the monitor worker reads
the EDID offset and data in one I²C transaction. This lets it discover monitors
behind hubs that reject separate transactions. The helper rechecks monitor
identity before writes. Some monitors report a
partial capabilities list or disable controls in certain picture modes. Settings
can still probe common controls and reports invalid values or failed writes.
Display changes, device hotplug, and resume refresh the list. Changes made using
the monitor's buttons are read on refresh.

Audio controls use the PulseAudio client protocol against **pipewire-pulse**;
PipeWire and WirePlumber remain the audio stack, without a PulseAudio server.
Devices, profiles, ports, defaults, volume, balance, mute and application streams
share state with the flyout. Default Applications groups searchable pickers by purpose.
Use **Other file types** for a custom MIME type. Changes use GIO/XDG associations
and preserve unrelated mappings. The shell loads local wallpapers up to 32 MiB
and 16 megapixels, with fit, color and per-output preferences.
GTK displays the wallpaper until Mutter confirms a successful texture upload.
The shell then releases its decoded copy and continues to handle desktop icons
and input. The active renderer appears in `uflinux-desktop --status`.

`UFLINUX_WALLPAPER_RENDERER` accepts `gtk`, `mutter` or the default `auto`.
By default the shell tries Mutter for every wallpaper mode, including on software
renderers and low-memory systems. Set `gtk` to skip the upload. Frames larger
than 4096 pixels on either axis use GTK because of the Mutter upload limit.
The low-memory profile reduces the shared window preview budget
from 8 to 4 MiB. Set `UFLINUX_PREVIEW_LOW_MEMORY=1` to exercise this profile.
Upload temporarily needs a full frame in the per-user runtime directory.
Unsupported compositors and failed uploads keep the GTK wallpaper.

About groups hardware, software and graphics information and can copy a
combined report. Missing hardware data is handled independently for each row.
User preferences live under `$XDG_CONFIG_HOME/uflinux` (normally `~/.config/uflinux`)
and personal GTK and XDG files. APK upgrades preserve user files.

## Resource and validation scope

The reference target is an **installed x86_64 system with 512 MiB, one display and
no swap**. Live images load an APK-based root into RAM and need more memory.
High resolutions, physical GPU drivers and other architectures need separate
measurements. Targets are ≤16 MiB PSS for background Settings components,
≤80 MiB for the full UI and ≤64 MiB for the flyout; cold usable frame ≤1.5 seconds
and warm ≤500 ms are native reference targets, not emulated timing guarantees.
The flyout budget includes GTK/Mesa's mapped shared libraries; their PSS share
varies with the other desktop processes using them.

Headless tests exercise real Mutter output management, rollback and caller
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

## Users

Open **Settings → Users** or run `uflinux-settings --page users`. The **My
Account** tab shows the signed-in user’s name, username and role. **Change
Password** asks for the current password. **Edit Profile** opens the full name
and account type settings.

On the **Manage** tab, **Add User** creates a Standard account by default.
An administrator can create accounts, edit display names, change roles, reset
other users’ passwords and remove accounts.
The username stays fixed. Sign out and back in after a role change.

Removing an account keeps its home folder by default. The confirmation shows
its new location under `/home/.uflinux-removed/`, which only root can access.
Settings skips retained home owners’ numeric IDs when creating accounts.
**Delete home folder** requires a second confirmation. Sign the user out and
stop their running tasks before removal. Settings protects the current account
and the last administrator who can sign in.

The page reads local account metadata and watches the account and group files
while loaded. The `ManageUser` method on `org.uflinux.Settings.System1` accepts
a typed request and a Unix file descriptor for a single password message.
The helper uses the system bus sender’s UID to identify the caller. PAM checks
the current password for self-service changes. Other changes require
`org.uflinux.settings.manage-users` through polkit. Administrator access uses
the wheel group. Before changing membership, creating or removing accounts,
the helper converts legacy UFlinux owner grants to wheel rules if their content
matches the original templates. Independently configured access rules remain
the administrator’s responsibility.

## Sign-in and locking

The local sign-in screen opens on the last account that signed in locally, or the
only available account. **Switch user** lists other accounts and **Other user**
allows manual entry. Moonlight starts with account selection. Both start
`/usr/bin/uflinux-session` through the greetd protocol.

The greeter decodes the background while GTK starts and prepares the window.
The local splash handoff waits for a painted frame with the picture in place.
On systems without a DRM render node or NVIDIA device, the local and Moonlight
greeters default to Cairo. An explicit `GSK_RENDERER` setting takes precedence.
The account list and power menu are built when first shown.

Under **Settings → Users → Manage → Sign-in background**, choose a bundled
wallpaper or a local PNG, JPEG or WebP image and save with administrator approval.
The next local and Moonlight sign-in screens show the picture. The service stores
a public copy at `/etc/uflinux/sign-in.png` and never needs access to a home folder.
**Restore default wallpaper** and **Save** remove the copy and restore Dark Ivy.
This setting leaves desktop and unlock backgrounds unchanged.

An administrator can enable **Settings → Users → Manage → Sign-in screen → Hide user
accounts on the sign-in screen**. The next local and Moonlight prompts ask for
both username and password. Neither reads the account list in this mode. The
system helper writes `/etc/uflinux/lockscreen.json` with `{"hide_accounts":true}`.
Escape or a minute without input clears the form. To preview either layout
without authenticating, run `uflinux-lockscreen --preview` or
`uflinux-lockscreen --preview --private`. Escape closes the preview.

At local sign-in, the network button shows wired status and lets anyone at the
keyboard scan, join or disconnect visible Wi-Fi networks. Moonlight leaves
connectivity and power controls to the host. A locked desktop shows connection
status only.

**Super+L** locks the existing desktop using the Wayland session lock protocol.
The password belongs to the session owner, whose name stays visible in both
privacy modes. Sign-in and unlock use the same gradient as the installer and
first-run setup. Unlock uses each display’s desktop background, with Dark Ivy
as the fallback. The wrapper keeps the Bluetooth lock marker in place
until unlock and starts swaylock if the primary locker fails. The RDP desktop
continues to disable locking.

The installed-system check in `scripts/vm-test.py` signs in using the focused
password field, sends **Super+L** and unlocks the same desktop. It checks the
last local account, the lock marker and the desktop process ID, and saves
`lock-screen.ppm` before entering the unlock password.

## Idle actions

Use **Power → Inactivity** to set separate timers for AC and battery power. Each timer counts
minutes since the last input. Zero disables it. On AC the desktop turns displays off
after 15 minutes. On battery it dims after 3 minutes and turns displays off after 6.
Input wakes the displays and returns to the desktop. Automatic suspend starts disabled
and is skipped in the live session. Use **Start → Lock** or **Super+L** to lock manually.

## Graphics

Open **Settings → Graphics → Applications** or run `uflinux-settings --page graphics`. Select an app and choose Automatic, Power saving, High performance or an available card by name. The subtitle identifies the preferred device. Use **Customized** to find overrides and the undo button to clear one. Fully quit and reopen the app to change GPUs. Start, the taskbar, Files and Store use the saved preference for each application. Existing processes keep their renderer. The **NVIDIA Graphics** tab contains the driver and GPU unlock controls. `uflinux-settings --page nvidia` opens that tab directly.

Settings saves preferences in `$XDG_CONFIG_HOME/uflinux/graphics.json`. Native desktop IDs and user and system Flatpak app IDs have independent entries. The default is Automatic. A missing GPU falls back to the normal launch path until the device returns. A driver that cannot target a specific card may limit available options. The list describes requested GPUs, not live renderer usage.

The desktop consults the preferences before GIO launches. Files and Store can use the optional `/usr/libexec/uflinux-gpu` helper. Its `entry ID PATH` command returns a transient desktop entry for a supported override. Its `flatpak SCOPE APP_ID` command returns launch-specific environment arguments. Empty output means to launch normally. No service, global environment changes, persistent Flatpak overrides or changes to installed desktop entries are required.

Mesa uses PRIME by PCI address. The proprietary NVIDIA path uses PRIME offload when only one NVIDIA target is present. Settings caches hardware names and integrated or discrete classifications from Vulkan. Unidentified cards only offer explicit selection when supported. Programs with their own renderer selection, D-Bus-only activation and launches outside the integrated launchers can bypass the preference. The compositor's renderer and the NVIDIA driver settings are independent.
