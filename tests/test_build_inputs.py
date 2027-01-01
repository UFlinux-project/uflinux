import gzip
import importlib.machinery
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import builder
from vm_control import DESKTOP_PACKAGES
from sbom import apk_metadata, generate


def stream(name, contents):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w") as tar:
        entry = tarfile.TarInfo(name)
        entry.size = len(contents)
        tar.addfile(entry, io.BytesIO(contents))
    return gzip.compress(data.getvalue(), mtime=0)


class ApkTests(unittest.TestCase):
    def test_resigning_preserves_control_and_data(self):
        control = stream(".PKGINFO", b"pkgname = ironbar\npkgver = 0.19.1-r0\n")
        data = stream("usr/bin/ironbar", b"test ELF payload")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.apk"
            path.write_bytes(stream(".SIGN.RSA256.build.ec.pub", b"signature") + control + data)
            self.assertEqual(builder.split_apk(path), (control, data))
            before = builder.unsigned_digest(path)
            path.write_bytes(stream(".SIGN.RSA256.release.ec.pub", b"other signature") + control + data)
            self.assertEqual(builder.unsigned_digest(path), before)
            self.assertEqual(apk_metadata(path)["pkgname"], "ironbar")

    def test_unknown_stream_is_not_treated_as_signature(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.apk"
            path.write_bytes(stream("malicious", b"payload") + stream(".PKGINFO", b"pkgname = test") + stream("data", b"x"))
            with self.assertRaisesRegex(ValueError, "Unexpected"):
                builder.split_apk(path)

    def test_signature_names_lists_every_signature_stream(self):
        control = stream(".PKGINFO", b"pkgname = ironbar\n")
        data = stream("usr/bin/ironbar", b"payload")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.apk"
            stream_name = ".SIGN." + builder.SIGN_STREAM + "." + builder.SIGNING_KEY + ".pub"
            path.write_bytes(stream(stream_name, b"signature") + control + data)
            self.assertEqual(builder.signature_names(path), [stream_name])
            path.write_bytes(stream(stream_name, b"one") + stream(".SIGN.RSA512.other.pub", b"two")
                             + control + data)
            self.assertEqual(builder.signature_names(path), [stream_name, ".SIGN.RSA512.other.pub"])

    def test_streaming_reader_matches_concatenated_gzip(self):
        data = stream(".SIGN.RSA256.key", b"sig") + stream(".PKGINFO", b"pkgname = demo\n") + stream("file", bytes(range(256)) * 400)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "demo-1.apk"
            path.write_bytes(data)
            self.assertEqual(list(builder.gzip_file_members(path)), list(builder.gzip_members(data)))
            cache = Path(tmp) / "cache"
            cache.mkdir()
            builder.promote_apk(path, cache)
            self.assertEqual(len(list(cache.glob("demo-1.*.apk"))), 1)

    def test_kernel_apkv3_is_not_promoted_with_an_apkv2_cache_name(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "linux-uflinux-x86_64-7.3.6-r14.apk"
            cache = Path(tmp) / "cache"
            cache.mkdir()
            for header in (b"ADB.", b"ADBd", b"ADBc"):
                with self.subTest(header=header):
                    contents = header + b"payload"
                    path.write_bytes(contents)
                    builder.promote_apk(path, cache)
                    self.assertEqual(list(cache.iterdir()), [])
                    self.assertEqual(path.read_bytes(), contents)

    def test_missing_data_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.apk"
            path.write_bytes(stream(".PKGINFO", b"pkgname = test"))
            with self.assertRaises(ValueError):
                builder.split_apk(path)

    def test_truncated_gzip_rejected(self):
        with self.assertRaises((ValueError, EOFError)):
            list(builder.gzip_members(gzip.compress(b"payload")[:-6]))

    def test_default_repository_url_uses_custom_domain(self):
        expected = "https://repo.uflinux.org/apk/" + builder.LOCK["alpine"]["branch"] + "/uflinux"
        with patch.dict(os.environ, {"GITHUB_REPOSITORY": "UFlinux-project/uflinux"}):
            self.assertEqual(builder.repository_url(""), expected)
        with patch.dict(os.environ, {"GITHUB_REPOSITORY": "someone-else/uflinux3"}):
            self.assertEqual(builder.repository_url(""), expected)

    def test_repository_input_does_not_accept_shell_or_http(self):
        for value in ["http://example.org/apk", "https://example.org/apk\nother", "https://user@example.org/apk", "https://:token@example.org/apk", "https://example.org/$(id)"]:
            with self.subTest(value=value), self.assertRaises(ValueError):
                builder.repository_url(value)

    def test_spdx_ids_and_vendor_license_annotations(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "example_name-1.0_rc1.apk"
            path.write_bytes(stream(".PKGINFO", b"pkgname = example_name\npkgver = 1.0_rc1\nlicense = Public Domain\n") + stream("file", b"data"))
            generate(root, root / "sbom.json", "0.1.0", "x86_64", 0)
            package = json.loads((root / "sbom.json").read_text())["packages"][0]
            self.assertRegex(package["SPDXID"], r"^SPDXRef-[A-Za-z0-9.-]+$")
            self.assertEqual(package["licenseDeclared"], "NOASSERTION")
            self.assertIn("Public Domain", package["licenseComments"])


loader = importlib.machinery.SourceFileLoader("publisher", str(Path(builder.PROJECT) / "scripts/publish-repository.py"))
spec = importlib.util.spec_from_loader(loader.name, loader)
publisher = importlib.util.module_from_spec(spec)
loader.exec_module(publisher)

# The kernel index is resolved from the release server at build time; these
# tests only ask which packages an image installs, so they use the shared
# fixture instead of the current release.
_kernel_index = patch("builder.kernels", return_value=json.loads(
    (Path(__file__).resolve().parent / "fixtures" / "kernel-index.json").read_text()))


def setUpModule():
    _kernel_index.start()


def tearDownModule():
    _kernel_index.stop()


class PublicationTests(unittest.TestCase):
    def test_cleanup_refuses_to_traverse_active_mounts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "build"
            root.mkdir()
            sentinel = root / "sentinel"
            sentinel.write_text("keep")
            with patch.object(builder, "mounted_paths", return_value=[root / "dev"]):
                with self.assertRaisesRegex(RuntimeError, "active mounts"):
                    builder.remove_tree(root)
            self.assertEqual(sentinel.read_text(), "keep")

    def test_optional_and_compatibility_packages_are_published_but_not_required_in_the_iso(self):
        self.assertTrue(publisher.ISO_EXCLUDED_PACKAGES < publisher.ALLOWED)
        for name in ("uflinux-desktop-base", "uflinux-live", "uflinux-release", "uflinux-settings-system", "uflinux-ai-service"):
            self.assertTrue(publisher.required_in_iso(name), name)
        for name in ("uflinux-dbg", "uflinux-doc", "uflinux-settings-dev"):
            self.assertFalse(publisher.required_in_iso(name), name)
        for name in publisher.ISO_EXCLUDED_PACKAGES - {"uflinux-settings-daemon"}:
            self.assertFalse(publisher.required_in_iso(name), name)
            present = any(name in builder.device_packages(device, arch)
                          for device in builder.DEVICES.values() for arch in device["arches"])
            optional = builder.PACKAGE_NAMES["uflinux-nvidia"] | {"uflinux-ai-local", "uflinux", "uflinux-desktop-meta"}
            self.assertEqual(present, name not in optional, name)
            # ... and the live system must really not pull it in, or the exemption
            # would hide a missing ISO package.
            for recipe in ("profiles/genapkovl-uflinux.sh", "profiles/mkimg.uflinux.sh"):
                self.assertNotIn(name, (Path(builder.PROJECT) / recipe).read_text().split(), recipe)

    def test_every_required_package_reaches_the_live_image(self):
        # The publish gate compares the repository against the packages inside the
        # ISO, so anything we publish and do not exempt has to be pulled in by the
        # live profile, directly or through a dependency of a locally built
        # package. A split-out subpackage with no automatic dependency on its main
        # package is the classic way to break this.
        edges = {}
        for recipe in sorted((Path(builder.PROJECT) / "aports").glob("*/APKBUILD")):
            text = recipe.read_text()
            pkgname = re.search(r'^pkgname="?([^"\s]+)"?$', text, re.M).group(1)
            split = {pkgname: None}
            declared = re.search(r'^subpackages="([^"]*)"', text, re.M)
            if declared:
                for item in shlex.split(declared.group(1)):
                    name, _, split_function = item.partition(":")
                    function = split_function.partition(":")[0]
                    split[name.replace("$pkgname", pkgname)] = function or None
            for name, function in split.items():
                if function is None:
                    body = re.split(r"^\w+\(\) \{", text, maxsplit=1)[0]
                else:
                    body = text.split(function + "() {", 1)[1].split("\n}", 1)[0]
                for block in re.findall(r'depends="([^"]*)"', body):
                    for token in shlex.split(block.replace("$pkgname", pkgname)):
                        if token.startswith(("!", "$")):
                            continue
                        edges.setdefault(name, set()).add(re.split(r"[=<>~]", token)[0])
        seeds = set()
        for recipe in ("profiles/genapkovl-uflinux.sh", "profiles/mkimg.uflinux.sh"):
            text = (Path(builder.PROJECT) / recipe).read_text()
            for listed in re.findall(r'apks="\$apks ([^"]*)"', text) + \
                    re.findall(r"printf '%s\\n' ([^>]*world)", text):
                seeds.update(listed.split())
        reachable, pending = set(seeds), list(seeds)
        while pending:
            for dependency in edges.get(pending.pop(), ()):
                if dependency not in reachable:
                    reachable.add(dependency)
                    pending.append(dependency)
        for name in sorted(publisher.ALLOWED):
            if name in edges and publisher.required_in_iso(name):
                self.assertIn(name, reachable, f"{name} is published but never installed")
        self.assertTrue({"uflinux", "uflinux-desktop-meta", "hylki"}.isdisjoint(reachable))
        self.assertIn("hylki", edges["uflinux-desktop-meta"])
        self.assertIn("uflinux-desktop-base", edges["uflinux-desktop-meta"])
        for name in DESKTOP_PACKAGES:
            self.assertNotIn(name, builder.ISO_EXCLUDED_PACKAGES)
            self.assertIn(name, reachable, f"The VM expects {name} but the live profile does not install it")

    def test_retired_installer_packages_never_enter_a_new_snapshot(self):
        info = {"pkgname": "uflinux-installer", "pkgver": "0.3.0-r49"}
        self.assertFalse(publisher.allowed_archive(info, "uflinux-installer-0.3.0-r49.apk"))

    def test_regreet_only_allowed_for_known_rollback_snapshots(self):
        info = {"pkgname": "uflinux-regreet", "pkgver": "0.2.0-r3"}
        name = "uflinux-regreet-0.2.0-r3.apk"
        self.assertFalse(publisher.allowed_archive(info, name))
        for version in ("0.3.2", "0.3.3"):
            self.assertTrue(publisher.allowed_archive(info, name, retained_version=version))
        self.assertFalse(publisher.allowed_archive(info, name, retained_version="0.3.4"))
        self.assertFalse(publisher.allowed_archive(dict(info, pkgver="0.2.0-r4"), name, retained_version="0.3.3"))

    def test_retention_keeps_current_and_two_previous_generations(self):
        packages = {arch: ["uflinux-0.1.0-r0.apk"] for arch in publisher.ARCHES}
        history = [{"version": version, "packages": dict(packages, x86=[], armv7=[])}
                   for version in ("0.3.0", "0.2.0", "0.1.0")]
        releases = publisher.selection({"version": "0.4.0", "packages": packages}, history)
        self.assertEqual([r["version"] for r in releases], ["0.4.0", "0.3.0", "0.2.0"])
        self.assertTrue(all(r["packages"] == packages for r in releases))

    def test_retired_package_is_not_republished_from_rollback_history(self):
        packages = {arch: ["uflinux-0.1.0-r0.apk"] for arch in publisher.ARCHES}
        previous = {arch: names + ["uflinux-ananicy-1.2.0-r1.apk"] for arch, names in packages.items()}
        history = [{"version": "0.3.0", "packages": previous, "ananicy_sources": {}}]
        _, retained = publisher.selection({"version": "0.4.0", "packages": packages}, history)
        self.assertEqual(retained, {"version": "0.3.0", "packages": packages})
        self.assertNotIn("uflinux-ananicy", builder.PACKAGE_NAMES)

    def test_rerun_does_not_duplicate_generation(self):
        packages = {arch: [] for arch in publisher.ARCHES}
        releases = publisher.selection({"version": "0.4.0", "packages": packages},
                                       [{"version": "0.4.0", "packages": packages},
                                        {"version": "0.3.0", "packages": packages}])
        self.assertEqual([r["version"] for r in releases], ["0.4.0", "0.3.0"])

    def test_snapshot_symlinks_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = Path(tmp) / "snapshot.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                entry = tarfile.TarInfo("x86_64/escape")
                entry.type = tarfile.SYMTYPE
                entry.linkname = "/etc"
                tar.addfile(entry)
            with self.assertRaisesRegex(ValueError, "regular files"):
                publisher.safe_extract(archive, Path(tmp) / "extract")

    def test_snapshot_path_traversal_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            archive = Path(tmp) / "snapshot.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                entry = tarfile.TarInfo("../../escape")
                tar.addfile(entry, io.BytesIO())
            with self.assertRaises(tarfile.FilterError):
                publisher.safe_extract(archive, Path(tmp) / "extract")

    def test_publication_requires_boot_records_for_exactly_the_tested_images(self):
        ci_spec = importlib.util.spec_from_file_location(
            "ci_matrix", Path(builder.PROJECT) / "scripts/ci-matrix.py")
        ci = importlib.util.module_from_spec(ci_spec)
        ci_spec.loader.exec_module(ci)
        expected = {}
        for event, ref, full in (("push", "refs/tags/v0.1.0", False),
                                 ("workflow_dispatch", "refs/heads/main", True)):
            for job in ci.configuration(event, ref, full)["vm"]["include"]:
                expected.setdefault(job["arch"], set()).add(job["mode"])
        # A boot-tested image must be gated, and an untested one must not block
        # publication on a record that CI never produces.
        self.assertEqual(publisher.BOOT_MODES,
                         {arch: tuple(sorted(modes)) for arch, modes in expected.items()})
        for arch in builder.ARCHES:
            self.assertEqual(set(publisher.boot_modes(arch)), expected.get(arch, set()), arch)


class DesktopDependencyTests(unittest.TestCase):
    def setUp(self):
        text = (Path(builder.PROJECT) / "aports/uflinux/APKBUILD").read_text()
        block = text.split("desktop() {", 1)[1].split("\n}", 1)[0]
        tokens = " ".join(re.findall(r'depends="([^"]*)"', block)).split()
        self.depends = [token.split("=", 1)[0] for token in tokens]
        self.pinned = tokens

    def test_desktop_ships_connectivity_stacks(self):
        # The settings daemon talks to ConnMan VPN, BlueZ and iwd, so the
        # desktop package must carry their daemons and OpenRC scripts.
        for package in ("connman-vpn", "connman-vpn-openrc", "bluez", "bluez-openrc",
                        "iwd", "iwd-openrc", "wireguard-tools"):
            self.assertIn(package, self.depends, f"desktop depends is missing {package}")

    def test_desktop_pins_connman_with_vpnd(self):
        # The VPN subpackage needs the UFLinux WireGuard-enabled recipe, so the
        # pin names the recipe's own revision rather than Alpine's.
        recipe = (Path(builder.PROJECT) / "aports/connman/APKBUILD").read_text()
        revision = "-r" + re.search(r"^pkgrel=([0-9]+)$", recipe, re.M).group(1)
        version = re.search(r"^pkgver=([0-9.]+)$", recipe, re.M).group(1)
        for package in ("connman", "connman-vpn"):
            self.assertIn(f"{package}={version}{revision}", self.pinned)

    def test_live_iso_profile_keeps_the_release_asset_within_its_limit(self):
        profile = (Path(builder.PROJECT) / "profiles/mkimg.uflinux.sh").read_text()
        iso_function = profile.split("create_image_iso() {", 1)[1].split("\n}", 1)[0]
        self.assertIn("grub-mkrescue", iso_function)
        self.assertNotIn("mcopy", iso_function)
        self.assertIn('rm -f "$DESTDIR"/boot/System.map-* "$DESTDIR"/boot/config-*', iso_function)

    def test_firmware_list_keeps_the_release_asset_off_the_metapackage(self):
        # Alpine's linux-firmware metapackage pins every vendor, including the
        # 163 MiB Snapdragon-only linux-firmware-qcom, so the ISO and the device
        # images list subpackages from config/firmware-packages.txt instead. The
        # profile and the overlay must read that one file, and the Qualcomm SoC
        # blobs may only come back through the Dragon Q6A device config.
        listing = Path(builder.PROJECT / "config/firmware-packages.txt").read_text()
        self.assertEqual(builder.firmware_packages(), list(builder.FIRMWARE_PACKAGES))
        self.assertIn("linux-firmware-qcom", builder.DEVICES["qcs6490"]["packages"])
        for name in builder.FIRMWARE_PACKAGES:
            self.assertTrue(name.startswith("linux-firmware-"), name)
        self.assertNotIn("linux-firmware-qcom", builder.FIRMWARE_PACKAGES)
        # Qualcomm M.2 Wi-Fi and Bluetooth live outside the qcom subpackage.
        for name in ("linux-firmware-ath10k", "linux-firmware-ath11k", "linux-firmware-ath12k",
                     "linux-firmware-qca", "linux-firmware-ar3k"):
            self.assertIn(name, builder.FIRMWARE_PACKAGES, f"{name} would lose its firmware")
        # NVIDIA's licence keeps the video images the in-kernel nouveau driver asks for
        # out of Alpine's collection, so the list carries this project's own package for
        # them; a GeForce 8 through GeForce 700 card in a live session decodes nothing
        # without it.
        self.assertIn("linux-firmware-nouveau", builder.FIRMWARE_PACKAGES)
        for profile in ("profiles/mkimg.uflinux.sh", "profiles/genapkovl-uflinux.sh"):
            text = (Path(builder.PROJECT) / profile).read_text()
            self.assertIn("grep -v '^#' /project/config/firmware-packages.txt", text,
                          f"{profile} does not use the shared firmware list")
            self.assertNotIn(" linux-firmware ", text + " ",
                             f"{profile} still asks for the firmware metapackage")
        for line in listing.splitlines():
            if not line or line.startswith("#"):
                continue
            self.assertIn(line, builder.FIRMWARE_PACKAGES)

    def test_iso_profile_installs_the_shared_browser_set(self):
        # The image's browser is the UFLinux web browser, which the apps
        # repository indexes for every target architecture, so the live image
        # names one package and lets the browser's own dependencies bring the ad
        # blocker, the codec filter and the language packs. The live image and the
        # device images share scripts/builder.py's browser set. The ISO profile
        # bundles it and the boot overlay asks apk to install it.
        profile = (Path(builder.PROJECT) / "profiles/mkimg.uflinux.sh").read_text()
        overlay = (Path(builder.PROJECT) / "profiles/genapkovl-uflinux.sh").read_text()
        overlay = overlay.replace("/project/config/firmware-packages.txt",
                                  shlex.quote(str(builder.PROJECT / "config/firmware-packages.txt")))
        browsers = {name
                    for line in re.findall(r'apks="\$apks ([^"]+)"', profile)
                    for name in line.split()
                    if name.startswith(("firefox", "uflinux-webbrowser"))
                    or name == "ublock-origin"}
        with tempfile.TemporaryDirectory() as temp:
            for arch in builder.ARCHES:
                with self.subTest(arch=arch):
                    expected = set(builder.browser_packages(arch))
                    self.assertEqual(browsers, expected)
                    subprocess.run(["sh", "-c", overlay, "genapkovl-uflinux.sh", "uflinux"],
                                   cwd=temp, check=True, env={**os.environ, "ARCH": arch,
                                       "UFLINUX_REPOSITORY_URL": builder.LOCK["apps"]["url"],
                                       "SOURCE_DATE_EPOCH": "0"})
                    with tarfile.open(Path(temp) / "uflinux.apkovl.tar.gz") as archive:
                        world = archive.extractfile("etc/apk/world").read().decode().splitlines()
                    self.assertGreaterEqual(set(world), expected)


if __name__ == "__main__":
    unittest.main()
