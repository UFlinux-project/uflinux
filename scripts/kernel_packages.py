"""Import signed kernel release packages for use by stock Alpine apk-tools.

Each flavour is published as two or three packages: the kernel itself and the
modules it loads, which the kernel package depends on by exact version, plus,
for a flavour that carries an out-of-tree driver, that driver's modules. All of
them are staged, since a repository holding only the kernel cannot satisfy the
dependency, and a driver left behind would never install.

The kernel is not pinned: the newest published release of the kernel repository
is used, and each asset is checked against the SHA-256 digest GitHub publishes
with it. Set UFLINUX_KERNEL_TAG to use one release explicitly, which is how a
job keeps every one of its steps on the same kernel.

An installed system gets its kernel from a repository rather than from a release,
and the kernel repository publishes one for itself: config/kernels.json names it,
kernel_repository() turns it into the line a client reads, and the release stage
checks that it really serves the packages the release holds. Builds instead stage
what they need (stage_kernels), because a build pins a release while the site
always serves the newest one, and a kernel that arrived mid-build would be a
different kernel from the one the rest of that build was verified against.
"""
import hashlib
import json
import os
import struct
import time
import urllib.error
import urllib.request
from pathlib import Path
import subprocess
import tempfile
import zlib

PROJECT = Path(__file__).resolve().parents[1]
CONFIG = json.loads((PROJECT / "config/kernels.json").read_text())
REPOSITORY = CONFIG["repository"]
SITE = CONFIG["site"]
# The site's own root, one level above the Alpine series it indexes: that is where it
# publishes the release it serves and the key that signs it, which is what a client
# that trusts this repository has to be able to check.
SITE_ROOT = SITE.rsplit("/", 1)[0]
KEY = CONFIG["key"]["name"]
KEY_FILE = PROJECT / "aports/uflinux" / KEY
API = "https://api.github.com/repos/" + REPOSITORY + "/releases"
LIVE_TARGET = {"x86_64": "x86_64", "aarch64": "aarch64"}

_resolved = None


def _release(tag=None):
    request = urllib.request.Request(
        API + ("/latest" if tag is None else "/tags/" + tag),
        headers={"Accept": "application/vnd.github+json", "User-Agent": "uflinux-build"})
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        request.add_header("Authorization", "Bearer " + token)
    for attempt in range(3):
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.loads(response.read())
        except urllib.error.HTTPError as error:
            if error.code < 500 or attempt == 2:
                raise RuntimeError(f"Cannot read the kernel release {tag or 'latest'}: HTTP {error.code}")
            time.sleep(10 * (attempt + 1))
        except OSError as error:
            if attempt == 2:
                raise RuntimeError(f"Cannot read the kernel release {tag or 'latest'}: {error}")
            time.sleep(10 * (attempt + 1))


def describe(release):
    """The kernel index for a release document read from the release server."""
    tag = release["tag_name"]
    assets = {asset["name"]: asset for asset in release.get("assets", [])}
    packages = {}
    drivers = CONFIG.get("driver", {})
    for arch, targets in CONFIG["targets"].items():
        entries = {}
        for target in targets:
            prefix = f"linux-uflinux-{target}-"
            driver = drivers.get(target)
            # The modules package shares the prefix, so the kernel is whichever
            # asset is not it; the modules name is then built from the version
            # rather than guessed at, which keeps both lookups exact. A driver
            # package is named after the kernel it was built for, so it shares
            # the prefix as well and is excluded here too.
            kernel = next((name for name in assets
                           if name.startswith(prefix) and name.endswith(".apk")
                           and not name[len(prefix):].startswith("modules-")
                           and not (driver and name.startswith(driver))), None)
            if kernel is None:
                raise RuntimeError(f"Kernel release {tag} has no {arch}/{target} package")
            modules = prefix + "modules-" + kernel[len(prefix):]
            if modules not in assets:
                raise RuntimeError(f"Kernel release {tag} has no {arch}/{target} modules package")
            entries[target] = {"name": kernel, "sha256": _digest(assets, tag, kernel),
                               "modules": {"name": modules,
                                           "sha256": _digest(assets, tag, modules)}}
            # A driver is versioned by what it drives, not by the kernel, so its
            # name cannot be built from the kernel's and it is found by prefix
            # instead, under the "nvidia" key that names the driver itself. The
            # release may carry the flavour without it, when the out-of-tree
            # build is the part that failed, so a missing driver only leaves the
            # entry out rather than refusing the release.
            if driver:
                package = next((name for name in assets
                                if name.startswith(driver) and name.endswith(".apk")), None)
                if package is not None:
                    entries[target]["nvidia"] = {"name": package,
                                                 "sha256": _digest(assets, tag, package)}
        packages[arch] = entries
    return {"tag": tag,
            "base": f"https://github.com/{REPOSITORY}/releases/download/{tag}",
            "key": CONFIG["key"],
            "packages": packages}


def _digest(assets, tag, name):
    digest = assets[name].get("digest", "")
    if not digest.startswith("sha256:"):
        raise RuntimeError(f"Kernel release {tag} publishes no checksum for {name}")
    return digest.removeprefix("sha256:")


def resolve(tag=None):
    """Describe the kernel packages published in *tag*, or in the newest release."""
    return describe(_release(tag))


def kernels():
    """The kernel index, read from the release server the first time it is needed."""
    global _resolved
    if _resolved is None:
        _resolved = resolve(os.environ.get("UFLINUX_KERNEL_TAG") or None)
    return _resolved


