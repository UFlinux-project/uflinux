# Start menu

On UFlinux and Eleven, click Start on the taskbar or release either Super key
to toggle the launcher. Super opens Overview on Gate, GNOME and Ubuntu.
Super+R and Super+Space open Start on UFlinux, Eleven and Gate. On GNOME
and Ubuntu these shortcuts open Overview. Super+A opens the app grid in
every layout.
The Start menu runs in the resident GTK4 `uflinux-desktop` process, with
Papirus-Dark icons and the selected GTK theme. Login loads the application
catalog for the taskbar. The first opening builds the launcher and loads icons
as rows become visible.

Both Terminal shortcuts use Ptyxis and request a new window when available.
Right-click a desktop icon or use Menu or Shift+F10 to open it, show it in
Files, or move it to Trash. Escape dismisses the menu. Read-only desktops
disable Move to Trash.

The left column contains Files, Terminal, Settings and the default web browser
when installed. All Applications opens the alphabetical catalog. The Start menu
search box is off by default. Turn it on in Settings → Desktop → Show search in
Start menu. With search off, typing in Start opens taskbar Search with the text
you typed. This also opens Search when its taskbar control is hidden. Opening
Start alone skips the search service. On UFlinux and Eleven, typing in
Overview searches only when **Show search in Start menu** is on and taskbar
Search is set to **Search box** or **Search icon**. Gate, GNOME and Ubuntu
keep their own Overview search field. Super+S opens Search on UFlinux,
Eleven and Gate and focuses Overview search on GNOME and Ubuntu. Search shows
indexed applications first, then matching file and folder names from the file
manager's configured search roots. Applications launch through GIO
desktop-entry handling. Start and Search close immediately when you open an
application, file or folder. Launch failures appear in desktop notifications.
Files and folders open in their default applications.
Every result row shows its icon with the program or file name vertically centered
against it. In taskbar Search, use the **All**, **Apps** and **Files** tabs to
filter results. When the labels would be cut off, the tabs show just the
magnifier, grid and folder icons. The selected result’s actions appear on the right, or under **More
options** on smaller displays. The Files filter follows the file search setting.

