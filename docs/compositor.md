# UFlinux compositor

`/usr/bin/uflinux-compositor` is the default Wayland session host. Its C plugin
links the private Mutter 51.2, Clutter and Cogl archives into the executable.
The build uses Clang 23, LLD, `-O3` and full LTO. The APK includes the X11
frame helper and an optional PAM session module. Alpine supplies the runtime
schemas, udev rules, GTK, Mesa, PipeWire and other shared libraries. The
private API patch and the source archive must be upgraded together.

## Profiled builds

On x86_64 and aarch64 the package trains Clang PGO on the compositor and its
private libraries, links with relocations, then instruments the linked ELF
with LLVM BOLT. BOLT uses the resulting branch counts for ExtTSP block layout
and CDSort function ordering. The X11 frame helper and PAM module keep their
ordinary LTO flags. The riscv64 and ppc64le builds use LTO throughout.

Both training passes and the final executable run the same installer keymap
and virtual desktop workloads. The desktop client uploads a full-screen GTK
image, maps and resizes windows, changes focus, minimizes and restores them,
opens overview and snap layouts, moves a window between workspaces, and
changes virtual displays. This runs on a private bus with software rendering.
It needs no physical GPU or installed UFlinux desktop. The trusted wallpaper
interface and physical display timing require separate integration tests.

The [package builder](building.md) supplies `llvm-bolt` and `merge-fdata`
through `UFLINUX_APORT_BOLT_DIR`. Replay checks the package revision, target,
tool versions, both profile checksums and the linked executable's SHA-256
before rewriting it. A mismatch fails the build. Training dependencies and
profile files stay outside the installed package.

## Starting a session

Use the normal `uflinux-session` launcher. It starts a private bus and runs
`/usr/libexec/uflinux-compositor`, the session launcher. Local and remote desktops use
native Wayland. Mutter advertises the X display at login and starts Xwayland
and its frame helper on the first X11 connection. For legacy software that
requires an X server at login, set `UFLINUX_XWAYLAND=mandatory` in the
session launch environment. An explicit `--no-x11` always takes precedence.

If backend startup fails before the session client runs,
the launcher can retry Zink and software rendering. A failed or ended desktop
does not start a second session. UFlinux no longer packages Pila or Cage.
Old compositor configuration files are ignored. Settings stores user choices
under `$XDG_CONFIG_HOME/uflinux`, including `tiling.toml` and `pointing.toml`.

The greeter, installer and OOBE run a single primary command with X11 and
remote access disabled. The compositor acknowledges the splash after a mapped
client frame and presentation feedback. The installer and OOBE also have a
private keymap channel. greetd and the live launcher still replace processes
at login and setup boundaries. Display mode changes and firmware can still
cause blanking.

## Display and scheduling

The display page reads Mutter DisplayConfig. Monitor changes use its current
configuration serial, verification and temporary application. UFlinux keeps
the confirmation timeout and rollback journal. The VRR control chooses the
variable-refresh variant of a mode. HDR selects the BT.2100 color mode.
The SDR 6-bit option requests a maximum link depth of six bits per component
on connectors that advertise that range. It cannot create an absent mode or
guarantee a particular link rate. HDR and 6-bit output are mutually exclusive.

Mutter handles native KMS, direct scanout, buffer sharing, synchronization and
multi-GPU presentation. To prefer a particular hardware renderer set
`UFLINUX_RENDER_DEVICE=/dev/dri/card1` using the relevant DRM card path.
An unavailable choice falls back to Mutter's device selection. Whether a
buffer can stay on the GPU depends on the participating drivers and formats.

Choose **Settings → Graphics → Desktop rendering → Frame scheduler**.
The selection applies immediately to all displays and is saved for future
sessions. **Adaptive** is the default. **Mutter** uses upstream scheduling.
**Immediate** starts eligible frames as early as possible, which can increase
input latency.

In Adaptive mode each fixed-rate frame
clock with vertical blanking information uses its own refresh period and
presentation feedback. A miss on a 60 Hz monitor cannot advance the wakeup
on a second 144 Hz monitor. Mutter chooses the presentation target and
estimates how early rendering needs to start. UFlinux only advances a wakeup
by the amount missing from the desired safety margin.

* During steady motion the margin is 10% of a refresh period, clamped to
  0.8–1.65 ms and capped at a quarter period. With a 1 ms margin from Mutter,
  this advances a 60 Hz wakeup by 0.65 ms and leaves 120 Hz and above alone.
* When a frame presents at least half a period late, the margin rises to a
  quarter period, capped at 4.167 ms. Recovery lasts about 67 ms, then 267 ms
  and finally one second on repeated misses. The duration stays consistent
  across refresh rates. Two seconds of clean presentation or inactivity
  reset the sequence, as does a refresh rate or clock mode change.