def kernel_fingerprint():
    """The kernel build input: what we require, not which release supplied it.

    The release moves on its own, so hashing the resolved index would make an
    existing workdir look stale the moment the kernel repository publishes.
    """
    return {"repository": REPOSITORY, "key": CONFIG["key"], "targets": CONFIG["targets"],
            "driver": CONFIG.get("driver", {})}


def live_flavor(arch):
    return "uflinux-" + LIVE_TARGET[arch] if arch in LIVE_TARGET else "lts"


def kernel_index(source, arch):
    """The index of a staged kernel directory, as a build passes it to apk.

    A path ending in .adb names the index file itself, which is what apk needs to
    know: a bare directory would be read in the older layout, whose index file has
    another name and another format.
    """
    return f"{source}/{arch}/Packages.adb"


def kernel_repository(arch):
    """The line an installed system reads to upgrade its kernel, or None.

    The kernel repository's own site, so the packages an upgrade installs are the
    ones the kernel release holds rather than copies this release re-published, and
    so the distro repository stays the size of the software it builds itself. The
    keyword is what asks for the newer index format the site serves; without it apk
    would look for the older one and find nothing.
    """
    if arch not in CONFIG["targets"]:
        return None
    return "v3 " + SITE


def _read(stream, count):
    """Read exactly count bytes, or everything a closed stream still holds."""
    chunks = []
    while count > 0:
        chunk = stream.read(count)
        if not chunk:
            break
        chunks.append(chunk)
        count -= len(chunk)
    return b"".join(chunks)


def _ownership_header(stream, name):
    """Return the leading ADB block with the package owner changed to root.

    The release packages are built as an unprivileged user, so every path they
    carry is owned by nobody:nobody. apk restores that owner, and a package it
    could not restore is reported broken, which aborts the installer: /boot is
    the vfat ESP on a UEFI system, and vfat cannot hold an owner other than the
    one it was mounted with. The owner is named once, in the string table of
    the descriptor block, so the change is a length preserving replacement of
    that one name. The same string is the group, and the signature covers the
    data blocks alone, so stage_kernels() restores validity by re-signing.
    """
    header = _read(stream, 16)
    magic, field = struct.unpack_from("<8sI", header, 0)
    if magic != b"ADB.pckg" or field >> 30 or not 16 <= field <= 16 * 1024 * 1024:
        raise ValueError(f"Unexpected kernel APK descriptor in {name}")
    block = header + _read(stream, field - 8)
    if len(block) != field + 8 or block.count(b"\x06nobody\x00") != 1:
        raise ValueError(f"Unexpected kernel APK ownership in {name}")
    return block.replace(b"\x06nobody\x00", b"\x04root\x00\x00\x00")


def deflate_package(source, destination):
    """Rewrap the signed ADB stream, changing only the package ownership."""
    with source.open("rb", buffering=0) as original, destination.open("wb") as output:
        header = original.read(6)
        if header[:5] != b"ADBc\x02":
            raise ValueError(f"Unexpected kernel APK compression in {source.name}")
        compressor = zlib.compressobj(level=6, wbits=-15)
        output.write(b"ADBd")
        with subprocess.Popen(["zstd", "-dc"], stdin=original, stdout=subprocess.PIPE) as decoder:
            output.write(compressor.compress(_ownership_header(decoder.stdout, source.name)))
            while chunk := decoder.stdout.read(1024 * 1024):
                output.write(compressor.compress(chunk))
            if decoder.wait():
                raise RuntimeError(f"Could not decompress {source.name}")
        output.write(compressor.flush())


def stage_kernels(builder, arch, directory, targets=None):
    from builder import SIGNING_PRIVATE, download_pinned

    index = kernels()
    if arch not in index["packages"]:
        return
    key = KEY_FILE.read_bytes()
    if hashlib.sha256(key).hexdigest() != index["key"]["sha256"]:
        raise ValueError("Bundled kernel signing key differs from the release pin")
    builder.put("etc/apk/keys/" + KEY, key.decode())
    directory.mkdir(parents=True, exist_ok=True)
    relative = "/" + directory.relative_to(builder.root).as_posix()
    packages = []
    for target, item in index["packages"][arch].items():
        if targets is not None and target not in targets:
            continue
        # The kernel depends on its own modules by exact version, so both have
        # to land in the same repository or the install is unresolvable, and a
        # driver staged anywhere else could never be pulled in with the kernel
        # it was built for, so the three travel together.
        driver = item.get("nvidia")
        for asset in [item, item["modules"]] + ([driver] if driver else []):
            name = asset["name"]
            source = builder.cache / "downloads" / "kernels" / index["tag"] / name
            download_pinned(f"{index['base']}/{name}", asset["sha256"], "sha256", source)
            with tempfile.TemporaryDirectory(dir=directory) as temporary:
                converted = Path(temporary) / name
                deflate_package(source, converted)
                converted.replace(directory / name)
            # The ownership rewrite invalidates the release signature, and the
            # release key is not one this build can sign with. adbsign keeps the
            # deflate framing of its input and always exits zero, so the following
            # verification is what decides.
            builder.chroot("apk", "adbsign", "--allow-untrusted", "--reset-signatures",
                           "--sign-key", SIGNING_PRIVATE, f"{relative}/{name}")
            packages.append(f"{relative}/{name}")
    builder.chroot("apk", "verify", *packages)
    builder.chroot("apk", "mkndx", "--sign-key", SIGNING_PRIVATE,
                   "--output", relative + "/Packages.adb", *packages)
    builder.chroot("apk", "verify", relative + "/Packages.adb")