Select your avatar or name at the top of the right column to open the user menu.
**User Settings** opens [Settings → Users](settings.md#users). **Lock** locks the
session immediately and is disabled in remote sessions. **Log out** asks for
confirmation. Escape closes the user menu and returns focus to the profile.

Below the profile are Home and configured XDG folders, Settings and Terminal.
Unavailable folders have an explanation. `xdg-user-dirs`
initializes standard folders during login and respects existing configuration.
Favorites are fixed; there is no tracking of recent files or applications.

The three round buttons at the bottom right are Suspend, Restart and Shut down.
Suspend is immediate.
Log out, Restart and Shut down all focus Cancel by default. Unavailable elogind
actions are disabled. Authorization errors appear in desktop notifications. Power-button policy remains in Settings.

Start focuses All Applications when its search box is off. When search is
available, it receives focus on opening. Arrow keys navigate results and Enter
opens the selection. Escape first cancels confirmation, then clears search,
returns from All Applications and finally closes the menu. Outside clicks close
it immediately. Start and the Network, Sound and Power menus replace each other while a full Settings
window can remain open.

`uflinux-desktop --start-menu [--output NAME]` opens or toggles the menu on the
specified monitor. With no monitor, UFlinux compositor selects the keyboard activation output.
Panel buttons supply their originating monitor. The transparent
layer captures outside clicks and the Start button while leaving other taskbar
controls usable. Output removal closes the menu. The card adapts to smaller
outputs and compositor scaling.

The desktop connects to the Settings state service and provides the session
polkit agent. Settings shortcuts open `uflinux-settings` in a separate process.
The native desktop harness exercises GTK controls, state and tray fixtures in a
private UFlinux compositor session. See the [validation report](desktop-prototype-validation.md)
for measurements and remaining release checks.

`uflinux-desktop --daemon` starts or ensures the hidden resident process.
`--hide` dismisses it, `--status` reports readiness and visibility, and `--quit`
ends it explicitly. Closing the menu cancels pending queries, drops the
search entry and provider subscriptions, clears result details, and resets selection and confirmations.
Start, Search, Quick Settings and the calendar open and close immediately,
even with desktop animations enabled. The shell reuses filters and actions
until it releases the hidden launcher. The usual timeout is five minutes. It drops to
60 seconds on low-memory systems and 30 seconds under memory pressure.
The shell keeps at most one hidden quick panel for 60 seconds, or 20 seconds on
low-memory systems, once active operations, authentication and submenus finish.
Desktop-file changes refresh the catalog and its path index even while hidden.
File hits arriving later leave unchanged application rows and their icons in
place. Removing a monitor dismisses its menu.

The taskbar has separate Network, [Bluetooth](bluetooth.md), Sound and Power buttons with Papirus-Dark symbolic
icons. They track connection, output volume and battery state. Sound includes
input/output and application controls; Power includes battery information,
brightness and power profiles. Network and Sound are tabbed — Wi-Fi, Ethernet
and VPN, or Output and Input — inside one fixed frame, so switching
tabs does not resize the flyout. The corresponding Settings page provides advanced
controls. Open a panel directly with `uflinux-desktop --panel network|bluetooth|sound|power
--output NAME`. The settings service reads system batteries and updates the panel
after device changes. Desktop systems use a bolt icon.

Beside the Start button, application buttons come from the pinned favourites in
`$XDG_CONFIG_HOME/uflinux/taskbar.json` plus the running-window groups. A first
session, which has no such file yet, starts from the web browser, Files and
Software, in that order. A dot below an icon indicates a running application.
The focused app has a rounded highlight and an accent-colored dot.
Right click opens a menu listing the group's windows with
a close button each. Apps advertising a new-window action offer New Window.
Other apps offer Activate when running and Open when closed. The menu also
allows pinning, unpinning and closing all windows. A missing pinned app can
still be unpinned after a failed launch. Resting the pointer on a running app opens a preview
with a tile for each window. Click anywhere on a tile to activate its window
or use the separate close button in the upper corner. All previews use the
same neutral background until hovered. Hover over a shortened title to read it
in full. When a group overflows, the side arrows and mouse wheel move one
window at a time. Narrow displays keep the horizontal scroller instead.

Settings → Appearance → Window previews controls both these
images and UFlinux compositor's Alt+Tab previews. With previews disabled, hover cards
retain window titles and the switcher omits thumbnail images.
Drag an app from Start or the Applications page in Files to the desktop to
create a symbolic link. Drop it between taskbar launchers to pin it there.
Dragging a pin changes its position on the taskbar. Pins stay on the taskbar.

Ctrl-click or drag a rectangle to select several desktop icons. Drag the
selection to move the group. The outlines show the nearest free space that
preserves the layout. A group stays put if it cannot fit. Only a single
installed app shortcut can move from the desktop to the taskbar at a time.

Dragging a desktop shortcut for an installed app to the taskbar moves any
existing pin to the drop position. Once the order is saved, the desktop
shortcut goes to Trash. Standalone launchers stay on the desktop.

The clock opens a popover with a
month-navigable calendar and a notification centre that reads Mako's list while
the popover is open and dismisses notifications individually or together. Mako
itself is styled as dark rounded cards grouped by summary, anchored bottom-right
above the panel.

The taskbar starts preparing a preview after 80 ms of hover. The first card
opens at the 250 ms dwell even if snapshots are pending. Moving to a different
running app reuses the same popup on that monitor with a 100 ms handoff.
Activation and close buttons work immediately. A fixed-size icon placeholder
keeps buttons in place when the image arrives. The pointer has 250 ms to
cross between a button and its card.

Each new hover requests fresh snapshots of visible windows. The worker
serializes source buffers across monitors, spaces requests by at least one
nominal refresh period and allows four captures per rolling second. It exits
after each batch. Closing a card cancels pending work and releases images.
There is no background refresh or cache between hovers.

A card retains up to eight 320 × 180 RGBA images, at most 1.76 MiB of raw
pixels. Across monitors, preview images share an 8 MiB budget that drops to
4 MiB on low-memory systems and 2 MiB under memory pressure. Offscreen images
are evicted first and recaptured when scrolled back into view.
The Wayland image capture path caps a full-resolution preview source at 64 MiB,
or 16 MiB on low-memory systems. The desktop enables low-memory mode at 2 GiB
of RAM or less, or when launched with `UFLINUX_PREVIEW_LOW_MEMORY=1`.
Regular screenshots keep their original limits. Unsupported,
oversized, minimized and ambiguous windows fall back to icons and titles.
Alt+Tab rendering is handled directly by UFlinux compositor.

StatusNotifier icons sit behind a single chevron at the right end of the taskbar,
like the hidden-icons flyout on Windows, so background apps never push the clock
off a narrow panel. The chevron is hidden while no item is registered and its
tooltip and accessible name report how many icons are behind it. The flyout is a
grid of square icons above the panel, four to eight columns wide depending on the
output, and scrolls once it grows taller than the flyout allows. Left click activates
an item, or opens its menu when it declares `ItemIsMenu`; right click always opens
its menu; scrolling over an icon sends its `Scroll` event. Only one tray menu is
open at a time, and the flyout stays open while one of its menus is up.
