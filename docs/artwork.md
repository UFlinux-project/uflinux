# Original UFLinux artwork

This desktop draws on the icon theme and default wallpaper selected by the
[original UFLinux configuration](https://github.com/UFlinux-project/main/blob/067f3069b20f78995920d30795d48d36c96fcdf7/config/includes.chroot_before_packages/etc/dconf/db/local.d/00_uflinux_defaults):
Papirus and GNOME's `Dark_Ivy.jpg`. Those assets were third-party artwork used by
the original distribution, rather than artwork authored by UFLinux.

GTK3, GTK4 (including the sign-in screen) and Mako select Papirus-Dark from Alpine's signed
`papirus-icon-theme` package on x86_64, aarch64 and riscv64. PowerPC defaults to
Adwaita to fit the live filesystem's inode budget. The desktop shell uses the
GTK icon theme for its application icons. Personal preferences can override the
packaged defaults.

UFlinux packages the upright and italic variable fonts from Canonical’s
[Ubuntu Sans](https://github.com/canonical/Ubuntu-Sans-fonts) and
[Ubuntu Sans Mono](https://github.com/canonical/Ubuntu-Sans-Mono-fonts)
repositories under the Ubuntu Font Licence. Both default to 10 pt. The interface
uses weight 450 for body text and 500–600 for controls and headings. Ptyxis
inherits the system monospace preference. Noto provides regional CJK faces,
symbols and color emoji. Symbols Nerd Font Mono covers terminal icons.
See [Settings](settings.md) for rendering options and [GRUB](bootsplash.md#boot-menu)
for the fixed boot fonts.

The pointer uses the Adwaita dark scheme of the `simp1e-cursors` theme, built
from the pinned upstream source in `aports/simp1e-cursors`. Only the base theme
and that variant are generated, so the recipe is a trimmed copy of Alpine's
`testing/simp1e-cursors`: the package is not in the pinned release's main and
community repositories, and Alpine's 49 scheme subpackages would be wasted
space. The variant ships as its own `simp1e-cursors-adw-dark` package, which
depends on the base `simp1e-cursors` package so that selecting the variant also
pulls the scheme it extends. GTK and GSettings pick it up from the drop-ins
below. The compositor launcher exports the matching cursor theme.

See [Desktop themes](themes.md) for changing the default colors and effects.

GTK3 and GTK4 apps use `adw-gtk3-dark` from Alpine's signed `adw-gtk3` package.
Both toolkit versions receive the theme name and dark preference through their
XDG `settings.ini` files and matching GSettings schema defaults. GTK3 on Wayland
reads the desktop schemas when installed, taking precedence over `settings.ini`;
the packaged schema override keeps the theme, icons, cursor and font consistent and
selects the dark color scheme. User GSettings preferences for GTK3 and personal
`settings.ini` files for GTK4 still take precedence. The Settings window and desktop quick panels
use libadwaita and follow the session colour scheme. The inline tabs use the icon
theme, with five Papirus symbolic fallbacks bundled for minimal installations.
The Power mode selector bundles the Papirus leaf and speedometer
alongside GNOME’s Adwaita scales for Balanced.
No global `GTK_THEME` override is set,
so personal themes and accessibility preferences can take precedence. The theme
package version and hashes are recorded with the image's resolved APK inventory.
GTK draws client-side header bars. Mutter handles server-side decorations
for X11 windows through its frame helper.

Six original GNOME 3.38 wallpapers are installed without image modifications in
`/usr/share/backgrounds/uflinux/`: Dark Ivy, Cold Warm, Endless Shapes, Road and
the two Symbolics images. This subset has explicit upstream attribution and fits
the Settings app's 16-megapixel image limit. Dark Ivy is the login default;
Appearance's wallpaper chooser starts in the bundled collection. Restore default
wallpaper also selects Dark Ivy. No GNOME desktop or settings daemon is needed.

The simplified leaf logo is copied unchanged from the
[UFLinux website](https://uflinux.org/assets/logo.svg) on 17 November 2026.
It appears on the taskbar Start button and the boot splash fallback. The imported
SVG is checked against the exact upstream bytes recorded in
`config/artwork.lock.json`. Settings uses the theme's `preferences-system` gear
icon instead of branded artwork, so its icon follows the user's icon theme.

The GNOME 3.38.0 source archive URL and SHA-512 are pinned in
`config/sources.lock.json` and APKBUILD. Its SHA-256 was also checked against
GNOME's published checksum file. The package builder retains the archive with
other rebuild inputs, and APKBUILD verifies it during extraction. No wallpaper
is fetched at login. Papirus versions and APK hashes are recorded in each image's
normal resolved-package inventory.

The website SVG contains no license notice; its source is recorded in the
artwork notice. Dark Ivy is by Garrett LeSage; Endless Shapes and
the Symbolics images are by Jakub Steiner, under CC BY-SA 3.0. Cold Warm is by
invisiblepower and Road by Joshua Welch, under CC0. The exact GNOME attribution
and license notice, GPL text and artwork notice are installed in
`/usr/share/licenses/uflinux-defaults/`.

The package/desktop verification suite checks Papirus-Dark and branded icon lookup,
SVG rendering, every bundled image's dimensions, bounded previews, the Start
configuration and actual wallpaper drawing by the resident desktop. Historical ISO checksums and
measurements in earlier validation documents describe their original artifacts;
these defaults take effect in subsequent builds.

Local validation on 8 November 2026 passed rebuilt UFLinux/Settings packages,
fresh signed installation of the 21-package closure, the artwork rendering checks
and the complete headless desktop suite. Papirus availability checks passed for
the then-supported eight architectures; 38 Python tests, Rust package tests, ShellCheck and
workflow linting also passed. Reports and screenshots are in
`.cache/artwork-out/checks/x86_64/`. The other architectures and a new ISO were
not built during this artwork change.

The adw-gtk3 follow-up also passed independent GTK3/GTK4 theme probes and the
full native desktop suite. Reports are in `.cache/adw-out/checks/x86_64/`.

The [startup animation](bootsplash.md) also uses the simplified website leaf logo.
