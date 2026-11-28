"""Check the release package conversion without fetching external assets."""
from pathlib import Path
import json
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import kernel_packages
from kernel_packages import CONFIG, deflate_package, describe


DRIVER_DIGEST = "sha256:" + "2" * 64
DRIVER_VERSION = "580.105.08-r1"


def release_document(tag="kernels-fixture", digest="sha256:" + "0" * 64, skip=(), blind=(),
                     no_modules=(), no_driver=()):
    """A release document shaped like the GitHub API answer for our targets."""
    assets = []
    for targets in CONFIG["targets"].values():
        for target in targets:
            if target in skip:
                continue
            for name in (f"linux-uflinux-{target}-1.0-r1.apk",
                         f"linux-uflinux-{target}-modules-1.0-r1.apk"):
                if target in no_modules and name.endswith("-modules-1.0-r1.apk"):
                    continue
                assets.append({"name": name, "digest": "" if target in blind else digest})
            driver = CONFIG.get("driver", {}).get(target)
            # A driver is versioned by the driver, not by the kernel, and it is
            # the part of a flavour that can fail on its own.
            if driver and target not in no_driver:
                assets.append({"name": driver + DRIVER_VERSION + ".apk",
                               "digest": "" if target in blind else DRIVER_DIGEST})
    # GitHub serves the assets sorted by name, but a release that did not would
    # still have to resolve to the same packages.
    return {"tag_name": tag, "assets": list(reversed(assets))}


class KernelResolutionTests(unittest.TestCase):
    def test_every_required_target_comes_from_the_release(self):
        index = describe(release_document())
        self.assertEqual(index["tag"], "kernels-fixture")
        self.assertEqual(index["base"],
                         "https://github.com/UFlinux-project/kernel/releases/download/kernels-fixture")
        self.assertEqual(index["key"], CONFIG["key"])
        self.assertEqual({arch: sorted(targets) for arch, targets in index["packages"].items()},
                         {arch: sorted(targets) for arch, targets in CONFIG["targets"].items()})
        for targets in index["packages"].values():
            for target, item in targets.items():
                self.assertEqual(item["name"], f"linux-uflinux-{target}-1.0-r1.apk")
                self.assertEqual(item["sha256"], "0" * 64)
                self.assertEqual(item["modules"]["name"],
                                 f"linux-uflinux-{target}-modules-1.0-r1.apk")
                self.assertEqual(item["modules"]["sha256"], "0" * 64)
                driver = CONFIG.get("driver", {}).get(target)
                self.assertEqual(sorted(item), sorted(["name", "sha256", "modules"]
                                                      + (["nvidia"] if driver else [])))
                if driver:
                    self.assertEqual(item["nvidia"]["name"], driver + DRIVER_VERSION + ".apk")
                    self.assertEqual(item["nvidia"]["sha256"], "2" * 64)

    def test_a_driver_package_is_not_mistaken_for_its_own_kernel(self):
        # The driver of a flavour is named after that flavour, so its asset also
        # starts with the kernel's prefix and is only told apart by the version.
        index = describe(release_document())
        item = index["packages"]["x86_64"]["nvidia"]
        self.assertEqual(item["name"], "linux-uflinux-nvidia-1.0-r1.apk")
        self.assertEqual(item["modules"]["name"], "linux-uflinux-nvidia-modules-1.0-r1.apk")
        self.assertEqual(item["nvidia"]["name"],
                         "linux-uflinux-nvidia-nvidia-open-" + DRIVER_VERSION + ".apk")

    def test_a_release_whose_driver_build_failed_still_resolves(self):
        index = describe(release_document(no_driver=("nvidia",)))
        item = index["packages"]["x86_64"]["nvidia"]
        self.assertEqual(sorted(item), ["modules", "name", "sha256"])
        self.assertEqual({arch: sorted(targets) for arch, targets in index["packages"].items()},
                         {arch: sorted(targets) for arch, targets in CONFIG["targets"].items()})

    def test_a_release_without_a_required_target_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "no aarch64/rpi package"):
            describe(release_document(skip=("rpi",)))

    def test_a_release_without_the_modules_package_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "no aarch64/rpi modules package"):
            describe(release_document(no_modules=("rpi",)))

    def test_a_release_without_a_digest_is_refused(self):
        with self.assertRaisesRegex(RuntimeError, "no checksum for linux-uflinux-rpi"):
            describe(release_document(blind=("rpi",)))


