# Desktop themes

Open **Settings → Appearance**. Dark UFlinux is the factory default. Select
**Light** or **Dark** independently of the theme. UFlinux offers nine accent
colors and remembers your choice when you switch to another family. Nord,
Catppuccin, Gruvbox, Rosé Pine, Solarized and Everforest each have their own
accent for each mode.

The desktop and Settings update immediately. Use **Undo** in the confirmation
to return to the previous palette. Reopen other apps and the browser if they
still show the old colors. **Restore default theme** resets the palette, accent
and effects. It preserves the light or dark preference, wallpaper, saved themes
and Flatpak choices.

## Create and share a theme

Select a starting theme and choose **Create theme** or **Duplicate**. Edit
both variants with the color buttons or enter hex values. The preview updates
as you edit. **Save and apply** checks text contrast against each background.
Use **Export** to save the pair in one JSON file. **Import** opens a copy in
the editor for review before saving.

Version 1 files contain a unique `name`, numeric `version` and two objects
named `light` and `dark`. Each object requires `window`, `text`, `view`,
`sidebar`, `header`, `card` and `accent` in `#RRGGBB` format. Text needs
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

**Blur and transparency** is off by default. It affects panels, popovers and
supported header bars. Document backgrounds remain solid. GTK 4.24 passes
blur regions to Mutter 51 over `ext-background-effect-v1`. The desktop uses
solid surfaces on software rendering and suspends the palette and effects
while high contrast is enabled. Older app runtimes may ignore the effects.

User preferences and saved themes live in `theme.json` and `themes.json`
under `$XDG_CONFIG_HOME/uflinux` (normally `~/.config/uflinux`). The browser
loads generated colors from the same directory for its controls and selected
internal pages. Websites keep their own colors.
