"""Ownership rules must work while the live feed still predates new apps."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "repository"))
import feed


class FirmwareOwnershipTests(unittest.TestCase):
    def test_nouveau_is_an_optional_app_origin(self):
        name = "linux-firmware-nouveau"
        self.assertNotIn(name, feed.APPS)
        self.assertEqual(feed.owner({"name": name}), "apps")
        self.assertEqual(feed.owner({"name": name, "origin": name}), "apps")
        self.assertEqual(feed.owner({"name": "linux-firmware-other"}), "uflinux")
        self.assertEqual(feed.owner({"name": "linux-uflinux-x86_64"}), "kernel")

    def test_nvdriver_stack_belongs_to_the_kernel_feed(self):
        stack = [{"name": name, "arch": "x86_64", "version": "0.4.0-r7"}
                 for name in sorted(feed.NVDRIVER_STACK | feed.NVDRIVER_KERNEL)]
        for item in stack:
            self.assertEqual(feed.owner(item), "kernel")
        self.assertEqual(feed.nvdriver_packages("x86_64", stack), feed.NVDRIVER_STACK | feed.NVDRIVER_KERNEL)
        with self.assertRaisesRegex(ValueError, "incomplete NVDRIVER"):
            feed.nvdriver_packages("x86_64", stack[:-1])
        with self.assertRaisesRegex(ValueError, "wrong NVDRIVER architecture"):
            feed.nvdriver_packages("aarch64", stack)


class BridgeOwnershipTests(unittest.TestCase):
    def setUp(self):
        self.items = {arch: [dict(name="uflinux-bridge" + suffix, origin="uflinux-bridge",
                                  version="0.1.0-r0", arch=arch)
                             for suffix in ["", "-advisor", "-youki", *["-" + b for b in backends]]]
                      for arch, backends in feed.BRIDGE_BACKENDS.items()}

    def test_legacy_and_full_release(self):
        self.assertNotIn("uflinux-bridge", feed.APPS)
        feed.validate_bridge({})
        feed.validate_bridge(self.items)
        for entries in self.items.values():
            for item in entries:
                self.assertEqual(feed.owner(item), "apps")
                self.assertEqual(feed.owner(item, True), "apps")

    def test_default_advisor_and_optional_runtime(self):
        distro = Path(__file__).resolve().parents[1] / "aports/uflinux"
        desktop = (distro / "APKBUILD").read_text().split("\ndesktop() {", 1)[1].split("\n}", 1)[0]
        self.assertIn("uflinux-bridge-advisor>=", desktop)
        self.assertNotRegex(desktop, r"\buflinux-bridge(?:[ >=]|$)")
        associations = (distro / "uflinux-mimeapps.list").read_text()
        for mime in ["x-msi", "vnd.microsoft.portable-executable", "x-ms-dos-executable", "x-msdownload"]:
            self.assertIn(f"application/{mime}=org.uflinux.Bridge.Advisor.desktop;", associations)
        for entries in self.items.values():
            self.assertIn("uflinux-bridge-advisor", {item["name"] for item in entries})

    def test_no_partial_update(self):
        for arch in feed.ARCHES:
            removed = self.items[arch].pop()
            with self.assertRaisesRegex(ValueError, "Bridge package set"):
                feed.validate_bridge(self.items)
            self.items[arch].append(removed)

    def test_reject_cross_arch_and_mixed_versions(self):
        item = self.items["aarch64"][-1]
        item["arch"] = "noarch"
        with self.assertRaises(ValueError):
            feed.validate_bridge(self.items)
        item["arch"] = "aarch64"
        item["version"] = "0.2.0-r0"
        with self.assertRaisesRegex(ValueError, "version mismatch"):
            feed.validate_bridge(self.items)
