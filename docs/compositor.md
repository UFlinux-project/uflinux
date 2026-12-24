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
`/usr/libexec/uflinux-compositor`, the session launcher. The desktop uses native Wayland with
Xwayland available. If backend startup fails before the session client runs,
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

`UFLINUX_FRAME_SCHEDULER=adaptive` is the default. Each eligible fixed-rate
frame clock tracks presentation lateness separately. After a half-period miss
it increases the dispatch margin for 4, 16 or 60 frames, capped at two seconds.
After at least two seconds without valid feedback, the next sample starts a
new sequence. An isolated miss gets four frames of recovery. Recovery needs
no idle timer. The scheduler keeps the presentation target and skips the
adjustment for throttled or previously direct-scanned frames. VRR uses Mutter's variable clock. Use
`mutter` for the upstream scheduler or `immediate` to dispatch eligible frames
as early as possible for comparison.

## Shell and priorities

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

Super opens Start, Super+Tab shows the overview and Super+Z opens the
configured snap layouts.
Alt+Tab uses scene graph clones when previews are enabled. Navigate the
overview with the arrow keys or Tab and press Enter to activate a window.
Drag to the top center, including the exact screen edge, to reveal the layouts.
Release over a tile to snap. Escape cancels the drag. The rest of the top
edge maximizes the window when tiling is enabled. Super+Down
restores the floating bounds. Configure the gaps and layouts in Window Tiling.
Each open picker shares identical card textures and keeps the hit rectangles
of enabled tiles in screen coordinates. Selection changes update the previous
and new items. Closing the picker releases its actors and cached geometry.

The Desktop page controls animations, priority, shortcuts, dynamic workspaces
and new-window rules. Pointing Devices supports individual mouse overrides. GTK uses Cairo
by default on software rendering. An explicit GSK renderer takes precedence.

The optional greetd PAM module creates a bounded cgroup v2 hierarchy for
eligible local logins. The menu and panel move newly spawned processes there
when GIO supplies a PID. Native Wayland windows can also be grouped on focus.
After 150 ms of stable focus the app gets CPU weight 400. On loss of focus
the weight returns to 100. A focused fullscreen group requests soft protection
via `dmem.low` for 90 percent of each reported DRM VRAM region. This is a
reclaim preference. It cannot reserve memory or move previously charged
allocations. No per-app boost applies without delegation.

The sibling kernel build enables the device memory controller when available
and records `dmem` and `ttm_vram_protection` in build metadata. The latter
checks for upstream TTM low-protection and common-ancestor accounting.
Older trees lacking those changes need a separate backport. The compositor
can run without either controller.

## Capture and remote sessions

Taskbar and capture chooser thumbnails scale each frame to the requested
size before converting it to RGBA. Full-size screenshots retain the source
resolution through conversion and apply any requested crop afterward.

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
```

The smoke test uses a private bus, two virtual displays and an isolated home.
It kills the test locker twice and checks that the session remains locked.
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
