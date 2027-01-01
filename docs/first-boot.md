# First boot and OEM setup

[UFlinux Setup](https://docs.uflinux.org/first-boot/) creates the first owner
of a preinstalled system. The [installer](installing.md) offers **OEM installation**
in its graphical and text interfaces. The mounted-target CLI accepts `--oem`
in place of `--user`. It defers the hostname, account, regional preferences and
software suites to the owner. After installation, shut down and remove the media.

On [device images](device-images.md) the first boot starts directly in setup.
The owner chooses their language, region, keyboard, time zone and network,
creates an administrator account, chooses a [layout and theme](themes.md)
and selects optional software. Offline setup
works without any suites. **Get Started** opens the desktop or completing
console once. Later logins use the ordinary password prompt.

On **Personalize your desktop**, **Use defaults** starts on. It selects dark
mode with the UFlinux layout and theme. Turn it off to customize these
choices. Switching it off again restores your last choices during setup.

Graphical first boot uses the Settings Network page, including hidden and
enterprise Wi-Fi, advanced Ethernet and Wi-Fi settings, additional routes and
WireGuard. Settings shows the owner's saved connections after sign-in.

## Package boundaries

| Package | Responsibility |
| --- | --- |
| `uflinux-oobe` | GTK and text setup, privileged backend, first-boot session and console helpers, icons and translations |
| `uflinux-setup-common` | Shared Python package catalog, progress reporting, download commands and preference writers |
| `uflinux-defaults` | Desktop defaults and the greetd session selector |
| `uflinux-install` | Live installation, storage operations and preparing the destination |

The independent `uflinux-oobe` build uses the same deterministic Cargo workspace
archive as `uflinux-install` and Settings. It packages only its own executables and data. Its Rust
frontends share the wizard libraries with the installer. Its private backend accepts
a validated `SetupRequest` on standard input and rejects storage and bootloader
fields. The live installation backend handles those operations separately.

The `uflinux-oobe` gettext domain is built from `settings/po/oobe`. See the
[translation guide](../settings/po/README.md) for extraction and coverage checks.

## Image assembly and activation

Include the signed `uflinux-oobe` package in the installation media repository.
Add it to the target world for an OEM installation or device image. Once the
fresh target has its normal local and serial getty entries, run
`/usr/libexec/uflinux-oobe-prepare` **inside that target**. The image builder
and installer already perform this step. Never run it in an upgrade hook.

Preparation rejects existing personal accounts, locks root, grants temporary
network access to the greeter, configures the console launchers and writes
`/var/lib/uflinux/oobe/pending`. A temporary doas rule permits the greeter to
run only `/usr/libexec/uflinux-oobe-backend --apply`. Installing or updating the
APK alone leaves setup inactive.
While setup is pending, the Settings system helper allows the greeter to save
protected Wi-Fi profiles and additional routes. The authorization expires when
the pending marker is removed.

On boot, greetd starts the GTK wizard through the OOBE role of `uflinux-compositor`.
Language suggestions and manual keyboard changes update the keymap in place.
Test the layout on the keyboard page before entering credentials. Changing
layouts clears both account password fields. The text wizard is
available on tty2 and the board’s serial console. The first wizard to leave
Welcome holds an exclusive lock on the marker. Return to Welcome to switch
consoles. A process exit releases the lock.

The [software suites](installing.md#software-suites) are shared with the live
installer. Select any whole suite to download its apps or continue with all
suites unchecked. **Email client** downloads Hylki and adds **Email** and
**Calendar** to the Start menu. If you skip it, install Hylki later in Software
or run `doas apk add hylki`.

## Completion and recovery

The worker records completed suites and, when account creation begins, the
username in a private progress file. The journal contains no passwords. After an
interruption, re-enter preferences and use the original username. An unlocked
account is never reset during recovery.

Completion removes the marker, progress file, temporary authorization and
greeter network membership, and restores ordinary getty entries. The graphical
wizard authenticates through greetd. The completing console uses a single-use
token in `/run`. Neither flow writes an automatic login configuration.
The package stays installed after completion.

## Verification

Run `python3 scripts/check.py` and the installer and OOBE Cargo tests.
The package verification job checks the installed binaries, linkage and
inactive state. The UEFI installer smoke test covers OEM installation, owner
creation and a second login. Device VM checks complete setup over the serial
console and verify that the live installer and default personal account are
absent.
