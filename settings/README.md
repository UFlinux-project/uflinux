# UFLinux Settings

Rust, and two interfaces of one codebase: the window is libadwaita, the taskbar
popups are plain GTK4. Neither pulls in a webview or a GNOME settings daemon, and
the window exits when its last page closes.

The window (`app/`) and the library the resident desktop shell links (`ui/`)
compile the same page sources (`shared/`) twice, against two widget backends of
one contract in `widgets.rs`. That is what keeps libadwaita out of the process
that lives for a whole login session: a feature could not, because cargo unifies
features across the dependency graph, so the boundary had to be a crate boundary.

A separate GLib/GIO service maintains user-session
state, ConnMan authentication and display rollback. The privileged system helper
uses polkit and normally exits after 45 idle seconds; saved additional routes keep
its ConnMan subscription alive. Authentication uses libpolkit-agent-1 and PAM.

Open `uflinux-settings`, use `--page network|displays|audio|power|default-apps|datetime|appearance|screen-capture|printing|nvidia|about`,
or `--panel network|sound|power --output DP-1` for the taskbar menus.
`--quick-settings` remains an alias for the Network panel. The separate resident
launcher runs as `uflinux-desktop start-menu [--output DP-1]`, toggling the
ArcMenu-inspired launcher. It prepares its fixed
favorites and application search while hidden at login. The old Settings
`--start-menu` option forwards to that launcher for compatibility.
Either Super key toggles Start; Super+I opens Settings. CLI hotkeys use
`uflinux-settingsctl volume 5`, `brightness -5`, and `mute`. `status` prints JSON.
`request` reads one typed JSON request from standard input; passwords must never
be put in command arguments. Types and validation live in `core/src/model.rs`.

Session D-Bus: `org.uflinux.Settings1`, object `/org/uflinux/Settings`, `GetState`
and `Execute`, with a `Changed` signal. JSON payloads are constrained by the shared
Rust enums; unknown operations and oversized requests are rejected. System D-Bus
uses `org.uflinux.Settings.System1`, object `/org/uflinux/Settings/System` and an
independently authorized `Execute` method. These are version-1 project interfaces.

ConnMan owns IP addresses, DHCP, DNS, connection policy and time synchronization
through its built-in SNTP client. iwd only handles Wi-Fi
authentication. Settings may switch synchronization on and off through ConnMan's
clock API, which ordinary users may not mutate; only the root helper reaches it,
after polkit. Timezone remains manual in ConnMan, because Settings owns it.
Enterprise profiles require a CA and server domain. Saved network
credentials are machine-wide in root-protected ConnMan/iwd storage.

TLP provides Power saver, Balanced and Performance modes, with a persistent
selection. Alpine's TLP 1.10 package includes the profile commands introduced in
1.9; no tlp-pd or power-profiles-daemon runs alongside this service. Profiles are
available in Settings and the taskbar Power menu, or through `uflinux-settingsctl power-profile
balanced`. Physical power-button behavior is configured only in Settings, with
separate AC/battery choices. A small OpenRC service explicitly runs BusyBox acpid;
elogind ignores the physical power key and performs the requested power action.
Only KEY_POWER presses are mapped; releases, repeats and other events are ignored.
Shutdown/sleep inhibitors are checked and unsupported suspend is rejected.
`uflinux-settingsctl system-request` accepts a typed SystemAction on stdin for
console administration; the system helper still enforces polkit authorization.

Display changes require confirmation within 15 seconds. HDR is a global request
to labwc, not a claim of per-monitor activation. Mirroring is unavailable on this
compositor. Brightness requires a kernel backlight or a responding DDC/CI display.
Additional routes use protocol 242 and only recorded routes are removed. Wallpapers
are local files with a 16-megapixel/32-MiB limit; previews are downscaled and the
resident desktop draws the wallpaper itself, so no separate background client runs.

`screencapture/` is the Print Screen tool shipped as the `uflinux-screencapture` package.
It starts on demand and reads preferences from the Settings service over session D-Bus.
The overlay captures screens, windows, and dragged areas through Labwc's image capture
protocol. Screenshots go to the configured folder and can be copied to the clipboard.
`uflinux-screencapture --screenshot --target screen` captures directly, while the window
and area targets open their selectors. Screen and area recording use `gpu-screen-recorder`.
Click the taskbar timer or run `uflinux-screencapture --stop` to stop a recording.

Build with `cargo build --workspace --release --locked`; packaging uses frozen
resolution and cargo auditable. Run `cargo test --workspace --locked`. Generate
the verified distribution source with `python3 scripts/settings-source.py --update`
from the repository root after editing sources. Hardware and memory claims require
the integration/VM tests; a successful compile is not hardware certification.

The window keeps its navigation sidebar visible at all times and puts the settings
search field in the header bar, with minimize, maximize and close. The libadwaita
header takes that button layout from the desktop's `button-layout` setting rather
than hard-coding it, so the image sets the layout in its GSettings override; the
plain GTK shell, which has no such convention to follow, pins the same layout in
code.
The application icon is the themed `preferences-system` gear, so it follows the
user's icon theme (Papirus-Dark by default) instead of branded artwork; the UFLinux
leaf logo remains on the taskbar Start button and the boot splash, with its source
attribution in `config/artwork.lock.json` and aports/uflinux/artwork-NOTICE.
