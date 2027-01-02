#!/usr/bin/env python3
"""Check declared desktop/installer dependencies against every target repository."""
import argparse
import concurrent.futures
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import shlex
import sys
import subprocess
import tempfile
import tarfile
import time
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
from builder import PROFILE_ARCHES, browser_packages, device_packages, firmware_packages, kernels

root = Path(__file__).resolve().parents[1]
lock = json.loads((root / "config/sources.lock.json").read_text())
text = (root / "aports/uflinux/APKBUILD").read_text()
text += (root / "aports/uflinux-install/APKBUILD").read_text()
text += (root / "aports/uflinux-oobe/APKBUILD").read_text()
required = set()
for block in re.findall(r'\bdepends="([^"]*)"', text):
    for item in shlex.split(block):
        name = re.split(r"[=<>~]", item)[0]
        if not name.startswith(("uflinux", "$")):
            required.add(name)
required.update({"linux-lts", "xfsprogs", "alpine-conf", "rust", "cargo", "cargo-auditable",
                 "gtk4.0-dev", "gtk4-layer-shell-dev", "pulseaudio-dev", "openssl-dev", "abuild"})
required.update({"wlroots0.20-dev", "wayland-protocols", "libseat-dev", "libinput-dev", "pipewire-dev", "clang23-dev", "foot", "grim", "mesa-egl", "xwayland"})
required.update({"polkit-dev", "eudev-dev", "vulkan-loader-dev", "mesa-dev", "pkgconf",
                 "ddcutil", "tzdata", "vulkan-loader", "mesa-vulkan-ati", "mesa-vulkan-swrast"})
required.update({"bison", "flex", "gawk", "bsd-compat-headers", "gettext-dev", "xz-dev"})
required.update({"grub-mkfont", "py3-fonttools", "py3-pillow", "rsvg-convert", "libx11-dev", "make"})
required.update({"tlp", "tlp-openrc", "tlp-udev"})
required.update({"py3-atspi", "wtype", "gcc", "musl-dev", "wayland-dev", "libxkbcommon-dev", "desktop-file-utils", "wlr-randr"})
required.update({"autoconf", "automake", "dbus-dev", "glib-dev", "libmnl-dev", "libnftnl-dev", "libtool", "readline-dev", "linux-headers"})
# The profiling toolchain and the display stack the Settings, compositor, ConnMan and GPU Screen
# Recorder recipes ask for. The recipes scanned above exclude those packages, so the names
# those recipes depend on are listed here instead; Remote Desktop's own build
# requirements left with the package, and what remains is what the recipes still in
# this repository actually install.
required.update({"cmake", "zlib-dev", "zstd-dev", "ffmpeg", "libva",
                 "llvm23", "llvm23-dev", "llvm23-static", "llvm23-gtest", "clang23", "samurai",
                 "libxml2-dev", "coreutils", "font-dejavu"})
required.update({"fmt-dev", "spdlog-dev", "nlohmann-json", "pcre2-dev", "bpftool", "libbpf-dev",
                 "lld23", "pkgconf", "bash"})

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


# The desktop's own software is not Alpine's either: the desktop packages ask for
# it, and only the apps repository carries it, so these names are held against that
# index by check_apps() below instead of against Alpine's. The uflinux- prefixed
# ones were already dropped by the rule that built `required`; the unprefixed
# names are excluded from the Alpine check here.
APPS_PACKAGES = {"uflinux-files", "uflinux-files-desktop", "uflinux-files-searchd",
                 "uflinux-files-mount-helper", "uflinux-software", "uflinux-software-system",
                 "uflinux-software-data", "uflinux-hardinfo2", "mission-center", "hylki",
                 "uflinux-rds", "uflinux-rds-server", "uflinux-rds-web", "uflinux-rds-system",
                 "uflinux-rds-vaapi", "uflinux-rds-moonlight", "uflinux-bridge-advisor"}
# The nouveau video firmware on the image's firmware list is an app too, for this
# purpose: the apps repository publishes it, so it is the apps index that has to
# have it, and Alpine's, which has never been allowed to carry it, must not be
# asked. See config/firmware-packages.txt.
APPS_PACKAGES.add("linux-firmware-nouveau")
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
    if "-r" in wanted:
        # App package updates often change only the APK release number.
        ours += (int(have.partition("-r")[2] or 0),)
        theirs += (int(wanted.partition("-r")[2]),)
    order = (ours > theirs) - (ours < theirs)
    return {">=": order >= 0, "<=": order <= 0, ">": order > 0, "<": order < 0,
            "=": order == 0}[operator]


# Every index below is a live URL, so a mirror briefly returning 503 has to be
# retried rather than fail the whole gate. A 404 is a real problem and is
# reported immediately.
RETRIES = 3
RETRY_DELAY = 10


