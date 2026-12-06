import importlib.machinery
import importlib.util
import json
from pathlib import Path
import stat
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import builder

PACKAGE = Path(__file__).resolve().parents[1] / "aports/uflinux/uflinux-install"
loader = importlib.machinery.SourceFileLoader("uflinux_installer", str(PACKAGE))
spec = importlib.util.spec_from_loader(loader.name, loader)
installer = importlib.util.module_from_spec(spec)
loader.exec_module(installer)


class MountTests(unittest.TestCase):
    def test_wrong_filesystem_rejected(self):
        result = {"filesystems": [{"target": "/mnt", "source": "/dev/vda3", "fstype": "ext4", "options": "rw", "uuid": "123"}]}
        with patch.object(installer, "output", return_value=json.dumps(result)):
            with self.assertRaisesRegex(installer.InstallError, "xfs"):
                installer.mounted(Path("/mnt"), "xfs")

    def test_readonly_root_rejected(self):
        result = {"filesystems": [{"target": "/mnt", "source": "/dev/vda3", "fstype": "xfs", "options": "ro", "uuid": "123"}]}
        with patch.object(installer, "output", return_value=json.dumps(result)):
            with self.assertRaisesRegex(installer.InstallError, "writable"):
                installer.mounted(Path("/mnt"), "xfs")

    def test_parent_mount_is_not_accepted(self):
        result = {"filesystems": [{"target": "/", "source": "/dev/vda3", "fstype": "xfs", "options": "rw", "uuid": "123"}]}
        with patch.object(installer, "output", return_value=json.dumps(result)):
            with self.assertRaises(installer.InstallError):
                installer.mounted(Path("/mnt"), "xfs")


