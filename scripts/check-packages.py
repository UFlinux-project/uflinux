#!/usr/bin/env python3
"""Check declared desktop/installer dependencies against every target repository."""
import concurrent.futures
import hashlib
import importlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import sys
import tarfile
import time
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builder import browser_packages, device_packages, firmware_packages, kernels

# ci-matrix owns the single definition of what counts as a release.
ci_matrix = importlib.import_module("ci-matrix")

root = Path(__file__).resolve().parents[1]
lock = json.loads((root / "config/sources.lock.json").read_text())
text = (root / "aports/uflinux/APKBUILD").read_text()
required = set()
for block in re.findall(r'\bdepends="([^"]*)"', text):
    for item in shlex.split(block):
        name = re.split(r"[=<>~]", item)[0]
        if not name.startswith(("uflinux", "$")):
            required.add(name)
required.update({"linux-lts", "xfsprogs", "alpine-conf", "rust", "cargo", "cargo-auditable",
                 "gtk4.0-dev", "gtk4-layer-shell-dev", "pulseaudio-dev", "openssl-dev", "abuild"})
required.update({"polkit-dev", "eudev-dev", "vulkan-loader-dev", "mesa-dev", "pkgconf",
                 "ddcutil", "tzdata", "vulkan-loader", "mesa-vulkan-ati"})
required.update({"rsvg-convert", "libx11-dev", "make"})
required.update({"tlp", "tlp-openrc", "tlp-udev"})
required.update({"py3-atspi", "wtype", "gcc", "musl-dev", "wayland-dev", "libxkbcommon-dev", "desktop-file-utils", "wlr-randr"})
required.update({"autoconf", "automake", "dbus-dev", "glib-dev", "libmnl-dev", "libnftnl-dev", "libtool", "readline-dev", "linux-headers"})
# The profiling toolchain and the display stack the Settings, ConnMan and GPU Screen
# Recorder recipes ask for. Only aports/uflinux/APKBUILD is scanned above, so the names
# those recipes depend on are listed here instead; Remote Desktop's own build
# requirements left with the package, and what remains is what the recipes still in
# this repository actually install.
required.update({"cmake", "zlib-dev", "zstd-dev", "ffmpeg", "libva",
                 "llvm23", "llvm23-dev", "llvm23-static", "llvm23-gtest", "clang23", "samurai",
                 "libxml2-dev", "coreutils", "font-dejavu"})

# Packages built from this repository's own aports tree are not in the Alpine
# repositories; they are compiled by the build jobs before the image is assembled.
local = set()
for recipe in (root / "aports").glob("*/APKBUILD"):
    text = recipe.read_text()
    name = re.search(r'^pkgname="?([^"\s]+)"?$', text, re.M)
    if name:
        local.add(name.group(1))
    # Subpackages (e.g. connman-vpn) are published by the same job as their
    # pkgname, so a dependency on one is satisfied locally too.
    for block in re.findall(r'^subpackages="([^"]*)"', text, re.M):
        for item in shlex.split(block):
            local.add(item.split(":")[0].replace("$pkgname", name.group(1) if name else "$pkgname"))
required -= local


# The desktop's own software is not Alpine's either: uflinux-desktop-meta asks for
# it, and only the apps repository carries it, so these names are held against that
# index by check_apps() below instead of against Alpine's. The uflinux- prefixed
# ones were already dropped by the rule that built `required`; mission-center is
# the one this list saves from a demand Alpine cannot satisfy.
APPS_PACKAGES = {"uflinux-files", "uflinux-files-desktop", "uflinux-files-searchd",
                 "uflinux-software", "uflinux-hardinfo2", "mission-center",
                 "uflinux-rds", "uflinux-rds-vaapi", "uflinux-rds-moonlight"}
# The browser is decided in one place, so the gate cannot be a list someone has to
# keep in step with it: whatever an image installs as its browser is demanded of the
# apps index, and a name added to the browser set without a recipe behind it fails
# here rather than in the image build, nine minutes after the ISO stage starts.
APPS_PACKAGES |= {name for arch in lock["apps"]["arches"] for name in browser_packages(arch)}
required -= APPS_PACKAGES


