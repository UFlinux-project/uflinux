# UFLinux Settings

See [Desktop themes](../docs/themes.md) for palettes, custom themes, Flatpak settings and sign-in colors.

See [Bluetooth](../docs/bluetooth.md) for radio activation, supported models, the module protocol and test instructions.

The Settings window (`app/`) and desktop quick panels (`ui/`) share Rust
page sources and libadwaita controls in `shared/`. The standalone window
owns search, navigation and detailed pages. The resident desktop builds
quick panels on demand and keeps a bounded cache of hidden panels.
The same quick controls support the standalone `--panel` path.

A separate GLib/GIO service maintains user-session
state, ConnMan authentication and display rollback. The privileged system helper
uses polkit and normally exits after 45 idle seconds; saved additional routes keep
its ConnMan subscription alive. Authentication uses libpolkit-agent-1 and PAM.

The Settings sidebar searches a local index of pages and controls. Ctrl+F
focuses search, Up/Down selects a result, Enter opens it and Escape clears the
query. When adding a setting, update `app/src/search.rs` with its page id,
label, target and synonyms. Targets are native preference row/group titles,
named widgets or tab ids. Only rows explicitly marked as subpages are activated.

Open `uflinux-settings`, use `--page network|bluetooth|displays|graphics|audio|power|performance|default-apps|datetime|language|appearance|desktop|tiling|screen-capture|remote-desktop|printing|users|nvidia|about`,
or `--panel network|bluetooth|sound|power --output DP-1` for the taskbar menus.
`--page nvidia` opens the NVIDIA Graphics tab inside Graphics.
`--quick-settings` remains an alias for the Network panel. CLI hotkeys use
`uflinux-settingsctl volume 5`, `brightness -5`, and `mute`. `status` prints JSON.
`request` reads one typed JSON request from standard input; passwords must never
be put in command arguments. Types and validation live in `core/src/model.rs`.

### Desktop and taskbar

| Shortcut | Action |
| --- | --- |
| Super | Toggle Start on UFlinux and Eleven, Overview on Gate, GNOME and Ubuntu |
| Super+S or the Search key | Search in Start on UFlinux and Eleven, or Overview on Gate, GNOME and Ubuntu |
| Super+A | Open the full-screen applications grid |
| Super+Tab | Toggle Overview |
| Super+Ctrl+Left or Right | Switch desktops |
| Super+Ctrl+Shift+Left or Right | Move the focused window and follow it |
| Super+D | Minimize or restore windows on the current desktop |
| Super+I | Open Settings |

`uflinux-desktop --start-menu` and `uflinux-desktop --search` both accept
`--output DP-1`. The Settings `--start-menu` option still forwards to Start.
Start keeps a launcher catalog for browsing, favorites, icons and activation.
All typed queries go to the UFlinux Files service `org.uflinux.Search1`.
If the service is unavailable, browsing still works. Use **Try again** after
restoring the service. In Search, use Up and Down to preview matches and
Enter to open one. Narrow displays collapse the search box to an icon and
move actions from the preview pane into **More options**. The Start profile
button opens User Settings, Lock and Log out. User Settings uses the existing
`--page users` route.

Open **Settings → Appearance** to select a layout, panel edge and dock visibility.
Open **Settings → Desktop** to choose taskbar controls, file search options,
desktops, a hot corner and animation preferences. The hot corner starts off.
Single desktop is the default. Dynamic mode keeps an empty desktop at the end up to the 32-desktop limit.
Minimized windows keep their desktop alive. Single desktop mode brings all
windows together. Pinned apps remain visible with either running-app filter.
Automatic reduced motion disables effects on software and unknown renderers.
The session writes the compositor preferences to `uflinux-desktop.toml`.

The session D-Bus service `org.uflinux.Settings1` exports `GetState`,
`GetCachedState` and `Execute` on `/org/uflinux/Settings` and emits `Changed`.
Both reads return the same JSON snapshot. Use `uflinux-settingsctl status --cached`
for monitoring and narrow clients. Cached reads never initiate discovery.
Settings requests a fresh reading for the active page through `RefreshPage`.
The original `status` command still initiates full discovery on first use. JSON payloads are constrained by the shared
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

Display changes require confirmation within 15 seconds. Pila 0.15 supports SDR.
HDR and mirroring controls are unavailable. Brightness requires a kernel backlight
or a responding DDC/CI display.
Additional routes use protocol 242 and only recorded routes are removed. Wallpapers
are local files with a 16-megapixel/32-MiB limit; previews are downscaled and the
resident desktop draws the wallpaper itself, so no separate background client runs.

`screencapture/` is the Print Screen tool shipped as the `uflinux-screencapture` package.
It starts on demand and reads preferences from the Settings service over session D-Bus.
The toolbar captures screens, windows and areas using Mutter and PipeWire.
Screenshots go to the configured folder and can also be copied to the clipboard.
`uflinux-screencapture --screenshot --target screen` captures directly.
`uflinux-screencapture --record --target window` opens a window picker.
The desktop panel provides pause, resume and stop controls. The command
`uflinux-screencapture --stop` also finishes the recording.

Build with `cargo build --workspace --release --locked`; packaging uses frozen
resolution and cargo auditable. Run `cargo test --workspace --locked`. Generate
the verified distribution source with `python3 scripts/settings-source.py --update`
from the repository root after editing sources. Hardware and memory claims require
the integration/VM tests; a successful compile is not hardware certification.

The window uses a collapsible sidebar and a header bar with search. The
desktop's `button-layout` preference supplies the window button layout.
The application icon is the themed `preferences-system` gear, so it follows the
user's icon theme (Papirus-Dark by default) instead of branded artwork; the UFLinux
leaf logo remains on the taskbar Start button and the boot splash, with its source
attribution in `config/artwork.lock.json` and aports/uflinux/artwork-NOTICE.

## Language & Region

Open `uflinux-settings --page language`. Search for a native name, a translated
name or a code such as `cs_CZ` or `cz:qwerty`. The two installers use the same
locale and keyboard choices. Selecting a locale without an installer catalog
leaves the wizard in English and retains the chosen installation locale.

The guided installer writes machine defaults to `/etc/uflinux-locale`,
`/etc/uflinux-region` and `/etc/uflinux-keyboard`. A missing region or
`auto` follows the display language. The settings service saves user overrides
in `$XDG_CONFIG_HOME/uflinux/localization.json` (normally under `~/.config`).
Empty overrides inherit the machine defaults. Logging in again applies the
saved choices to the desktop and new D-Bus clients. Personal Pila configuration
takes priority over the managed keyboard preferences.

Build the locale crate with ICU and libxkbcommon development headers. Alpine
tests require `icu-data-full` and `xkeyboard-config`. Install
`xkeyboard-config-lang` for translated layout descriptions. The desktop
package also builds `libuflinux-format.so.1` from the ICU adapter. Files and
Store load it on first use and keep their original formatting on standalone
systems. The formatter uses Unix seconds for times and dates, and accepts a
decimal precision from zero to three for numbers. Each thread reuses its
formatters until exit. See [the translation guide](po/README.md) for catalogs.
