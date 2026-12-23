"""Import signed kernel release packages with native Zstandard support.

Each flavour is published as two or three packages: the kernel itself and the
modules it loads, which the kernel package depends on by exact version, plus,
for a flavour that carries an out-of-tree driver, that driver's modules. All of
them are staged, since a repository holding only the kernel cannot satisfy the
dependency, and a driver left behind would never install.

The kernel is not pinned: the newest published release of the kernel repository
is used, and each asset is checked against the SHA-256 digest GitHub publishes
with it. Set UFLINUX_KERNEL_TAG to use one release explicitly, which is how a
job keeps every one of its steps on the same kernel.

Installed systems use the unified repository. Image builds stage their pinned kernels.
"""
import hashlib
import json
import os
import re
import shutil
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
KEY = CONFIG["key"]["name"]
KEY_FILE = PROJECT / "aports/uflinux" / KEY
API = "https://api.github.com/repos/" + REPOSITORY + "/releases"
LIVE_TARGET = {arch: arch for arch in CONFIG["targets"]}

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
    optional = CONFIG.get("optional", {})
    for arch, targets in CONFIG["targets"].items():
        entries = {}
        for target in targets:
            prefix = f"linux-uflinux-{target}-"
            driver = drivers.get(target)
            bundle = optional.get(target, [])
            # The modules package shares the prefix, so the kernel is whichever
            # asset is not it; the modules name is then built from the version
            # rather than guessed at, which keeps both lookups exact. A driver
            # package is named after the kernel it was built for, so it shares
            # the prefix as well and is excluded here too.
            kernel = next((name for name in assets
                           if name.startswith(prefix)
                           and re.fullmatch(r"[0-9][0-9.]*(?:_rc[0-9]+)?-r[0-9]+\.apk", name[len(prefix):])
                           and not (driver and name.startswith(driver))), None)
            if kernel is None:
                # Pinned releases may predate a flavor.
                if (target == "ppc64le" or bundle) and not any(
                    name.endswith(".apk") and (name.startswith(prefix) or
                                               any(name.startswith(pkg + "-") for pkg in bundle))
                    for name in assets
                ):
                    continue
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
            found = {pkg: [name for name in assets if re.fullmatch(
                     rf"{re.escape(pkg)}-[0-9][0-9.]*-r[0-9]+\.apk", name)] for pkg in bundle}
            if any(found.values()):
                if (not all(len(names) == 1 for names in found.values()) or
                        len({names[0].removeprefix(pkg + "-") for pkg, names in found.items()}) != 1):
                    raise RuntimeError(f"Kernel release {tag} has an incomplete {target} driver stack")
                entries[target]["driver_assets"] = {
                    pkg: {"name": names[0], "sha256": _digest(assets, tag, names[0])}
                    for pkg, names in found.items()
                }
        if entries:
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
            "driver": CONFIG.get("driver", {}), "optional": CONFIG.get("optional", {})}


def live_flavor(arch):
    return "uflinux-" + LIVE_TARGET[arch] if arch in LIVE_TARGET else "lts"


def kernel_index(source, arch):
    """The index of a staged kernel directory, as a build passes it to apk.

    A path ending in .adb names the index file itself, which is what apk needs to
    know: a bare directory would be read in the older layout, whose index file has
    another name and another format.
    """
    return f"{source}/{arch}/Packages.adb"


def kernel_assets(target, item):
    package = "linux-uflinux-" + target
    yield package, item
    yield package + "-modules", item["modules"]
    if "nvidia" in item:
        asset = item["nvidia"]
        yield asset["name"].removesuffix(".apk").rsplit("-", 2)[0], asset
    yield from item.get("driver_assets", {}).items()


def local_kernel_pair(source, arch):
    """Select the single generic kernel and matching modules from a kernel build."""
    package = "linux-" + live_flavor(arch)
    paths = sorted(source.glob(package + "-*.apk"))
    pattern = re.compile(re.escape(package) + r"-([0-9][0-9.]*(?:_rc[0-9]+)?-r[0-9]+)\.apk")
    match = next((found for path in paths if (found := pattern.fullmatch(path.name))), None)
    if not match or len(paths) != 2 or not (source / f"{package}-modules-{match[1]}.apk").is_file():
        raise ValueError(f"Expected one matching {package} kernel and modules pair in {source}")
    return {package: source / match[0],
            package + "-modules": source / f"{package}-modules-{match[1]}.apk"}


def stage_local_kernel(builder, source, fingerprint, directory):
    """Verify a local development pair with its own key, then use the image key.

    The build key from kernel/scripts/package.sh must never become a trust
    anchor in the live or installed system. Keep its keyring private to import.
    """
    from builder import sha
    import apk3

    arch = builder.args.arch
    if builder.args.release:
        raise ValueError("A local kernel is only supported on development images")
    key = source / f"uflinux-build-{LIVE_TARGET[arch]}.ec.pem.pub"
    packages = local_kernel_pair(source, arch)
    directory.mkdir(parents=True, exist_ok=True)
    (builder.root / "incoming").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=builder.root) as temp:
        root = Path(temp)
        keys = root / "keys"
        keys.mkdir()
        copied_key = keys / key.name
        shutil.copyfile(key, copied_key)
        if sha(copied_key) != fingerprint:
            raise ValueError("Local kernel APK signing key does not match its pin")
        key_dir = "/" + root.name + "/keys"
        digests = {}
        for name, path in packages.items():
            copied = root / path.name
            shutil.copyfile(path, copied)
            apk3.require(copied)
            relative = "/" + root.name + "/" + path.name
            builder.chroot("apk", "--keys-dir", key_dir, "verify", relative)
            result = builder.chroot("apk", "--keys-dir", key_dir, "adbdump", "--format", "json",
                                    relative, stdout=subprocess.PIPE)
            info = json.loads(result.stdout)["info"]
            if (info["name"] != name or info["arch"] != arch or
                    f"{name}-{info['version']}.apk" != path.name):
                raise ValueError(f"Local kernel metadata does not match {path.name}")
            if name == "linux-" + live_flavor(arch) and (
                    f"{name}-modules={info['version']}" not in info.get("depends", [])):
                raise ValueError("Local kernel is missing its exact modules dependency")
            digests[path.name] = sha(copied)
        for path in packages.values():
            builder.resign(root / path.name, directory, key_dir)
    builder.index(directory)
    return {"key_sha256": fingerprint, "packages": digests}


def stage_kernels(builder, arch, directory, targets=None, *, signing_key=None):
    from builder import SIGNING_PRIVATE, download_pinned

    index = kernels()
    if arch not in index["packages"]:
        return
    key = KEY_FILE.read_bytes()
    if hashlib.sha256(key).hexdigest() != index["key"]["sha256"]:
        raise ValueError("Bundled kernel signing key differs from the release pin")
    builder.put_apps_keys()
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
        for _, asset in kernel_assets(target, item):
            name = asset["name"]
            source = builder.cache / "downloads" / "kernels" / index["tag"] / name
            download_pinned(f"{index['base']}/{name}", asset["sha256"], "sha256", source)
            import apk3
            apk3.require(source)
            shutil.copyfile(source, directory / name)
            packages.append(f"{relative}/{name}")
    builder.chroot("apk", "verify", *packages)
    builder.chroot("apk", "mkndx", "--compression", "zstd:9", "--sign-key", signing_key or SIGNING_PRIVATE,
                   "--output", relative + "/Packages.adb", *packages)
    builder.chroot("apk", "verify", relative + "/Packages.adb")