def fresh(url, key):
    """The published manifest or index under a cache key of this preflight's own.

    The origin serves an index that the CDN then holds for hours, so a release
    started just after a publication can be told for hours that the publication
    has not happened: every read answers from the copy cached before it. The
    publisher already works around exactly this when it verifies its own upload
    (check_https() in repository/publish.py), and the key is the published
    manifest's id, so a new publication is a new key and a stale edge copy can
    never answer for it. Only the three names a publication rewrites are asked
    this way; the packages beside them are content addressed and cache well.
    """
    return url + ("&" if "?" in url else "?") + "snapshot=" + key


def transient(error):
    # HTTPError is a subclass of URLError. A bad path or denied request
    # should fail even when a release is waiting for the publisher.
    if isinstance(error, urllib.error.HTTPError):
        return error.code == 429 or 500 <= error.code < 600
    return isinstance(error, (urllib.error.URLError, TimeoutError, ConnectionError,
                              http.client.IncompleteRead))


def fetch(url):
    for attempt in range(RETRIES):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except (OSError, http.client.IncompleteRead) as error:
            if not transient(error) or attempt + 1 == RETRIES:
                error.add_note(f"While fetching {url}")
                raise
        time.sleep(RETRY_DELAY * (attempt + 1))


def index_entries(url):
    with tarfile.open(fileobj=io.BytesIO(fetch(url)), ignore_zeros=True) as archive:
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
    # empty none. Anything new that Alpine ships would otherwise go missing. The
    # list also carries this project's own nouveau video firmware, which Alpine has
    # never had: NVIDIA's licence keeps it out of linux-firmware, so it comes from
    # the apps repository and check_apps() below is what holds it to an index.
    shipped = {name for name in found if name.startswith("linux-firmware")}
    expected = shipped - {"linux-firmware", "linux-firmware-none", "linux-firmware-qcom"}
    listed = set(firmware_packages())
    ours = listed & APPS_PACKAGES
    if listed - ours != expected:
        raise RuntimeError(f"{arch}: firmware list is out of date: "
                           f"missing {', '.join(sorted(expected - (listed - ours))) or '-'}; "
                           f"stale {', '.join(sorted((listed - ours) - expected)) or '-'}")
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
    if arch in PROFILE_ARCHES:
        wanted.update({"compiler-rt", "py3-gobject3"})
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


# Resolve one signed application snapshot for all image consumers.
# Every image uses the published apps. Fail before image assembly if a target
# architecture cannot resolve them, and report problems on other arches.
apps = lock["apps"].copy()
image_matrix = os.environ.get("IMAGE_MATRIX")
required_apps_arches = ({job["arch"] for job in json.loads(image_matrix)["include"]}
                        if image_matrix is not None else set(apps["arches"]))


class AppsPending(RuntimeError):
    """The signed feed does not yet contain the required application versions."""


def check_apps(arch, catalog):
    packages = [item for item in catalog[arch].values() if item["project"] == "apps"]
    found = {item["name"] for item in packages}
    missing = APPS_PACKAGES - found
    if missing:
        raise AppsPending(f"{arch}: apps packages unavailable: {', '.join(sorted(missing))}")
    capabilities = {}
    versions = {}
    for item in packages:
        capabilities.setdefault(item["name"], set()).update(item.get("provides", []))
        versions.setdefault(item["name"], set()).add(item["version"])
    # Mixed desktop releases can pull in the old compositor through RDS.
    outdated = set()
    for _, name, op, wanted in CONSTRAINTS:
        if name in APPS_PACKAGES and not any(satisfies(v, op, wanted) for v in versions[name]):
            outdated.add(name)
    browser_capabilities = capabilities.get("uflinux-webbrowser", ())
    if arch in {"x86_64", "aarch64"} and "uflinux-webbrowser-secret-service=1" not in browser_capabilities:
        outdated.add("uflinux-webbrowser")
    if outdated:
        raise AppsPending(f"{arch}: publish {', '.join(sorted(outdated))} before assembling images")
    if not any(name.partition("=")[0] == "uflinux-rds-moonlight-session"
               for name in capabilities.get("uflinux-rds-server", ())):
        raise AppsPending(f"{arch}: publish uflinux-rds-server with the Moonlight session provider")
    if "uflinux-files-picker=1" not in capabilities.get("uflinux-files", ()):
        raise AppsPending(f"{arch}: publish uflinux-files with Picker1 before assembling desktop images")
    return f"{arch}: apps index provides {len(found)} packages"


def check_keys():
    published = fetch(apps["repository_key"])
    if hashlib.sha256(published).hexdigest() != apps["repository_key_sha256"]:
        raise RuntimeError("Unexpected UFLinux signing key")
    return "apps repository signing keys match the pinned ones"


# The kernel is deliberately not pinned: a build takes the newest kernel release, and
# the driver recipe pins the driver version those kernel modules were built for, so
# the two only agree while somebody notices. When they stop agreeing the driver shard
# dies in its dependency stage twenty minutes in, saying only that a package cannot be
# resolved, and the reason is one API call away.
def check_kernel_driver():
    release = kernels()
    entry = release["packages"].get("x86_64", {}).get("nvidia", {}).get("nvidia")
    if entry is None:
        raise RuntimeError(f"Kernel release {release['tag']} is missing x86_64 NVIDIA open modules")
    shipped = re.match(r"linux-uflinux-nvidia-nvidia-open-(.+)-r\d+\.apk", entry["name"]).group(1)
    pinned = re.search(r"^_driverver=(.+)$",
                       (root / "aports/uflinux-nvidia/APKBUILD").read_text(), re.M).group(1)
    if pinned != shipped:
        raise RuntimeError(
            f"uflinux-nvidia pins driver {pinned} and the kernel release {release['tag']} "
            f"built its open modules for {shipped}; bump the recipe to match the kernel")
    return f"kernel release {release['tag']} carries the driver {pinned} the recipe pins"