class InstallerTests(unittest.TestCase):
    def args(self, target, **overrides):
        return SimpleNamespace(**dict(dict(target=str(target), user="alice", hostname="uflinux", arch="x86_64",
                                          boot_mode="bios", boot_disk=None, dry_run=True), **overrides))

    def test_early_graphics_selects_only_active_gpu_modules(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target, drm = root / 'target', root / 'drm'
            gpu = target / 'lib/modules/6-lts/kernel/drivers/gpu/drm'
            for name in ('virtio/virtio_gpu.ko.gz', 'amd/amdgpu.ko.gz'):
                path = gpu / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
            driver_module = root / 'sys/module/virtio_gpu'
            driver_module.mkdir(parents=True)
            driver = drm / 'card0/device/driver'
            driver.mkdir(parents=True)
            (driver / 'module').symlink_to(driver_module)
            (drm / 'card0-HDMI-A-1').mkdir()
            installer.configure_early_graphics(target, '6-lts', drm)
            feature = target / 'etc/mkinitfs/features.d/uflinux-graphics.modules'
            self.assertEqual(feature.read_text(), 'kernel/drivers/gpu/drm/virtio/virtio_gpu.ko*\n')
            (driver / 'module').unlink()
            installer.configure_early_graphics(target, '6-lts', drm)
            self.assertEqual(feature.read_text(), '')

    def test_live_root_rejected_before_commands(self):
        with patch.object(installer.os, "geteuid", return_value=0), patch.object(installer, "run") as run:
            with self.assertRaises(installer.InstallError):
                installer.preflight(self.args("/"))
            run.assert_not_called()

    def test_reserved_user_rejected(self):
        with patch.object(installer.os, "geteuid", return_value=0):
            with self.assertRaises(installer.InstallError):
                installer.preflight(self.args("/mnt", user="live"))

    def test_non_root_rejected(self):
        with patch.object(installer.os, "geteuid", return_value=1000):
            with self.assertRaises(installer.InstallError):
                installer.preflight(self.args("/mnt"))

    def test_nonempty_root_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "important.txt").write_text("must survive")
            with patch.object(installer.os, "geteuid", return_value=0), patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vda2"}]), patch.object(installer, "output", return_value="x86_64"):
                with self.assertRaisesRegex(installer.InstallError, "empty"):
                    installer.preflight(self.args(tmp))
            self.assertEqual((Path(tmp) / "important.txt").read_text(), "must survive")

    def test_bios_requires_explicit_disk(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(installer.os, "geteuid", return_value=0), \
             patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vda2"}]), \
             patch.object(installer, "output", return_value="x86_64"):
            with self.assertRaisesRegex(installer.InstallError, "--boot-disk"):
                installer.preflight(self.args(tmp))

    def test_arm_native_rejected(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(installer.os, "geteuid", return_value=0), \
             patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vda2"}]), \
             patch.object(installer, "output", return_value="aarch64"):
            with self.assertRaisesRegex(installer.InstallError, "UEFI"):
                installer.preflight(self.args(tmp, boot_mode="native"))

    def test_dry_run_never_installs_or_prompts(self):
        with patch.object(installer, "preflight", return_value={"target": "/mnt"}), \
             patch.object(installer, "install") as install, patch("builtins.input") as prompt:
            self.assertEqual(installer.main(["--target", "/mnt", "--user", "alice", "--dry-run"]), 0)
            install.assert_not_called()
            prompt.assert_not_called()

    def test_clean_overlay_excludes_live_credentials(self):
        live_world = "alpine-base\nuflinux\nuflinux-live\nlinux-firmware-ath11k\nlinux-firmware-i915\n"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            original_read = Path.read_text
            def read(path, *args, **kwargs):
                if str(path) == "/usr/share/uflinux/repositories":
                    return "https://example.org/apk\n"
                if str(path) == "/etc/apk/world":
                    return live_world
                return original_read(path, *args, **kwargs)
            with patch.object(Path, "read_text", read), patch.object(Path, "glob", return_value=[]):
                installer.make_overlay(root, self.args("/mnt"))
            self.assertEqual((root / "etc/shadow").read_text(), "root:!:19000:0:99999:7:::\n")
            world = (root / "etc/apk/world").read_text().splitlines()
            self.assertNotIn("live", world)
            self.assertIn("linux-firmware-ath11k", world)
            self.assertIn("linux-firmware-i915", world)
            self.assertFalse((root / "etc/runlevels/default/uflinux-live").exists())
            self.assertEqual((root / "etc/runlevels/default/greetd").readlink(), Path("/etc/init.d/greetd"))

    def test_overlay_falls_back_to_the_firmware_metapackage(self):
        # The installer can run outside a live image, where there is no live
        # world to copy; the installed system must still get firmware.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            original_read = Path.read_text
            def read(path, *args, **kwargs):
                if str(path) == "/etc/apk/world":
                    raise FileNotFoundError(path)
                if str(path) == "/usr/share/uflinux/repositories":
                    return "https://example.org/apk\n"
                return original_read(path, *args, **kwargs)
            with patch.object(Path, "read_text", read), patch.object(Path, "glob", return_value=[]):
                installer.make_overlay(root, self.args("/mnt"))
            world = (root / "etc/apk/world").read_text().splitlines()
            self.assertIn("linux-firmware", world)

    def test_overlay_world_names_a_browser_the_architecture_has(self):
        # The installed system keeps the stand-in browser the live image carried:
        # Alpine's firefox-esr is the one browser every target architecture has,
        # so an installed system of any architecture resolves its world file, and
        # the ublock-origin xpi that only /usr/lib/firefox loads stays out of it.
        def world_for(arch):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with patch.object(Path, "glob", return_value=[]), \
                     patch.object(installer, "firmware_world", return_value="linux-firmware\n"):
                    installer.make_overlay(root, self.args("/mnt", arch=arch),
                                           "https://example.org/apk\n")
                return (root / "etc/apk/world").read_text().splitlines()

        riscv = world_for("riscv64")
        self.assertIn("firefox-esr", riscv)
        self.assertNotIn("firefox", riscv)
        self.assertNotIn("ublock-origin", riscv)
        arm = world_for("aarch64")
        self.assertIn("firefox-esr", arm)
        self.assertNotIn("firefox", arm)
        self.assertNotIn("ublock-origin", arm)

    def test_world_carries_the_decompressor_for_the_kernel_container(self):
        # The release kernel reaches the installed system as a Zstandard
        # container on every architecture but x86_64, and the hook that writes
        # the loader's copy of it runs again at every later kernel update, so the
        # tool has to be a package of the installed system rather than something
        # only the live image happens to hold.
        def world_for(arch):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with patch.object(Path, "glob", return_value=[]), \
                     patch.object(installer, "firmware_world", return_value="linux-firmware\n"):
                    installer.make_overlay(root, self.args("/mnt", arch=arch),
                                           "https://example.org/apk\n")
                    return (root / "etc/apk/world").read_text().splitlines()

        self.assertIn("zstd", world_for("aarch64"))
        self.assertIn("zstd", world_for("ppc64le"))
        self.assertNotIn("zstd", world_for("x86_64"))

    def test_gpt_bios_validates_a_dedicated_partition(self):
        part = {"type": installer.BIOS_BOOT_GUID, "size": 2048}
        table = {"label": "gpt", "sectorsize": 512, "partitions": [part]}
        installer.validate_bios_disk(table)
        part["size"] = 2047
        with self.assertRaisesRegex(installer.InstallError, "BIOS boot partition"):
            installer.validate_bios_disk(table)

    def test_mbr_bios_validates_the_embedding_gap(self):
        part = {"start": 2048}
        table = {"label": "dos", "partitions": [part]}
        installer.validate_bios_disk(table)
        part["start"] = 63
        with self.assertRaisesRegex(installer.InstallError, "first partition"):
            installer.validate_bios_disk(table)

    def test_efi_partition_must_have_system_partition_type(self):
        part = {"path": "/dev/vda1", "type": "part", "partn": 1, "pkname": "/dev/vda",
                "parttype": "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"}
        with patch.object(installer, "output", return_value=json.dumps({"blockdevices": [part]})):
            self.assertEqual(installer.efi_partition("/dev/vda1"), {"disk": "/dev/vda", "partition": 1})
        part["parttype"] = "0fc63daf-8483-4772-8e79-3d69d8477de4"
        with patch.object(installer, "output", return_value=json.dumps({"blockdevices": [part]})):
            with self.assertRaisesRegex(installer.InstallError, "EFI partition type"):
                installer.efi_partition("/dev/vda1")

    def test_uefi_overlay_installs_grub(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(Path, "glob", return_value=[]):
            root = Path(tmp)
            installer.make_overlay(root, self.args("/mnt"), "https://example.org/apk\n", uefi=True)
            self.assertIn("grub-efi\n", (root / "etc/apk/world").read_text())

    def test_repositories_restored_after_failed_install(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "repositories"
            path.write_text("https://original.example/apk\n")
            with self.assertRaises(RuntimeError):
                with installer.temporary_repositories(path, "/media/cdrom/apks\n"):
                    self.assertEqual(path.read_text(), "/media/cdrom/apks\n")
                    raise RuntimeError("simulated install failure")
            self.assertEqual(path.read_text(), "https://original.example/apk\n")


class TargetBootPolicyTests(unittest.TestCase):
    """The policy an installed machine is left with, which the generator reads.

    The installer reads the target's own record before its packages land, so
    these tests hand the functions what that read returned rather than a
    directory: by the time the boot loader is written the target has a policy
    file whether or not anybody ever chose anything, because the settings
    package ships one.
    """

    SHIPPED = Path(__file__).resolve().parents[1] / "settings/data/uflinux-boot.conf"

    def recorded(self, target, text):
        installer.write(target, "etc/uflinux/boot.conf", text)
        return installer.policy_file(target / "etc/uflinux/boot.conf")

    def test_a_recorded_choice_survives_a_reinstall(self):
        # What the machine itself recorded wins, so a machine told to show its
        # entries keeps doing so across a reinstall, and one that enabled the
        # workarounds does not silently lose them.
        with tempfile.TemporaryDirectory() as tmp:
            records = self.recorded(Path(tmp), "# comment\nmitigations=auto\nboot_menu=menu\n")
            self.assertEqual(installer.boot_mitigations(records), "auto")
            self.assertEqual(installer.boot_menu(records), "menu")

    def test_a_fresh_machine_hides_the_menu(self):
        # Nothing recorded is the installed default rather than the running
        # system's value, because the media always shows its menu - and the file
        # the media installs says so, which is exactly the trap: reading the
        # target after the packages land takes that for a choice.
        self.assertEqual(installer.policy_file(self.SHIPPED).get("boot_menu"), "menu")
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            self.assertEqual(installer.boot_menu(installer.policy_file(
                target / "etc/uflinux/boot.conf")), "hidden")
            self.assertEqual(installer.boot_menu(installer.policy_file(self.SHIPPED)), "menu")

    def test_the_written_policy_carries_one_record_of_each_choice(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            records = self.recorded(target, "boot_menu=menu\n")
            policy = installer.boot_policy(records)
            written = {key: value for key, _, value in
                       (line.partition("=") for line in policy.splitlines()) if key.strip()}
            self.assertEqual(written["boot_menu"], "menu")
            self.assertIn(written["mitigations"], ("off", "auto"))
            # The installer's own reader has to agree with the generator's on what
            # it wrote, or a reinstall would change the machine's behaviour.
            installer.write(target, "etc/uflinux/boot.conf", policy)
            landed = installer.policy_file(target / "etc/uflinux/boot.conf")
            self.assertEqual(installer.boot_menu(landed), "menu")
            self.assertEqual(installer.boot_mitigations(landed), written["mitigations"])
            self.assertTrue(policy.startswith("#"), "the file has to explain itself")


if __name__ == "__main__":
    unittest.main()