* At 120 Hz and above, repeated misses can also raise the margin to Mutter's
  base allowance plus the measured dispatch delay, limited to 250 µs or a
  sixteenth of a period, whichever is smaller. At 240 Hz with a 1 ms base
  and 200 µs delay, the wakeup can advance by 200 µs instead of 41 µs.
  If Mutter already allows 1.2 ms, there is no further adjustment.

Recovery runs only on scheduled frames and creates no idle timer. Throttled
frames, direct scanout and VRR keep Mutter's scheduling. For comparisons,
setting `UFLINUX_FRAME_SCHEDULER` to `adaptive`, `mutter` or `immediate`
before launching the compositor overrides the saved preference for that
session. Unset the variable and sign in again to use the saved selection.

For diagnostics, launch with `UFLINUX_FRAME_TRACE=1` and capture compositor
stderr to a file. Pass that file to `scripts/compositor-performance.py record`
with `--timing-log FILE`. Its `frame_clocks` section reports per-clock
presentation error, dispatch lateness, recovery time left, existing margin
and wakeup advance in microseconds during the measured interval. Tracing
adds I/O. Use matching settings for paired runs and leave it off for normal
use. Compare physical outputs at their actual rates to evaluate missed
refreshes, latency and resource use.

## Desktop shell

The Rust desktop uses the session service `org.uflinux.Compositor1` for
window tracking, activation, overview, display power, input devices, desktop
preferences and logout. The installed desktop and capture clients have private access
to layer-shell. The compositor reconciles dynamic workspaces after window
creation, removal or workspace changes and when the relevant preferences
change. Title, focus and minimization updates still reach the window tracker.
It wakes the panel for the initial list and when the sorted list changes.
A new Wayland window enters the desktop list once it has a buffer, so
thumbnail requests can use its actual dimensions. Portal enumeration and
X11 window tracking remain independent of this check.

The plugin places surfaces on their requested connectors,
reserves the panel work area and keeps menus and capture controls above windows.
The desktop hands wallpaper pixels to the plugin in a sealed memory file.
On a cache hit the desktop reads the frame once in 32 KiB chunks, hashing
the pixels as it writes them to the file. It checks the length and digest
before sealing and sending the file. A failed cache read falls back to decoding.
GTK draws the wallpaper if the upload fails.

Super opens Start on UFlinux and Eleven and Overview on Gate, GNOME and Ubuntu.
Super+Tab toggles Overview and Super+A opens the app grid in every layout.
Super+S opens Start search on UFlinux, Eleven and Gate. On GNOME and Ubuntu
it focuses the search field in Overview. Type to find apps, open windows, Settings
controls and files. File results follow your search preferences. Escape
clears a query, backs out of a folder or the grid, then closes Overview.

Swipe up with three fingers to see open windows, then up again for apps.
Swipe down to go back. With dynamic workspaces enabled, swipe sideways
with three fingers to switch workspaces or drag a window onto a thumbnail
in the strip. With virtual desktops disabled, windows spread directly across
Overview without a workspace frame or strip. Use the scroll wheel, two fingers or Page Up and Page Down
to change app pages.

Drag an app onto the center of another to create a folder, to the edge of
a tile to reorder, or to the dock to pin it. Right-click a folder to rename
or dissolve it. Removing a folder returns its apps to the grid. The desktop
saves this order separately from pins in `$XDG_CONFIG_HOME/uflinux/applications.json`.
Saving runs in the background. If a save fails, the desktop reports the
error and keeps the latest edits in memory. Reopening the grid or editing
it again retries the save. Edits can be lost if the session ends while
the file is still unwritable.

The panel stays interactive in Overview. Gate and Ubuntu keep the dock on
its configured edge, revealing it while Overview is open even with auto-hide
enabled. GNOME shows a bottom dock in Overview. UFlinux and Eleven retain
their taskbars without an extra launcher in Overview. When the taskbar shows a
full search box, typing in Overview displays the query there. With just a search
icon or no taskbar search, Overview displays its own field. Gate groups pinned and
running apps before a divider, followed by Overview and Show Applications.
When auto-hide is on, the dock only hides while a window on the current
workspace overlaps it. Move to the edge to reveal it. Moving a window updates
only that window's overlap with each smart dock. Workspace, visibility and
layout changes rebuild the list. Start, Search, Quick Settings and Calendar
open and close immediately. Button hover feedback and dock motion remain.

GTK builds Overview on demand. Mutter reuses the wallpaper texture and live
window clones during drags. Closing Overview releases the clones and the
window list subscription. A title change updates the visible caption and
accessible name in place. During a search, Tab and arrow keys select a
specific result. If new matches change the order, Enter still opens that
result while it remains in the list.