devices = json.loads((root / "config/devices.json").read_text())
device_lock = json.loads((root / "config/devices.lock.json").read_text())["nura"]


def check_device(device_id):
    device = devices[device_id]
    messages = []
    for arch in device["arches"]:
        found, _ = alpine_index(arch)
        # The UFLinux subpackages are built from this repository's own aports tree,
        # and the Nura extras are validated against the pinned Nura index below. The
        # apps repository's names are held against the apps index by check_apps(),
        # and the shared firmware list it feeds now carries one of them.
        installed = [re.split(r"[=<>~]", name)[0] for name in device_packages(device, arch)
                     if not name.startswith(("uflinux", "linux-uflinux-"))
                     and re.split(r"[=<>~]", name)[0] not in device["nura_packages"]]
        missing = set(installed) - found - local - APPS_PACKAGES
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


def signed_manifest():
    from builder import APPS_BUNDLED_KEY
    url = apps["url"]
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        # The id is not known until the manifest has been read, so the first read
        # asks with a key no earlier run used; the index reads beside it use the id.
        nonce = str(time.time_ns())
        for suffix in ("json", "sig"):
            name = "manifest." + suffix
            (root / name).write_bytes(fetch(fresh(url + "/" + name, nonce)))
        subprocess.run(["openssl", "dgst", "-sha256", "-verify", APPS_BUNDLED_KEY,
                        "-signature", root / "manifest.sig", root / "manifest.json"], check=True)
        return json.loads((root / "manifest.json").read_bytes())


def ready_manifest(wait_seconds):
    # A release and an apps publication can run concurrently. Poll only the
    # metadata until it is usable, then stage exactly the snapshot we checked.
    deadline = time.monotonic() + wait_seconds
    while True:
        try:
            manifest = signed_manifest()
            for arch in apps["arches"]:
                try:
                    print(check_apps(arch, manifest["catalog"]))
                except AppsPending as error:
                    if arch in required_apps_arches:
                        raise
                    print(f"warning: {error}")
            print(check_keys())
            return manifest
        except (AppsPending, OSError, http.client.IncompleteRead) as error:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not (isinstance(error, AppsPending) or transient(error)):
                raise
            delay = min(300, remaining)
            print(f"{apps['url']}: {error}. Retrying in {delay:.0f}s.", flush=True)
            time.sleep(delay)


def snapshot(destination, manifest):
    from builder import sha
    url = apps["url"]

    def stage(arch):
        directory = destination / arch
        directory.mkdir(parents=True, exist_ok=True)
        for name, (owner, digest) in manifest["files"].items():
            if not name.startswith(arch + "/") or (owner != "apps" and name != arch + "/Packages.adb"):
                continue
            filename = name.split("/", 1)[1]
            if not re.fullmatch(r"[a-zA-Z0-9_+.~-]+\.apk|Packages\.adb", filename):
                raise ValueError("Invalid snapshot path")
            if owner == "apps":
                identity = manifest["catalog"][arch][filename]["hashes"]
                if not re.fullmatch("[a-f0-9]{64}", identity):
                    raise ValueError("Invalid package identity")
                path = f"{arch}/{identity}/{filename}"
            else:
                path = name
            target = directory / filename
            # The index is the one file here whose name does not change with its
            # content, so it is the one that has to be asked for afresh.
            target.write_bytes(fetch(fresh(f"{url}/{path}", manifest["id"])
                                     if filename == "Packages.adb" else f"{url}/{path}"))
            if sha(target) != digest:
                raise ValueError("Application snapshot changed, retry the preflight")
        if not (directory / "Packages.adb").is_file():
            raise ValueError("Missing application index")
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(stage, required_apps_arches))
    print("Pinned apps from " + manifest["id"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage", choices=("build", "apps", "all"), default="all")
    parser.add_argument("--snapshot", type=Path)
    parser.add_argument("--wait-for-apps", type=int, default=0, metavar="SECONDS",
                        help="Wait for the signed app feed to recover or catch up")
    args = parser.parse_args()
    stage = args.stage
    if stage in ("all", "build"):
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            for result in pool.map(check, lock["rootfs"]):
                print(result)
        print(check_kernel_driver())
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            for result in pool.map(check_device, sorted(devices)):
                for line in result:
                    print(line)
    if stage in ("all", "apps"):
        manifest = ready_manifest(args.wait_for_apps)
        if args.snapshot:
            snapshot(args.snapshot, manifest)


if __name__ == "__main__":
    main()
