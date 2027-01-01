#!/usr/bin/env python3
"""Fast checks that run without root or an Alpine build environment."""
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tomllib
import unittest
import xml.etree.ElementTree as ET

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--list-skipped", action="store_true",
                    help="run every check, then print the checks that were skipped and exit successfully")
args = parser.parse_args()


def check(condition, message=""):
    """Report a failed gate even under `python3 -O`, where a bare assert vanishes."""
    check.count += 1
    if not condition:
        raise AssertionError(message)


check.count = 0


skipped = []


def skip(reason):
    """Record a check this run could not make, and say so at the end."""
    skipped.append(reason)


ROOT = Path(__file__).resolve().parents[1]
# The one feed URL the tree quotes. A series bump that misses a file leaves that file
# pointing at a repository that no longer publishes, and only a check over every file
# fails loudly for the one copy that was missed.
FEED = (ROOT / "config/feed.url").read_text().strip()
check(FEED.startswith("https://") and not FEED.endswith("/"), "config/feed.url must be an https feed URL")
arches = json.loads((ROOT / "config/architectures.json").read_text())
lock = json.loads((ROOT / "config/sources.lock.json").read_text())
check(set(arches) == set(lock["rootfs"]))
check(set(arches) == {"x86_64", "aarch64", "ppc64le", "riscv64"})
for architecture, config in arches.items():
    jobs = config["jobs"]
    check(isinstance(jobs, int) and not isinstance(jobs, bool) and jobs > 0, \
        f"{architecture} needs a positive integer jobs count")