Super+Z opens the configured snap layouts.
Alt+Tab uses scene graph clones when previews are enabled. Navigate the
overview with the arrow keys or Tab and press Enter to activate a window.
Drag to the top center, including the exact screen edge, to reveal the layouts.
Release over a tile to snap. Escape cancels the drag. Drag to a corner for a quarter or a side for half the work area. The remaining
top edge maximizes the window when tiling is enabled. Super+Down
restores the floating bounds. Configure the gaps and layouts in Window Tiling.
Each open picker shares identical card textures and keeps the hit rectangles
of enabled tiles in screen coordinates. Selection changes update the previous
and new items. The cards move together and the picker stays open throughout
the top-center trigger area. Closing it releases its actors and cached geometry.

## Window motion

With motion enabled, snapping, maximizing and restoring interpolate from the
visible frame, including when the user reverses an animation. Normal speed
takes 145 ms. For Wayland windows the compositor waits up to one refresh
period, bounded to 4–16 ms, for Mutter to apply the matching client commit.
Tiles reflowing together on the same monitor share the earliest deadline.
The wait is asynchronous. A slow client leaves its previous buffer visible
and scaled to follow the animation. When the new buffer arrives, the
compositor updates its transform in the same frame and continues from the
visible bounds. A finished animation waits for any late buffer without
scheduling more frames. Xwayland uses Mutter's size change notifications.

Moving a window follows the pointer directly. Interactive resizing uses the
same bounded wait for the buffer and follows the requested bounds without
easing if the client falls behind. Disabling motion bypasses these effects.
Run `python3 tests/compositor-motion.py --hz 144 --drag` with the built
compositor on `PATH` to check painted geometry in a private virtual session.
Use `--decorated`, `--fractional` or `--xwayland` for additional client cases.

## Preferences and priorities

The Desktop page controls animations, priority, shortcuts, dynamic workspaces
and new-window rules. Pointing Devices supports individual mouse overrides. GTK uses Cairo
by default on software rendering. An explicit GSK renderer takes precedence.

The optional PAM hook creates a bounded cgroup v2 subtree for each eligible
local, RDP or Moonlight login. It keeps the login under its elogind session.
The privileged remote host stays outside the user's delegated subtree. Only
the authenticated desktop child enters the user's neutral group before exec.
Without delegation, the desktop still starts. No scheduler daemon, process
scan or third-party rule database is required.

CPU weights are relative shares among siblings under contention. They do
not limit an idle machine. The session has these groups.

| Group | CPU weight |
| --- | ---: |
| Compositor | 600 |
| Shell, lock screen and apps parent, each | 400 |
| Streaming | 300 |
| Neutral services | 100 |
| Unattended Store refresh | 20 |
| Bulk file indexing | 10 |

The two background workers request best-effort I/O priority 6 and fall back
to nice +5 without CPU delegation. Interactive searches, manual refreshes
and normal apps get no permanent boost. The streaming host, its VA-API
encoder and Wolf use separate root-managed streaming groups.

The shell, Files and Store use the same transient desktop entries for direct
launches. The unprivileged `uflinux-workload` launcher enters an app group
and replaces itself with the program. Children inherit the group, including
allocations made before the first window. Bus activation stays with GIO.
The compositor can group an unassigned native Wayland client on first focus.
X11 clients can use an existing app group. The apps subtree allows 256 groups
at one level. The launcher retries after removing empty groups on exhaustion
or PID reuse. PAM also cleans up on logout.

With **Prioritize the active app** enabled, 150 ms of stable focus raises the
app's weight from 100 to 400 within the apps parent. All interactive apps
use this policy, including Settings, Files and Store. Losing focus, minimizing,
locking or turning the preference off drops the boost. Fullscreen focus also
requests `dmem.low` protection for 90 percent of each reported DRM VRAM
region. This is a soft reclaim preference. It cannot reserve memory, transfer
existing charges or configure VRAM swap.

The sibling kernel build enables the device memory controller when available
and records `dmem` and `ttm_vram_protection` in build metadata. The latter
checks for upstream TTM low-protection and common-ancestor accounting.
Older trees lacking those changes need a separate backport. The compositor
can run without either controller.

## Capture and remote sessions

Taskbar and capture chooser thumbnails pass a bounding box in the private
`uflinux-thumbnail` option on a cursorless `uflinux-snapshot` window request.
Mutter paints the logical window frame directly into a proportional render
target, excluding client shadows. The taskbar requests at most 320 × 180 pixels.
The client also handles crop metadata and larger frames from older compositors.
Full-size screenshots retain the source resolution through conversion and apply
any requested crop afterward.

