# Desktop themes

## Desktop layout

Choose a layout in **Settings → Appearance** or during setup. The layout and
palette are independent, including custom palettes. The previews use the
current colors. Switching layouts preserves pinned apps and remembers the
edge and visibility settings for each layout.

| Layout | Desktop controls | Super |
| --- | --- | --- |
| UFlinux (default) | Taskbar on any edge, initially at the bottom | Start |
| Eleven | Centered taskbar on any edge | Start |
| Gate | Top panel and floating dock, initially at the bottom with auto-hide | Overview |
| GNOME | Top panel with Activities and a centered clock | Overview |
| Ubuntu | Top panel and dock, initially visible on the left | Overview |

Gate’s leaf opens Start. The magnifying glass beside it opens Search.
The active app’s name follows. Click it for app and window actions.
Ubuntu and GNOME have Activities and a centered clock. Open Activities
and type to search. All three layouts support the full-screen
[Overview and app grid](compositor.md). Gate and Ubuntu allow a left,
right or bottom dock with optional auto-hide.
Gate hides its dock only when a visible window overlaps it.
Move the pointer to the edge to reveal a hidden dock. Network, Bluetooth,
sound and power remain separate buttons on the panel in every layout.

### Global menu

In **Settings → Appearance → Desktop layout**, turn **Global menu** on
or off separately for Gate and GNOME. Gate starts with it on, GNOME with
it off. Menus appear after Search on Gate and after Activities on GNOME,
only on the monitor with the focused window. Open **More** for headings
that do not fit. If an app does not export a menu, click its name for
window actions and use its own controls for everything else.

When the switch is off, Gate keeps the name and window actions. GNOME
hides both. Apps decide whether to hide their own menus and some check
for a global menu only at startup.

## Palettes

Open **Settings → Appearance**. Dark UFlinux is the factory default. Select
**Light** or **Dark** independently of the theme. UFlinux offers nine accent
colors and remembers your choice when you switch to another family. Nord,
Catppuccin, Gruvbox, Rosé Pine, Solarized and Everforest each have their own
accent for each mode.

Four more themes provide light and dark colors.
**Ten** uses square corners, thin borders and Windows 10 blue. It follows
the system switch. **Eleven** uses soft shadows and rounded neutral cards.
**Gate** uses cool grays with soft shadows. **Glass** uses blue tints,
rounded corners and stronger transparency across all backgrounds.
Eleven, Gate and Glass turn transparency on whenever blur is available.

The desktop and Settings update immediately. Use **Undo** in the confirmation
to return to the previous palette. Reopen other apps and the browser if they
still show the old colors. **Restore default theme** resets the palette, accent
and effects. It preserves the light or dark preference, wallpaper, saved themes
and Flatpak choices.

## Create and share a theme

Select a starting theme and choose **Create theme** or **Duplicate**. Edit
both variants with the color buttons or enter hex values. The preview updates
as you edit. **Save and apply** checks text contrast against each background.
Choose **Follow system**, **Always on** or **Always off** under
**Transparency**. A forced choice disables the global switch and shows the
effective state. Selecting a theme that follows the system restores the
previous switch setting.

On each of the Light and Dark tabs, adjust window and desktop transparency
independently. The split-color samples show the tint over two backgrounds.
At 0% the background is solid. At 100% its color disappears and the underlying
surface shows through the blur. Text, icons and focus indicators remain
visible. Nested surfaces can show the parent background. In split windows the sidebar
level covers the title and folder list together. The header level controls the
main toolbar. Libadwaita tab overviews use the window and text colors with the
**Overview and snap layouts** transparency level. Use **Reset
transparency levels** to restore the starting theme’s levels for that tab.

Use **Export** to save the pair in one JSON file. **Import** opens a copy in
the editor for review before saving.

Version 1 files contain a unique `name`, numeric `version` and two objects
named `light` and `dark`. Each object requires `window`, `text`, `view`,
`sidebar`, `header`, `card` and `accent` in `#RRGGBB` format. The optional
`sidebar_transparency` integer ranges from 0 to 100 and defaults to 20
for both variants, including previously saved themes. The optional family
fields are `policy` (`follow`, `on` or `off`) and `base` (preset ID for
styling and resets, 0 through 10). Their defaults are `follow` and 0.
Each variant can supply a `transparency` array of 15 integer percentages.
The table gives array order and default percentages. The sidebar is stored
separately for compatibility.

| Background | Original | Ten | Eleven | Gate | Glass |
| --- | ---: | ---: | ---: | ---: | ---: |
| Window | 0 | 0 | 5 | 12 | 45 |
| Content | 0 | 0 | 0 | 5 | 30 |
| Header | 12 | 5 | 12 | 25 | 55 |
| Card | 0 | 0 | 5 | 12 | 35 |
| Taskbar | 16 | 25 | 20 | 35 | 70 |
| Start | 16 | 15 | 18 | 28 | 55 |
| Search | 16 | 10 | 15 | 25 | 50 |
| Quick settings | 16 | 15 | 20 | 30 | 55 |
| Menus and popovers | 10 | 10 | 15 | 25 | 50 |
| Dialogs | 0 | 0 | 5 | 15 | 35 |
| Notifications and clock | 16 | 10 | 15 | 25 | 45 |
| Volume and brightness | 16 | 15 | 20 | 30 | 55 |
| Buttons and inputs | 0 | 0 | 5 | 10 | 25 |
| Overview and snap layouts | 4 | 10 | 15 | 25 | 50 |
| Lock and sign-in cards | 10 | 10 | 15 | 20 | 35 |
| Sidebar (separate) | 20 | 15 | 20 | 35 | 65 |

Text needs
at least 4.5 to 1 contrast. UFlinux derives readable accent text and status
colors. Imports are limited to 16 KiB and accept no CSS, scripts or paths.

## Lock and sign-in

The session lock uses your desktop colors. **Settings → Users → Manage →
Sign-in theme** controls the next local and Moonlight sign-in on this machine.
Saving requires administrator authentication. The system service validates
the palette and stores a separate copy in `/etc/uflinux/sign-in-theme.json`.
Editing or deleting a personal theme leaves that copy unchanged.

## App support and effects

GTK 4, libadwaita and adw-gtk3 use managed color definitions in their
`gtk.css` files. The session service preserves personal CSS after its marked
block. The portal also reports the mode and accent. Applications with their
own styling can override these preferences.

**Flatpak themes** is enabled by default. Turn it off globally or for individual
applications to remove their managed styles. UFlinux writes inside each app's
own configuration directory without granting access to the host configuration.
GTK 3 Flatpaks need the matching `org.gtk.Gtk3theme.adw-gtk3` and
`org.gtk.Gtk3theme.adw-gtk3-dark` runtime extensions for full support.

**Blur and transparency** is off by default. Supported GTK 4 backgrounds
use a 12 px blur. Only the sign-in and lock cards use the login level.
The lock screen keeps its full cover. GTK 3 receives colors and compatible
corner styling. Browser chrome receives tints where supported.
GTK 4.24 passes
blur regions to Mutter 51 over `ext-background-effect-v1`. The desktop uses
solid surfaces on software rendering and suspends the palette and effects
while high contrast is enabled. Older app runtimes may ignore the effects.

User preferences and saved themes live in `theme.json` and `themes.json`
under `$XDG_CONFIG_HOME/uflinux` (normally `~/.config/uflinux`). The browser
loads generated colors from the same directory for its controls and selected
internal pages. Websites keep their own colors.