kernels = json.loads((ROOT / "config/kernels.json").read_text())
# The kernel release itself is not pinned: the newest one is fetched at build
# time and checked against the digest GitHub publishes with each asset. What the
# configuration does pin is the repository, the signing key and the target list
# every release has to carry.
check(re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", kernels["repository"]), \
    "kernels.json must name the kernel repository as owner/repo")
check(re.fullmatch(r"[0-9a-f]{64}", kernels["key"]["sha256"]), \
    "The kernel signing key needs its SHA-256")
check(kernels["site"] == lock["apps"]["url"] == FEED, "the feed URL differs from config/feed.url")
# Check source files, skipping generated images, build trees and VM logs. A match
# that only reaches part of the URL can be a concatenation with the Alpine series.
generated = {".cache", ".cargo", ".state", "out", "out-settings", "dist"}
for directory, subdirectories, files in os.walk(ROOT):
    subdirectories[:] = [name for name in sorted(subdirectories)
                         if name not in {".git", "__pycache__", "target"}
                         and not (Path(directory) == ROOT and name in generated)]
    for name in sorted(files):
        try:
            contents = (Path(directory) / name).read_text()
        except (OSError, UnicodeDecodeError):
            continue
        for quoted in re.findall(r"https://repo\.uflinux\.org/apk/[A-Za-z0-9._~/-]*", contents):
            check(quoted == FEED or quoted.startswith(FEED + "/") or FEED.startswith(quoted),
                  f"{(Path(directory) / name).relative_to(ROOT)} quotes {quoted}, not config/feed.url")
for file in ("aports/uflinux/APKBUILD", "profiles/genapkovl-uflinux.sh"):
    check('v3 $' in (ROOT / file).read_text(), file)
check(set(kernels["targets"]) <= set(arches), "Kernel targets list an unknown architecture")
for arch, targets in kernels["targets"].items():
    check(targets and len(set(targets)) == len(targets), f"{arch} lists kernel targets twice")
    for target in targets:
        check(re.fullmatch(r"[a-z0-9][a-z0-9_-]*", target), f"Kernel target must be a lowercase slug: {target}")
# A flavour can carry an out-of-tree driver whose package is named after the driver rather than the kernel, so its asset prefix has to be spelled out here.
drivers = kernels.get("driver", {})
check(isinstance(drivers, dict), "kernels.json driver must be an object")
check(set(drivers) <= {target for targets in kernels["targets"].values() for target in targets}, "kernels.json driver names an undeclared kernel target")
for target, prefix in drivers.items():
    check(isinstance(prefix, str) and re.fullmatch(r"linux-uflinux-.+", prefix), f"Driver {target} must name a linux-uflinux- asset prefix: {prefix!r}")
devices = json.loads((ROOT / "config/devices.json").read_text())
device_lock = json.loads((ROOT / "config/devices.lock.json").read_text())
check(device_lock["schema"] == 1)
for device_id, device in devices.items():
    check(re.fullmatch(r"[a-z0-9][a-z0-9-]*", device_id), f"Device id must be a lowercase slug: {device_id}")
    check(device["label"], f"{device_id} needs a label")
    check(device["arches"] and set(device["arches"]) <= set(arches), f"{device_id} lists an unknown architecture")
    for arch in device["arches"]:
        check(arch in kernels["targets"], f"{device_id} builds {arch}, which has no kernel targets")
        check(device["kernel"].format(arch=arch) in kernels["targets"][arch], \
            f"{device_id} needs a kernel target for {arch}")
    check(device["boot"] in {"efi", "rpi", "extlinux", "pc"}, f"{device_id} must use a known boot mode")
    if device["boot"] == "extlinux":
        # A generated extlinux menu names each board's device tree by file name alone.
        # The directory it sits in is whatever the installed kernel package used, so the
        # menu generator resolves the name against that package instead of hardcoding a
        # path that a kernel release is free to move.
        for name in [device.get("dtb", ""), *device.get("dtb_menu", [])]:
            check(re.fullmatch(r"[a-z0-9][a-z0-9._-]*\.dtb", name), \
                f"{device_id} boots with extlinux and needs each board's device tree file name")
    else:
        check(not device.get("dtb_menu"), \
            f"{device_id} has no generated boot menu, so it cannot list extra device trees")
    if device["boot"] == "pc":
        check(set(device["arches"]) == {"x86_64"}, \
            f"{device_id} requires x86_64 for PC firmware")
        check(device["kernel"] == "x86_64", \
            f"{device_id} boots a PC kernel and needs the generic x86_64 flavour")
        check(not device.get("dtb"), f"{device_id} boots PC firmware and cannot use a device tree")
    if device.get("dtb"):
        check(re.fullmatch(r"[a-z0-9][a-z0-9._/-]*\.dtb", device["dtb"]), \
            f"{device_id} needs a device tree path relative to the boot partition's dtbs directory")
    check(device["status"] in {"supported", "experimental"}, f"{device_id} must declare a release status")
    check(device["rootfs"] == "xfs", f"{device_id} must use XFS on thin LVM")
    check(device.get("initramfs_compression", "zstd") in {"gzip", "zstd"}, \
        f"{device_id} must use a supported initramfs compression")
    check(device["packages"] and all(re.fullmatch(r"[a-z0-9][a-z0-9+.-]*", p) for p in device["packages"]), \
        f"{device_id} needs a list of Alpine package names")
    check(device["img_size_bytes"] == 8_000_000_000, f"{device_id} must have an 8 GB disk image")
    check(re.fullmatch(r"tty[A-Z]*[0-9]+", device["serial"]), f"{device_id} needs a serial console device")
    check(isinstance(device["nura"], bool), f"{device_id} must state whether the Nura repository is used")
    # mkinitfs copies custom_files verbatim from the rootfs root, so the paths are
    # root-relative and must not be able to escape it.
    check(all(re.fullmatch(r"(usr/)?(lib|share)/[a-z0-9][a-z0-9._/-]*", path)
               for path in device.get("initramfs_files", [])), \
        f"{device_id} lists an initramfs file that is not a root-relative library path")
    check(device["nura_packages"] == [] or device["nura"], f"{device_id} lists Nura packages without enabling the repository")
nura = device_lock["nura"]
check(re.fullmatch(r"v[0-9]{2}\.[0-9]{2}|main", nura["branch"]), "Nura must be pinned to a release branch")
check(nura["mirror"].startswith("https://") and not nura["mirror"].endswith("/"))
check(re.fullmatch(r"[0-9a-f]{64}", nura["repository_key_sha256"]))
check(set(nura["arches"]) <= set(arches))
# The Nura index is deliberately not pinned by hash: postmarketOS rebuilds a
# release branch's index regularly, so device packages are checked against the
# live index of the pinned branch instead (see scripts/check-packages.py).
check("index_sha256" not in nura, "The Nura repository index must not be pinned by sha256")
# Every image uses the apps repository for the desktop's own software.
apps = lock["apps"]
check(apps["url"].startswith("https://") and not apps["url"].endswith("/"))
check(apps["repository_key"] == apps["url"] + "/uflinux-2026.ec384.pub")
check(re.fullmatch(r"[0-9a-f]{64}", apps["repository_key_sha256"]))
check(set(apps["arches"]) == set(arches))
# Like the Nura suite, the apps index is deliberately not pinned by hash: the
# repository is republished whenever its packages are rebuilt, so the URL is the
# stable input and the desktop's own software is checked against the live index
# instead (see scripts/check-packages.py).
check("index_sha256" not in apps, "The apps repository index must not be pinned by sha256")
# uflinux-release ships the copy of the key that apk trusts on disk, so it has to
# be byte-identical to the key published next to the repository index.
check(hashlib.sha256((ROOT / "aports/uflinux/uflinux-2026.ec384.pub").read_bytes()).hexdigest() \
    == apps["repository_key_sha256"], "The bundled apps key differs from the published one")
for device_id, device in devices.items():
    if device["nura"]:
        check(set(device["arches"]) <= set(nura["arches"]), f"{device_id} uses Nura on an unpinned architecture")
for path in [*ROOT.glob("scripts/*.py"), *ROOT.glob("tests/*.py"), ROOT / "aports/uflinux/uflinux-storage", ROOT / "aports/uflinux-install/uflinux-install", ROOT / "aports/uflinux/uflinux_setup.py", ROOT / "settings/oobe/data/uflinux-oobe-apply", ROOT / "aports/uflinux/uflinux-boot-assets.py", ROOT / "aports/uflinux/grub-theme.py"]:
    ast.parse(path.read_text(), filename=str(path))
for path in [*ROOT.glob("scripts/*.sh"), *ROOT.glob("tests/*.sh"), *ROOT.glob("profiles/*.sh"), *ROOT.glob("aports/*/APKBUILD"),
             *[ROOT / "aports/uflinux" / n for n in ("uflinux-session", "uflinux-autostart", "uflinux-live.initd", "uflinux-live-console", "uflinux-live-session", "uflinux-image-user", "uflinux-compositor", "uflinux-network-init", "uflinux-printing-sync", "uflinux-bootsplash", "uflinux-openrc", "greetd.initd", "uflinux-initramfs-init", "uflinux-initramfs-splash", "uflinux-splash.initd", "uflinux-splash-stop.initd", "uflinux-device.initd", "uflinux-zram.initd", "uflinux-prompt.sh", "uflinux-motd.initd")], *[ROOT / "settings/oobe/data" / ("uflinux-oobe-" + suffix) for suffix in ("console", "prepare", "session")], *ROOT.glob("settings/data/*.initd"), ROOT / "settings/data/uflinux-power-button"]:
    subprocess.run(["sh", "-n", str(path)], check=True)
for path in (ROOT / "aports/uflinux").glob("*.xml"):
    ET.parse(path)
for path in (ROOT / "aports/uflinux").glob("*.svg"):
    ET.parse(path)
for path in (ROOT / "settings/data").iterdir():
    if path.suffix in {"svg", "policy", "conf"} and path.read_text().lstrip().startswith("<"):
        ET.parse(path)
artwork = json.loads((ROOT / "config/artwork.lock.json").read_text())
for name in artwork["logo"]["copies"]:
    check(hashlib.sha512((ROOT / name).read_bytes()).hexdigest() == artwork["logo"]["sha512"], "Imported logo differs from its pinned original")
for name in artwork["logotype"]["copies"]:
    check(hashlib.sha512((ROOT / name).read_bytes()).hexdigest() == artwork["logotype"]["sha512"], "Imported boot logotype differs from its pinned original")
check((ROOT / "LICENSE").read_bytes() == (ROOT / "aports/uflinux/LICENSE").read_bytes())
for name in ("greetd-installed.toml", "greetd-live.toml"):
    tomllib.loads((ROOT / "aports/uflinux" / name).read_text())
subprocess.run([sys.executable, str(ROOT / "scripts/update-checksums.py"), "--check"], check=True)
subprocess.run([sys.executable, str(ROOT / "scripts/settings-source.py"), "--check"], check=True)
connman=(ROOT / "aports/connman/APKBUILD").read_text()
check(lock["sources"]["connman"]["sha512"] in connman)
for name,digest in lock["connman"]["patches"].items():
    check(hashlib.sha512((ROOT / "aports/connman" / name).read_bytes()).hexdigest()==digest)
recorder = (ROOT / "aports/gpu-screen-recorder/APKBUILD").read_text()
check(lock["sources"]["gpu-screen-recorder"]["sha512"] in recorder)
for name, digest in lock["gpu-screen-recorder"]["patches"].items():
    check(hashlib.sha512((ROOT / "aports/gpu-screen-recorder" / name).read_bytes()).hexdigest() == digest)
# The Qualcomm Venus capture alignment has to stay in the patch that carries it,
# and that patch has to be applied: without it the Iris encoder on qcs6490 shows
# the padding artefact.
venus = (ROOT / "aports/gpu-screen-recorder/0010-Encoder-align-v4l2-m2m-capture-for-Qualcomm-venus.patch").read_text()
check("VENUS_WIDTH_ALIGNMENT 128" in venus and "VENUS_HEIGHT_ALIGNMENT 32" in venus)
check("0010-Encoder-align-v4l2-m2m-capture-for-Qualcomm-venus.patch" in recorder)
# Every app has to get all three window buttons. GTK reads gtk-decoration-layout
# from the XDG system config dirs and from the sysconfdir, so the settings file
# must be installed under both /etc/xdg and /etc for each toolkit; if either
# copy goes missing, affected apps fall back to the built-in "menu:close".
uflinux_apkbuild = (ROOT / "aports/uflinux/APKBUILD").read_text()
font_defaults = uflinux_apkbuild.split("defaults() {", 1)[1].split("\n}", 1)[0]
for family in ("font-ubuntu-sans-variable", "font-ubuntu-sans-mono-variable",
               "font-nerd-fonts-symbols", "font-noto-cjk", "font-noto-emoji"):
    check(family in font_defaults, f"uflinux-defaults must install {family}")
for old in ("font-ubuntu-nerd", "font-ubuntu-mono-nerd"):
    check(old not in uflinux_apkbuild, f"obsolete dependency: {old}")
for path in ("/etc/xdg/gtk-3.0/settings.ini", "/etc/xdg/gtk-4.0/settings.ini",
             "/etc/gtk-3.0/settings.ini", "/etc/gtk-4.0/settings.ini"):
    check(f'install -Dm644 "$srcdir/gtk-settings.ini" "$pkgdir{path}"' in uflinux_apkbuild, \
        f"gtk-settings.ini must be installed to {path}")
check('install -Dm644 "$srcdir/90-uflinux.gschema.override"' in uflinux_apkbuild)
# The prompt ships as a profile.d drop-in that /etc/profile sources last, and
# the desktop exports ENV so a non-login ash gets it too. If the drop-in is
# renamed in only one of the three places, terminals silently keep the
# upstream "host:dir # " prompt.
check('install -Dm644 "$srcdir/uflinux-prompt.sh" "$pkgdir/etc/profile.d/30-uflinux-prompt.sh"' in uflinux_apkbuild)
check("etc/profile.d/30-uflinux-prompt.sh" in uflinux_apkbuild, \
    "uflinux-defaults must claim the profile.d prompt drop-in")
for env_file in ("uflinux-session",):
    check("ENV=/etc/profile.d/30-uflinux-prompt.sh" in (ROOT / "aports/uflinux" / env_file).read_text(), \
        f"{env_file} must export ENV so interactive ash loads the prompt")
for path in ("etc/init.d/uflinux-motd", "etc/runlevels/boot/uflinux-motd", "usr/share/uflinux/motd"):
    check(path in font_defaults, f"uflinux-defaults must claim {path}")
check('ln -s ../../init.d/uflinux-motd "$pkgdir/etc/runlevels/boot/uflinux-motd"' in uflinux_apkbuild,
      "The MOTD service must run on live media, fresh installations, and upgrades")
# The tuning is only live if the split package that every image installs owns
# the drop-ins: OpenRC applies /etc/sysctl.d and /usr/lib/modules-load.d,
# and udev applies /usr/lib/udev/rules.d. Dropping
# a path from the amove list ships the file in the umbrella package instead,
# where no profile installs it, and the tuning silently stops applying.
for path in ("/etc/sysctl.d/60-uflinux.conf", "/usr/lib/modules-load.d/uflinux-fq-codel.conf",
             "/usr/lib/udev/rules.d/60-uflinux-bfq.rules"):
    check(f'"$pkgdir{path}"' in uflinux_apkbuild, \
        f"the tuning drop-in must be installed to {path}")
for claimed in ("etc/sysctl.d/60-uflinux.conf", "usr/lib/modules-load.d", "usr/lib/udev/rules.d"):
    check(claimed in uflinux_apkbuild.split("defaults() {", 1)[1].split("\n}", 1)[0], \
        f"uflinux-defaults must claim {claimed}")
# fq_codel is a module in the UFLinux kernel, so the qdisc default is inert
# without the load list; and the congestion control must stay unset so the
# kernel's BBRv3 default survives.
sysctl = (ROOT / "aports/uflinux/uflinux-sysctl.conf").read_text()
check("vm.swappiness = 130" in sysctl.splitlines())
check("net.core.default_qdisc = fq_codel" in sysctl)
check("net.ipv4.tcp_congestion_control =" not in sysctl, \
    "Setting the congestion control here would override the kernel's BBRv3 default")
check((ROOT / "aports/uflinux/uflinux-fq-codel.conf").read_text().split() == ["sch_fq_codel"])
# The drop-ins are inert unless the services that read them start, so both the
# live overlay and the installed/device rootfs have to enable them at boot.
check("'modules boot'" in (ROOT / "profiles/genapkovl-uflinux.sh").read_text())
check("'sysctl boot'" in (ROOT / "profiles/genapkovl-uflinux.sh").read_text())
device_rootfs = (ROOT / "profiles/device-rootfs.sh").read_text()
check("modules sysctl" in device_rootfs, \
    "device rootfs must enable modules and sysctl at boot for the tuning to apply")
# Settings owns the search field in its header bar, so it cannot rely on the
# environment for its buttons either: a theme or window manager that ships the
# built-in "menu:close" layout would hide minimize and maximize. The plain GTK
# shell pins the same layout the desktop installs above; the libadwaita window
# asks the toolkit for the layout, which is why the image has to set it.
settings_shell = (ROOT / "settings/shared/widgets.rs").read_text()
compositor = ROOT / "aports/uflinux-compositor"
recipe = (compositor / "APKBUILD").read_text()
for flag in ("-flto=full", "-O3", "--default-library=static", "clang-23"):
    check(flag in recipe, f"Missing compositor build option {flag}")
check(not (ROOT / "aports/pila").exists(), "Do not ship the retired compositor")
for path in ROOT.glob("aports/*/APKBUILD"):
    check(not re.search(r"\bpila\b", path.read_text()), f"Legacy dependency in {path}")
gtk_layout = ":minimize,maximize,close"
gtk_settings = (ROOT / "aports/uflinux/gtk-settings.ini").read_text().splitlines()
check(f"gtk-decoration-layout={gtk_layout}" in gtk_settings)
check(f'header.set_decoration_layout(Some("{gtk_layout}"))' in settings_shell, \
    "The Settings header bar must omit the icon and retain all three window buttons")
check("set_show_title_buttons(true)" in settings_shell, \
    "The Settings header bar must show its window buttons")
override = (ROOT / "aports/uflinux/90-uflinux.gschema.override").read_text()
check(f"button-layout='{gtk_layout}'" in override, \
    "the image must set the window-button layout the libadwaita header follows")
check("color-scheme='prefer-dark'" in override, \
    "the image must set the colour scheme AdwStyleManager and GTK both read")
portal = (ROOT / "settings/desktop/data/uflinux.portal").read_text()
check("DBusName=org.freedesktop.impl.portal.desktop.uflinux" in portal)
check(len(re.findall(r"org.freedesktop.impl.portal.\w+;", portal)) == 16)
cursors = (ROOT / "aports/simp1e-cursors/APKBUILD").read_text()
for source in ("simp1e-cursors", "cursor-generator"):
    check(lock["sources"][source]["sha512"] in cursors, f"simp1e-cursors recipe must pin {source}")
check(f'pkgver={lock["simp1e-cursors"]["version"]}\n' in cursors)
# The vendored recipe only builds the desktop default and its base theme.
check("--include=Simp1e.txt,Simp1e-Adw-Dark.txt,cursors.svg" in cursors)
check('subpackages="$pkgname-adw-dark:adw_dark"' in cursors)
# abuild only adds an automatic dependency on the main package for the suffixes
# it knows about, so the variant has to ask for the base scheme itself. Without
# it the base package is published but never reaches an image, and the publish
# gate refuses the release.
check('depends="$pkgname=$pkgver-r$pkgrel"' in cursors.split("adw_dark() {", 1)[1])
# The generator sanitizes scheme names, so the built directory is hyphenated.
check('mv "$pkgdir"/usr/share/icons/Simp1e-Adw-Dark ' in cursors)
# A software centre shows this catalogue instead of the window, so it has to name the
# version the workspace builds, the launcher the recipe installs, and the domain the
# catalogues are installed under; none of the three is checked anywhere else.
metainfo = (ROOT / "settings/data/metainfo/org.uflinux.Settings.metainfo.xml").read_text()
check(f'<release version="{lock["settings"]["version"]}"' in metainfo, \
    "the AppStream catalogue describes another Settings than the source lock pins")
check('launchable type="desktop-id">org.uflinux.Settings.desktop<' in metainfo, \
    "the AppStream catalogue must point at the launcher the recipe installs")
check('<translation type="gettext">uflinux-settings</translation>' in metainfo, \
    "the AppStream catalogue must name the gettext domain the catalogues are installed under")
# The shell, quick panels and Settings use the same libadwaita API floor.
# Headless services must remain independent of the toolkit.
for manifest in ("settings/ui/Cargo.toml", "settings/app/Cargo.toml", "settings/desktop/Cargo.toml"):
    adw = tomllib.loads((ROOT / manifest).read_text())["dependencies"]["adw"]
    check(adw["package"] == "libadwaita" and "v1_9" in adw["features"],
          f"{manifest} must support the shared libadwaita controls")
for manifest in ("settings/daemon/Cargo.toml", "settings/system/Cargo.toml",
                 "settings/supervisor/Cargo.toml"):
    dependencies = tomllib.loads((ROOT / manifest).read_text()).get("dependencies", {})
    linked = {name for name, spec in dependencies.items()
              if "adwaita" in name or "adwaita" in str(spec)}
    check(not linked, f"{manifest} must not depend on libadwaita, links {linked}")
apk_tools = (ROOT / "aports/apk-tools/APKBUILD").read_text()
apk_tools_lock = lock["apk-tools"]
for variable, key in (("pkgver", "version"), ("pkgrel", "revision"), ("_upstreamver", "upstream_version")):
    check(f'{variable}={apk_tools_lock[key]}\n' in apk_tools, \
        f"apk-tools {variable} differs from the source lock")
check(apk_tools_lock["version"] == f'99.{apk_tools_lock["upstream_version"]}',
      "apk-tools package version must prefix the upstream version with 99")
check('/apk-tools-$_upstreamver-r$pkgrel/apk-tools-v$_upstreamver.tar.gz' in apk_tools,
      "apk-tools must fetch the mirrored upstream source archive")
import apk3
check(f"version={apk3.VERSION}\n" in (ROOT / "repository/toolchain/bootstrap.sh").read_text(),
      "manual and CI bootstrap clients must use the same signed seed")
check('VERSION="$pkgver-r$pkgrel" sh "$srcdir/build.sh"' in apk_tools,
      "apk-tools must build the locked package version")
check(apk3.FINGERPRINT == lock["apps"]["repository_key_sha256"], \
    "the shared fetcher pins another key than the source lock does")
# The apps repository ships this same file to sign its own packages; it is a copy, not a
# submodule, so it drifts silently the moment the original grows a fix.
apps_apk3 = ROOT.parent / "apps/scripts/apk3.py"
if apps_apk3.is_file():
    check(apps_apk3.read_bytes() == (ROOT / "scripts/apk3.py").read_bytes(), \
        "apps/scripts/apk3.py must stay identical to scripts/apk3.py")
else:
    skip("apps/scripts/apk3.py: the apps repository is not checked out beside this one")
musl = (ROOT / "aports/musl/APKBUILD").read_text()
for variable, key in (("pkgver", "version"), ("pkgrel", "revision"), ("_upstreamver", "upstream_version"),
                      ("_mimallocver", "mimalloc_version"),
                      ("_glibc_stringver", "glibc_string_version")):
    check(f'{variable}={lock["musl"][key]}\n' in musl, f"musl {variable} differs from the source lock")
mimalloc = lock["sources"]["mimalloc"]
check(re.fullmatch(r"[0-9a-f]{40}", mimalloc["commit"]), "mimalloc must pin a full Git commit")
check(mimalloc["sha512"] in musl, "musl must verify the locked mimalloc archive")
glibc_string = lock["sources"]["glibc-string"]
check(glibc_string["sha512"] in musl, "musl must verify the locked glibc-string archive")
check(glibc_string["url"].replace(lock["musl"]["glibc_string_version"], "$_glibc_stringver") in musl, (
    "musl glibc-string source URL differs from the source lock"
))
for origin in ("uflinux-grub", "musl", "connman", "gpu-screen-recorder", "oo7", "key-rack", "uflinux-ai-service", "uflinux-lockscreen", "uflinux-compositor", "uflinux-settings", "uflinux-install", "uflinux-oobe"):
    recipe_arches = re.search(r'^arch="([^"]+)"$', (ROOT / "aports" / origin / "APKBUILD").read_text(), re.M)
    check(recipe_arches and set(recipe_arches.group(1).split()) == set(arches), f"{origin} architecture list differs from build matrix")
for name, digest in lock["image"]["patches"].items():
    check(hashlib.sha512((ROOT / "patches" / name).read_bytes()).hexdigest() == digest)
profile=tomllib.loads((ROOT / "settings/Cargo.toml").read_text())["profile"]["release"]
recipe=(ROOT / "aports/uflinux-settings/APKBUILD").read_text()
for setting in ("codegen-units", "panic"):
    variable="CARGO_PROFILE_RELEASE_"+setting.upper().replace("-","_")
    check(f"export {variable}={profile[setting]}" in recipe, f"abuild must enforce {variable}")
check("export CARGO_PROFILE_RELEASE_OPT_LEVEL=s" in recipe, "Settings must build with -Os")
check(re.search(r"^export CARGO_PROFILE_RELEASE_LTO=\S+", recipe, re.M), "abuild must set LTO")
for origin in ("uflinux-lockscreen", "uflinux-ai-service"):
    check("export CARGO_PROFILE_RELEASE_OPT_LEVEL=s" in (ROOT / "aports" / origin / "APKBUILD").read_text(), \
        f"{origin} must build with -Os")
for origin in ("connman", "gpu-screen-recorder", "uflinux-compositor"):
    recipe = (ROOT / "aports" / origin / "APKBUILD").read_text()
    for flag in ("clang-23", "-O3", "-flto=full", "-fprofile-generate", "-fprofile-use=", "llvm-bolt"):
        check(flag in recipe, f"{origin} recipe is missing {flag}")
check("debug" not in profile, "Settings release profile must use Cargo's default debug level")
for origin in ("uflinux-settings", "uflinux-install", "uflinux-oobe", "uflinux-ai-service"):
    recipe = (ROOT / "aports" / origin / "APKBUILD").read_text()
    check("unset CARGO_PROFILE_RELEASE_DEBUG" in recipe, f"{origin} must clear abuild's debug override")
# Every boot entry is rendered by the one generator, and it has to append the
# mitigation policy unconditionally: an entry that omits the token silently
# boots with the kernel default, which is the slow choice the product decided
# against. The shipped policy is the default, and the Settings recipe has to
# install it, since the generator and the privileged helper both read it.
menu = (ROOT / "aports/uflinux/uflinux-boot-menu").read_text()
check("printf 'mitigations=%s ' \"$(mitigations_policy)\"" in menu, \
    "boot_arguments must append the mitigation policy for every boot mode")
check("mitigations=*)" in menu, "boot_arguments must strip an inherited mitigations word")
# Whether the entries are drawn at all is one rewriteable line, so the privileged
# helper can change it without touching an entry, and everything that repaints
# the screen has to sit behind it rather than beside it.
check("set uflinux_menu=$visible" in menu, \
    "the generator must record the menu decision on the line the helper rewrites")
check('$uflinux_menu" = 1' in menu, "the menu decision must guard a conditional block")
for repaint in ("set timeout=$timeout", "set timeout_style=menu", "set gfxmode=",
                "source \\$ui/fonts.cfg", "gfxterm", "set theme="):
    check(menu.index('$uflinux_menu" = 1') < menu.index(repaint), \
        f"{repaint} must sit behind the menu guard, or a hidden menu still repaints")
shipped_policy = (ROOT / "settings/data/uflinux-boot.conf").read_text()
check("mitigations=off" in shipped_policy, \
    "The shipped boot policy must disable the mitigations")
# The file explains both tokens in comments, so the checks that run inside the VM
# have to count assignments rather than occurrences of the literal.
records = {key: value for key, _, value in
           (line.partition("=") for line in shipped_policy.splitlines()) if key.strip()}
check(records.get("mitigations") == "off", \
    "The shipped boot policy must carry exactly one mitigations assignment")
check(records.get("boot_menu") == "menu", \
    "The packaged boot policy must default to a visible menu")
installer = (ROOT / "aports/uflinux-install/uflinux-install").read_text()
check("UFLINUX_BOOT_MENU=boot_menu(records)" in installer, \
    "The installer must decide the menu of the machine it installs")
check('write(target, "etc/uflinux/boot.conf", boot_policy(records))' in installer, \
    "The installer must record the whole policy of the machine it installs")
# The media's own package ships the policy file with the media's own choice in
# it, so the installer may only read the target's record before the packages
# land; reading it afterwards makes every installed machine show the menu.
check('boot_records = policy_file(target / "etc/uflinux/boot.conf")' in installer, \
    "The installer must read the target's own boot policy before its packages land")
check("install_grub(target, plan, boot_records)" in installer, \
    "The boot loader must be generated from what was read, not from what arrived")
# apk keeps a copy of every package it installs in its cache directory, so an
# installation needs room for its whole download set as well as for the files
# themselves, and where that room is depends on how the installer was reached: a
# PowerPC machine ran out of space against a target with 19 GiB free. The cache
# therefore belongs to the target while setup-disk runs, and the copies go with it.
check('run("mount", "--bind", str(target_cache), str(live_cache))' in installer, \
    "The installer must keep apk's package copies on the machine it installs")
check('subprocess.run(["umount", str(live_cache)], check=False)' in installer, \
    "The installer must put the live system's own cache back whatever setup-disk did")
# The installer writes the record without the help of the Settings helper, so the
# two explanations of it are two copies of one sentence; a change to either has to
# change the other, or an installed machine explains itself differently forever.
explains = "boots straight through GRUB; boot_menu=menu shows the entries."
check(explains in installer, "the installer must explain the token it records")
check(explains in (ROOT / "settings/core/src/boot.rs").read_text(), \
    "the Settings helper must explain the token the way the installer does")
settings_recipe = (ROOT / "aports/uflinux-settings/APKBUILD").read_text()
check('install -Dm644 data/uflinux-boot.conf "$pkgdir/etc/uflinux/boot.conf"' in settings_recipe, \
    "uflinux-settings must install the default boot policy")
check("org.uflinux.settings.boot-options" in \
    (ROOT / "settings/data/org.uflinux.settings.policy").read_text(), \
    "The boot options action needs its own polkit identity")
for path in (ROOT / ".github/workflows").glob("*.yml"):
    for action in re.findall(r"uses:\s*([^\s#]+)", path.read_text()):
        if not action.startswith("./"):
            check(re.fullmatch(r"[\w/-]+@[0-9a-f]{40}", action), f"Unpinned action: {action}")
if not args.list_skipped:
    print(f"Static checks passed: {check.count}")
# The suites are loaded in this process so that a skipped check can be reported with
# its reason: `python3 -m unittest` only counts them.
os.chdir(ROOT)
result = unittest.TextTestRunner().run(
    unittest.TestLoader().discover("tests", pattern="test_*.py", top_level_dir=str(ROOT / "tests")))
skipped.extend(f"{test.id()}: {reason}" for test, reason in result.skipped)
print("Skipped:" if skipped else "Skipped: none")
for reason in sorted(skipped):
    print(f"  {reason}")
if not result.wasSuccessful():
    raise SystemExit(1)