The built-in capture tool creates a Mutter ScreenCast session for its selected
display, region or window. It passes a connected PipeWire socket on standard
input and the selected node in `UFLINUX_PIPEWIRE_NODE` to the bundled
gpu-screen-recorder. The process owning the session closes it on exit.

Apps that use the XDG ScreenCast portal get the UFLinux sharing dialog for
displays, windows, and virtual displays. After approval, the portal opens a
Mutter capture session and the XDG frontend gives the app access to the
selected PipeWire streams. Apps can request remembered selections, which
require explicit user approval. Closing the app or locking the desktop ends
the share.

On a software renderer without DMA-BUF, GStreamer encodes H.264 using x264
and AAC for requested audio. Window video follows the source crop and keeps
a fixed canvas. A lost source ends the recording. The desktop and capture
tool use short-lived Mutter sessions for window thumbnails and still images.
GStreamer scales previews before CPU mapping. The separate RDS project selects the PipeWire backend with the
updated launcher and dependencies. It uses Mutter RemoteDesktop for input
and replaces the virtual monitor stream on resize. Its current encoder
interface still consumes CPU-readable RGBA. The Moonlight viewer inherits the private Wolf display and forwards
input to the same PipeWire session. Its 1920 × 1080 desktop scales to the viewer.
The desktop portal asks before sharing a screenshot of the primary display.
Pick Color returns one selected RGB sample. Global shortcut grants last for
one session and require an available preferred trigger.

## Validation and release checks

The compositor APK checks scheduling, ELF dependencies, keymaps and GTK
window actions in a software session. On a disposable image with the new
desktop, locker, gtk4-demo and swayidle installed, run the session smoke test.

```sh
python3 scripts/check.py
sh tests/mutter-session-smoke.sh
# Requires xdpyinfo and xmessage.
python3 tests/xwayland-smoke.py
```

The smoke test uses a private bus, two virtual displays and an isolated home.
It kills the test locker twice and checks that the session remains locked.
Run `python3 tests/desktop-overview.py` in a fresh virtual test session
with the desktop running and no open application windows. It checks
keyboard activation across title changes, reordered search results and
live preference changes.
Run `python3 tests/desktop-dock-overlap.py` in an empty single-output test
session with PipeWire, WirePlumber and GStreamer. It checks smart dock signals
during drags, maximization and Show Desktop with 1, 20 and 100 windows.
Run `python3 tests/desktop-thumbnail.py` in a 1920 × 1200 virtual test
session with PipeWire and WirePlumber to check all four edges of portrait
and landscape thumbnails at 100%, 125%, 150% and 200% scale.
The Rust integration tests `verify_virtual_display`,
`capture_virtual_monitor_and_thumbnail` and the RDS `headless_session`
require live services and are ignored by ordinary Cargo test runs.
The desktop tiling test also accepts `UFLINUX_TEST_TILING_HOTPLUG=1` to
remove a virtual output with the picker open and
`UFLINUX_TEST_TILING_MEMORY=1` to check memory and descriptor counts over
100 cycles after ten warm-ups. Run the memory check in isolation because
other sessions can change how shared pages count toward PSS.

For the capture smoke test, start an isolated test session with one virtual
1600 × 1000 display, PipeWire, WirePlumber and a single gtk4-demo-application
window. Leave the portal services and Settings daemon stopped. Run
`python3 tests/compositor-capture-smoke.py` with ffprobe installed. It exercises
all six targets, pause and resume, and window resize and closure.

Before promoting an image, validate the following on target hardware.

* Boot through Plymouth, login, OOBE and live installation. Check VT ownership,
  fallback graphics and transitions on internal and external panels.
* Exercise password unlock, suspend, output hotplug during lock, recovery
  after a locker crash and capture inhibition. Review the new session lock
  and PAM code independently.
* Compare presentation intervals under load across fixed and mixed VRR
  monitors. Check HDR, 6-bit SDR, rollback, discrete graphics and GPU copies.
* Inspect the session's CPU weights and device memory charges under VRAM
  pressure. Test the portal chooser and a complete authenticated RDS login.

## Global application menus

The desktop owns `com.canonical.AppMenu.Registrar` while the selected
[layout enables global menus](themes.md#global-menu). The compositor
advertises GTK shell menu support only while the desktop owns that name.
When the desktop exits, the session bus releases it and the compositor
withdraws the capabilities.

`MenuInfo` accepts a focused window ID and reports the connector, GTK
menu and action paths, Wayland DBusMenu address, XID and process ID.
Native DBusMenu clients use `org_kde_kwin_appmenu_manager` on their
Wayland surface. XWayland clients register the XID with the registrar.
The panel verifies the exporting process, prefers GTK exports, and
listens for menu updates only while the window has focus. It does not
infer a menu from the app name or inspect an app’s local widgets.