# A dependency can name a version, and when it does, the version Alpine ships has to
# satisfy it: `tlp~1.10` in the Settings recipe held the whole image build hostage for
# one release because Alpine 3.25 moved to 1.11.0 and nothing compared the operator to
# the index. Availability alone was never enough, and the check below reads every
# recipe in this repository rather than a list of names someone has to remember.
CONSTRAINT = re.compile(r"^([^<>~=]+)(>=|<=|~|=|>|<)(.+)$")


def versioned_constraints():
    """Every dependency in our own recipes that carries a version operator."""
    found = []
    for recipe in sorted((root / "aports").glob("*/APKBUILD")):
        for field in ("depends", "makedepends", "install_if"):
            for block in re.findall(rf'\b{field}="([^"]*)"', recipe.read_text()):
                for item in shlex.split(block):
                    # `!pkgname` forbids a package and anything holding a `$` is a
                    # self-reference to this recipe's own version, which apk resolves
                    # against the package being built rather than against a index.
                    if item.startswith("!") or "$" in item:
                        continue
                    match = CONSTRAINT.match(item)
                    if match:
                        found.append((recipe.relative_to(root), *match.groups()))
    return found


CONSTRAINTS = versioned_constraints()


def apk_parts(version):
    """apk's ordering key: dotted numbers, an optional letter, a suffix, a patch."""
    match = re.match(r"^(\d+(?:\.\d+)*)([a-z]?)(?:_(alpha|beta|rc|cvs|svn|git)?(\d+))?(_p\d+)?",
                     version.split("-")[0])
    if not match:
        return ([0, 0, 0, 0], "", 9, 0, 0)
    numbers = [int(number) for number in match[1].split(".")]
    numbers += [0] * (4 - len(numbers))
    rank = {"cvs": 1, "svn": 2, "git": 3, "alpha": 4, "beta": 5, "rc": 6}.get(match[3] or "", 9)
    if match[5]:
        rank = 10
    return (numbers, match[2] or "", rank, int(match[4] or 0),
            int(match[5][2:]) if match[5] else 0)


def satisfies(have, operator, wanted):
    """Whether the version in an index satisfies one constraint."""
    if operator == "~":
        # apk matches a prefix at a component boundary, so 1.11 satisfies ~1.11 and
        # ~1.11.0 does too, but 1.11.0 does not satisfy ~1.1.
        version = have.split("-")[0]
        return version == wanted or version.startswith(wanted + ".")
    ours, theirs = apk_parts(have), apk_parts(wanted)
    order = (ours > theirs) - (ours < theirs)
    return {">=": order >= 0, "<=": order <= 0, ">": order > 0, "<": order < 0,
            "=": order == 0}[operator]


# Every index below is a live URL, so a mirror briefly returning 503 has to be
# retried rather than fail the whole gate. A 404 is a real problem and is
# reported immediately.
RETRIES = 3
RETRY_DELAY = 10


def index_entries(url):
    for attempt in range(RETRIES):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                data = response.read()
            break
        except urllib.error.HTTPError as error:
            if error.code < 500 or attempt + 1 == RETRIES:
                raise
        except urllib.error.URLError:
            if attempt + 1 == RETRIES:
                raise
        time.sleep(RETRY_DELAY * (attempt + 1))
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        return archive.extractfile("APKINDEX").read().decode()


def alpine_index(arch):
    found = set()
    versions = {}
    for repository in ("main", "community"):
        url = f"{lock['alpine']['mirror']}/{lock['alpine']['branch']}/{repository}/{arch}/APKINDEX.tar.gz"
        index = index_entries(url)
        found.update(re.findall(r"^P:(.+)$", index, re.M))
        for entry in index.split("\n\n"):
            fields=dict(line.split(":",1) for line in entry.splitlines() if ":" in line)
            if "P" in fields and "V" in fields: versions[fields["P"]]=fields["V"]
    return found, versions