@unittest.skipUnless(shutil.which("zstd"), "zstd is required")
class KernelStagingTests(unittest.TestCase):
    """Every package a flavour publishes lands in the same repository index."""

    class Fake:
        def __init__(self, root):
            self.root = root
            self.cache = root / "cache"
            self.commands = []
            (self.root / "repo").mkdir(parents=True)

        def put(self, name, content, mode=0o644):
            path = self.root / name.lstrip("/")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)

        def chroot(self, *command, **kwargs):
            self.commands.append(command)

    def setUp(self):
        index = json.loads((Path(__file__).resolve().parent / "fixtures" /
                            "kernel-index.json").read_text())
        patcher = unittest.mock.patch.object(kernel_packages, "kernels", return_value=index)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.downloaded = []

        def download(url, expected, algorithm, path):
            self.downloaded.append(Path(path).name)
            payload = b"\x00" * 32 + b"\x06nobody\x00" + b"\x00" * 32
            contents = b"ADB.pckg" + struct.pack("<II", len(payload) + 8, 0) + payload
            Path(path).parent.mkdir(parents=True, exist_ok=True)
            Path(path).write_bytes(b"ADBc\x02\x09" + subprocess.run(
                ["zstd", "-q", "-c"], input=contents, capture_output=True, check=True).stdout)

        fetcher = unittest.mock.patch("builder.download_pinned", side_effect=download)
        fetcher.start()
        self.addCleanup(fetcher.stop)
        self.builder = self.Fake(Path(self.enterContext(tempfile.TemporaryDirectory())))

    def stage(self, targets=None):
        kernel_packages.stage_kernels(self.builder, "x86_64", self.builder.root / "repo", targets)
        return sorted(path.name for path in (self.builder.root / "repo").iterdir())

    def test_a_flavour_with_a_driver_stages_three_packages(self):
        self.assertEqual(self.stage(targets={"nvidia"}), [
            "linux-uflinux-nvidia-7.3.6-r14.apk",
            "linux-uflinux-nvidia-modules-7.3.6-r14.apk",
            "linux-uflinux-nvidia-nvidia-open-580.105.08-r14.apk"])

    def test_a_flavour_without_a_driver_stages_two_packages(self):
        self.assertEqual(self.stage(targets={"x86_64"}), [
            "linux-uflinux-x86_64-7.3.6-r14.apk",
            "linux-uflinux-x86_64-modules-7.3.6-r14.apk"])

    def test_the_whole_architecture_is_staged_into_one_index(self):
        staged = self.stage()
        self.assertEqual(len(staged), 7)
        self.assertEqual(sorted(self.downloaded), staged)
        index = ["/repo/" + name for name in self.downloaded]
        self.assertIn(("apk", "mkndx", "--sign-key", "/var/lib/uflinux/keys/uflinux.ec",
                       "--output", "/repo/Packages.adb", *index), self.builder.commands)
        self.assertIn(("apk", "verify", *index), self.builder.commands)


@unittest.skipUnless(shutil.which("zstd"), "zstd is required")
class KernelCompressionTests(unittest.TestCase):
    """The conversion keeps the signed stream and repairs the package owner."""

    @staticmethod
    def package(payload):
        """A minimal zstd wrapped APK whose descriptor block holds *payload*."""
        descriptor = struct.pack("<II", len(payload) + 8, 0) + payload
        contents = b"ADB.pckg" + descriptor + bytes(range(256)) * 1024
        compressed = subprocess.run(["zstd", "-q", "-c"], input=contents,
                                    capture_output=True, check=True).stdout
        return b"ADBc\x02\x09" + compressed, contents

    def convert(self, apk):
        with tempfile.TemporaryDirectory() as directory:
            original = Path(directory) / "original.apk"
            converted = Path(directory) / "converted.apk"
            original.write_bytes(apk)
            deflate_package(original, converted)
            return converted.read_bytes()

    def test_the_signed_adb_stream_is_rewrapped_as_deflate(self):
        apk, contents = self.package(b"\x00" * 32 + b"\x06nobody\x00" + b"\x00" * 32)
        result = self.convert(apk)
        self.assertEqual(result[:4], b"ADBd")
        self.assertEqual(zlib.decompress(result[4:], wbits=-15),
                         contents.replace(b"\x06nobody\x00", b"\x04root\x00\x00\x00"))

    def test_the_package_owner_becomes_root_without_changing_the_length(self):
        apk, contents = self.package(b"\x00" * 32 + b"\x06nobody\x00" + b"\x00" * 32)
        result = self.convert(apk)
        payload = zlib.decompress(result[4:], wbits=-15)
        self.assertEqual(len(payload), len(contents))
        self.assertNotIn(b"\x06nobody\x00", payload)
        self.assertIn(b"\x04root\x00\x00\x00", payload)
        # Only the owner name differs, so the rest of the signed stream stands.
        offset = contents.index(b"\x06nobody\x00")
        self.assertEqual(payload[:offset], contents[:offset])
        self.assertEqual(payload[offset + 8:], contents[offset + 8:])

    def test_a_descriptor_without_the_release_owner_is_refused(self):
        apk, _ = self.package(b"\x00" * 64)
        with self.assertRaisesRegex(ValueError, "Unexpected kernel APK ownership"):
            self.convert(apk)

    def test_a_package_without_an_adb_descriptor_is_refused(self):
        apk, _ = self.package(b"\x00" * 64)
        broken = b"ADBc\x02\x09" + subprocess.run(
            ["zstd", "-q", "-c"], input=b"not-an-apk" + b"\x00" * 64,
            capture_output=True, check=True).stdout
        with self.assertRaisesRegex(ValueError, "Unexpected kernel APK descriptor"):
            self.convert(broken)
        self.assertEqual(apk[:6], b"ADBc\x02\x09")