def check(arch):
    found, versions = alpine_index(arch)
    baseline = lock["musl"]
    upstream = f"{baseline['upstream_version']}-r{baseline['upstream_revision']}"
    if versions.get("musl") != upstream:
        raise RuntimeError(f"{arch}: Alpine musl is {versions.get('musl')}, but UFLinux is based on {upstream}. Rebase the recipe.")
    # The firmware list replaces the metapackage, so it has to keep up with
    # Alpine: every published subpackage except the Snapdragon-only qcom and the
    # empty none. Anything new that Alpine ships would otherwise go missing.
    shipped = {name for name in found if name.startswith("linux-firmware")}
    expected = shipped - {"linux-firmware", "linux-firmware-none", "linux-firmware-qcom"}
    if set(firmware_packages()) != expected:
        raise RuntimeError(f"{arch}: firmware list is out of date: "
                           f"missing {', '.join(sorted(expected - set(firmware_packages()))) or '-'}; "
                           f"stale {', '.join(sorted(set(firmware_packages()) - expected)) or '-'}")
    boots = {"grub-ieee1275"} if arch == "ppc64le" else {"grub-efi"}
    if arch in {"x86_64", "aarch64", "riscv64"}:
        boots.add("efibootmgr")
    if arch == "x86_64":
        boots.update({"grub-bios", "amd-ucode", "intel-ucode"})
    if arch == "x86_64":
        boots.update({"mesa-vulkan-intel", "mesa-vulkan-nouveau", "mesa-vulkan-virtio"})
    if arch == "aarch64":
        boots.update({"mesa-vulkan-asahi", "mesa-vulkan-broadcom", "mesa-vulkan-freedreno",
                      "mesa-vulkan-imagination", "mesa-vulkan-intel", "mesa-vulkan-nouveau",
                      "mesa-vulkan-panfrost", "mesa-vulkan-virtio"})
    # Alpine owes the image everything except what the apps repository publishes:
    # the browser set is in that list, so it is asked of the apps index by
    # check_apps() below and not of Alpine, which has never carried it.
    wanted = (required | boots | set(browser_packages(arch))
              | set(firmware_packages())) - APPS_PACKAGES
    missing = wanted - found
    if missing:
        raise RuntimeError(f"{arch}: unavailable packages: {', '.join(sorted(missing))}")
    # Names this repository builds, and the ones the apps repository publishes, carry
    # versions of our own, so only Alpine's packages are held to a constraint here.
    unsatisfied = []
    for recipe, name, operator, version in CONSTRAINTS:
        have = versions.get(name)
        if have is None or name in local or name in APPS_PACKAGES:
            continue
        if not satisfies(have, operator, version):
            unsatisfied.append(f"{recipe}: {name}{operator}{version}, Alpine has {have}")
    if unsatisfied:
        raise RuntimeError("versioned dependencies Alpine 3.25 cannot satisfy:\n  "
                           + "\n  ".join(sorted(set(unsatisfied))))
    return f"{arch}: {len(wanted)} required Alpine packages available"


with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
    for result in pool.map(check, lock["rootfs"]):
        print(result)


# uflinux-desktop-meta depends on the desktop's own software, which only the apps
# repository carries, so its index has to stay reachable and keep providing every
# one of those names. The index is deliberately not pinned by hash: the repository
# is republished whenever its packages are rebuilt, so the URL itself is the stable
# input and the packages are checked against the live index (same policy as the
# Nura suite).
#
# Only a release tag is gated on the result. The apps repository is published
# independently of this one, so an ordinary check build must not fail because it
# is briefly unavailable or mid-republish; there the outcome is a warning. The
# image stage still needs the packages, so a release candidate cannot ship an
# image that could not resolve them.
apps = lock["apps"]
APPS_REQUIRED = ci_matrix.is_release(os.environ.get("EVENT", ""), os.environ.get("REF", ""))


def check_apps(arch):
    url = f"{apps['url']}/{arch}/APKINDEX.tar.gz"
    try:
        index = index_entries(url)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            raise RuntimeError(
                f"{arch}: apps repository index is missing at {url}; "
                "restore the architecture in the apps repository before building"
            ) from error
        raise
    found = set(re.findall(r"^P:(.+)$", index, re.M))
    missing = APPS_PACKAGES - found
    if missing:
        raise RuntimeError(f"{arch}: apps packages unavailable: {', '.join(sorted(missing))}")
    capabilities = {}
    for entry in index.split("\n\n"):
        fields = dict(line.split(":", 1) for line in entry.splitlines() if ":" in line)
        if package := fields.get("P"):
            capabilities.setdefault(package, set()).update(fields.get("p", "").split())
    if not any(name.partition("=")[0] == "uflinux-rds-moonlight-session"
               for name in capabilities.get("uflinux-rds-server", ())):
        raise RuntimeError(f"{arch}: publish uflinux-rds-server with the Moonlight session provider")
    if "uflinux-files-picker=1" not in capabilities.get("uflinux-files", ()):
        raise RuntimeError(f"{arch}: publish uflinux-files with Picker1 before assembling desktop images")
    return f"{arch}: apps index provides {len(found)} packages"


# Both keys the image trusts have to still be published. The apps repository
# republishes the web browser rather than rebuilding it, so those APKs keep the
# signature of the browser's own repository: a repository that stopped publishing
# that key would install everything on the desktop except the browser.
def check_keys():
    for what, url, sha256 in (("apps", apps["repository_key"], apps["repository_key_sha256"]),
                              ("web browser", apps["browser_key"], apps["browser_key_sha256"])):
        published = urllib.request.urlopen(url, timeout=90).read()
        if hashlib.sha256(published).hexdigest() != sha256:
            raise RuntimeError(f"apps repository {what} key at {url} no longer matches the pinned one")
    return "apps repository signing keys match the pinned ones"


with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
    keys = pool.submit(check_keys)
    futures = {arch: pool.submit(check_apps, arch) for arch in apps["arches"]}
    try:
        print(keys.result())
    except Exception as error:
        if APPS_REQUIRED:
            raise
        print(f"warning: {error} (the apps repository is only required for releases)")
    for arch, future in futures.items():
        try:
            print(future.result())
        except Exception as error:
            if APPS_REQUIRED:
                raise
            print(f"warning: {error} (the apps repository is only required for releases)")


# The kernel is deliberately not pinned: a build takes the newest kernel release, and
# the driver recipe pins the driver version those kernel modules were built for, so
# the two only agree while somebody notices. When they stop agreeing the driver shard
# dies in its dependency stage twenty minutes in, saying only that a package cannot be
# resolved, and the reason is one API call away.
def check_kernel_driver():
    release = kernels()
    entry = release["packages"].get("x86_64", {}).get("nvidia", {}).get("nvidia")
    if entry is None:
        return "the newest kernel release carries no nvidia target; nothing pins it"
    shipped = re.match(r"linux-uflinux-nvidia-nvidia-open-(.+)-r\d+\.apk", entry["name"]).group(1)
    pinned = re.search(r"^_driverver=(.+)$",
                       (root / "aports/uflinux-nvidia/APKBUILD").read_text(), re.M).group(1)
    if pinned != shipped:
        raise RuntimeError(
            f"uflinux-nvidia pins driver {pinned} and the kernel release {release['tag']} "
            f"built its open modules for {shipped}; bump the recipe to match the kernel")
    return f"kernel release {release['tag']} carries the driver {pinned} the recipe pins"


print(check_kernel_driver())


devices = json.loads((root / "config/devices.json").read_text())
device_lock = json.loads((root / "config/devices.lock.json").read_text())["nura"]


def check_device(device_id):
    device = devices[device_id]
    messages = []
    for arch in device["arches"]:
        found, _ = alpine_index(arch)
        # The UFLinux subpackages are built from this repository's own aports tree,
        # and the Nura extras are validated against the pinned Nura index below.
        installed = [re.split(r"[=<>~]", name)[0] for name in device_packages(device, arch)
                     if not name.startswith(("uflinux", "linux-uflinux-"))
                     and re.split(r"[=<>~]", name)[0] not in device["nura_packages"]]
        missing = set(installed) - found - local
        if missing:
            raise RuntimeError(f"{device_id} ({arch}): unavailable device packages: {', '.join(sorted(missing))}")
        messages.append(f"{device_id} ({arch}): {len(installed)} device packages available")
    if device["nura"]:
        arch = device["arches"][0]
        # The Nura index is deliberately not pinned: postmarketOS rebuilds a
        # release branch's index regularly, so the pinned branch is the stable
        # input and the packages are checked against the branch's live index.
        url = f"{device_lock['mirror']}/{device_lock['branch']}/{arch}/APKINDEX.tar.gz"
        found = set(re.findall(r"^P:(.+)$", index_entries(url), re.M))
        missing = set(device["nura_packages"]) - found
        if missing:
            raise RuntimeError(f"{device_id}: unavailable Nura packages: {', '.join(sorted(missing))}")
        messages.append(f"{device_id}: Nura {device_lock['branch']} index provides {len(device['nura_packages'])} extra packages")
    return messages


with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
    for result in pool.map(check_device, sorted(devices)):
        for line in result:
            print(line)
