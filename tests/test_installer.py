import importlib.machinery
import importlib.util
import io
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import builder

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "aports/uflinux-install/uflinux-install"
sys.path.insert(0, str(ROOT / "aports/uflinux"))
loader = importlib.machinery.SourceFileLoader("uflinux_installer", str(PACKAGE))
spec = importlib.util.spec_from_loader(loader.name, loader)
installer = importlib.util.module_from_spec(spec)
loader.exec_module(installer)
worker = ROOT / "settings/oobe/data/uflinux-oobe-apply"
loader = importlib.machinery.SourceFileLoader("uflinux_oobe", str(worker))
oobe = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
loader.exec_module(oobe)


class InstallerPackageTests(unittest.TestCase):
    def test_power_console_tracks_live_selection(self):
        for active, expected in (("tty0 hvc1", "hvc1"), ("hvc0", "hvc0"), ("tty0", "hvc0")):
            with patch.object(Path, "read_text", return_value=active):
                self.assertEqual(installer.serial_console("ppc64le"), expected)

    def test_power_console_defaults_to_hvc0_without_sysfs(self):
        with patch.object(Path, "read_text", side_effect=FileNotFoundError):
            self.assertEqual(installer.serial_console("ppc64le"), "hvc0")

    def test_installer_is_a_single_distribution_package_with_legacy_names(self):
        old = {"uflinux-installer", "uflinux-installer-ui", "uflinux-installer-backend",
               "uflinux-installer-tui"}
        self.assertEqual(builder.PACKAGE_NAMES["uflinux-install"], {"uflinux-install"})
        self.assertIn("uflinux-install", builder.CARGO_ORIGINS)
        self.assertEqual(builder.package_version("uflinux-install", "2.3.4"), "2.3.4")
        for arch in builder.ARCHES:
            self.assertIn("uflinux-install", builder.allowed_packages(arch))
            self.assertTrue(old.isdisjoint(builder.allowed_packages(arch)))
        recipe = PACKAGE.with_name("APKBUILD")
        provides, replaces, version = subprocess.check_output(
            ["sh", "-ec", '. "$1"; echo $provides; echo $replaces; echo "$pkgver-r$pkgrel"',
             "test", recipe], text=True).splitlines()
        self.assertEqual(set(provides.split()), {f"{name}={version}" for name in old})
        self.assertEqual(set(replaces.split()), old)

    def test_live_media_and_cli_catalogs(self):
        for profile in ("genapkovl-uflinux.sh", "mkimg.uflinux.sh"):
            packages = (ROOT / "profiles" / profile).read_text().split()
            self.assertIn("uflinux-install", packages)
            self.assertFalse(any(name.startswith("uflinux-installer") for name in packages))
        languages = (PACKAGE.parent / "GNOME-LINGUAS").read_text().splitlines()
        catalogs = {f"uflinux-install-{code}.po" for code in languages if code and not code.startswith("#")}
        sources = subprocess.check_output(
            ["sh", "-ec", '. "$1"; echo $source', "test", PACKAGE.with_name("APKBUILD")], text=True)
        self.assertEqual({name for name in sources.split() if name.endswith(".po")}, catalogs)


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


class NetworkTransferTests(unittest.TestCase):
    def test_profiles_keep_native_names_and_private_permissions(self):
        identifier = "a" * 64
        cert = f"var/lib/uflinux-settings/certificates/{identifier}"
        files = {
            "var/lib/connman/settings": "[global]\nTimeUpdates=manual\n[WiFi]\nEnable=true\n",
            "var/lib/connman/wifi_device_network_managed_psk/settings":
                "[wifi_device_network_managed_psk]\nAutoConnect=true\nIPv4.DHCP.LastAddress=192.0.2.1\n",
            "var/lib/connman/wifi_device_network_managed_psk/data": "statistics",
            "var/lib/connman/ethernet_device_cable/settings": "[ethernet_device_cable]\nIPv4.method=manual\n",
            "var/lib/connman/provider_host_domain/settings": "[host_domain]\nType=wireguard\nWireGuard.PrivateKey=test\n",
            "var/lib/iwd/Home.psk": "[Security]\nPassphrase=testing-123\n",
            "var/lib/iwd/Work.8021x": f"[Security]\nEAP-TLS-CACert=/{cert}/ca.pem\n"
                f"EAP-TLS-ClientCert=/{cert}/client.pem\nEAP-TLS-ClientKey=/{cert}/key.pem\n",
            "var/lib/uflinux-settings/credentials.json": json.dumps({"Work": identifier}),
            "var/lib/uflinux-settings/routes.json": json.dumps({"/net/connman/service/ethernet_device_cable": []}),
            f"{cert}/ca.pem": "certificate",
            f"{cert}/client.pem": "client certificate",
            f"{cert}/key.pem": "private key",
        }
        with tempfile.TemporaryDirectory() as directory:
            live, target = (Path(directory) / name for name in ("live", "target"))
            (target / "var/lib").mkdir(parents=True)
            for name, value in files.items():
                installer.write(live, name, value)
            profiles = installer.saved_network(live)
            installer.install_network(target, profiles)
            self.assertEqual(len(profiles), len(files) - 1)
            self.assertFalse((target / "var/lib/connman/wifi_device_network_managed_psk/data").exists())
            for path, data in profiles.items():
                self.assertEqual((target / path).read_bytes(), data)
                self.assertEqual(stat.S_IMODE((target / path).stat().st_mode), 0o600)
            self.assertIn("TimeUpdates=auto", (target / "var/lib/connman/settings").read_text())
            self.assertNotIn(b"DHCP.LastAddress", profiles[Path("var/lib/connman/wifi_device_network_managed_psk/settings")])

    def test_transfer_refuses_symlinks_and_rolls_back(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            path = Path("var/lib/iwd/Home.psk")
            installer.write(target, path, "original")
            linked = Path("var/lib/iwd/Linked.psk")
            (target / linked).symlink_to("Home.psk")
            with self.assertRaises(OSError):
                installer.saved_network(target)
            with self.assertRaises(ValueError):
                installer.install_network(target, {path: b"replacement", linked: b"other"})
            self.assertEqual((target / path).read_text(), "original")
            self.assertTrue((target / linked).is_symlink())
            self.assertEqual(sorted(p.name for p in (target / "var/lib").iterdir()), ["iwd"])

    def test_only_personal_live_installs_capture_profiles(self):
        with patch.object(installer, "saved_network", return_value={"profile": b"data"}) as saved:
            with patch.object(Path, "is_file", return_value=False):
                self.assertEqual(installer.live_network(SimpleNamespace(oem=False), None), {})
            with patch.object(Path, "is_file", return_value=True):
                self.assertEqual(installer.live_network(SimpleNamespace(oem=True), None), {})
                self.assertEqual(installer.live_network(SimpleNamespace(oem=False), None), {"profile": b"data"})
            saved.assert_called_once_with(Path("/"))


class InstallerTests(unittest.TestCase):
    def setUp(self):
        names = patch.object(installer, "RESERVED_LOGINS", ROOT / "settings/installer-core/reserved-logins")
        names.start()
        self.addCleanup(names.stop)

    def args(self, target, **overrides):
        return SimpleNamespace(**dict(dict(target=str(target), user="alice", hostname="uflinux", arch="x86_64",
                                          boot_mode="bios", boot_disk=None, dry_run=True), **overrides))

    def test_oem_cli_has_no_owner_or_software(self):
        for conflict in (["--user", "alice"], ["--hostname", "pc"],
                         ["--suite", "office-productivity"]):
            with patch("sys.stderr", io.StringIO()), self.assertRaises(SystemExit):
                installer.main(["--target", "/mnt", "--oem", *conflict])
        with patch.object(installer, "preflight", return_value={"oem": True}) as preflight, \
                patch("sys.stdout", io.StringIO()):
            self.assertEqual(installer.main(["--target", "/mnt", "--oem", "--dry-run"]), 0)
        args = preflight.call_args.args[0]
        self.assertIsNone(args.user)
        self.assertEqual(args.hostname, "uflinux")
        self.assertTrue(args.oem)

    def test_cli_email_client_is_opt_in(self):
        for selected in ([], ["email-client"]):
            extra = ["--suite", *selected] if selected else []
            with patch.object(installer, "preflight", return_value={}) as preflight, \
                    patch("sys.stdout", io.StringIO()):
                installer.main(["--target", "/mnt", "--user", "alice", "--dry-run", *extra])
                self.assertEqual(preflight.call_args.args[0].suite, selected)
        command = installer.suite_command("email-client", "x86_64")
        self.assertEqual(command[0], "apk")
        self.assertEqual(command[-2:], ["add", "hylki>=2.3.2-r1"])

    def test_cli_rejects_retired_suites(self):
        for suite in ("office", "graphics"):
            with self.subTest(suite=suite), patch("sys.stderr", io.StringIO()) as errors, \
                    patch.object(installer, "preflight") as preflight:
                with self.assertRaises(SystemExit):
                    installer.main(["--target", "/mnt", "--user", "alice", "--suite", suite])
                self.assertIn("invalid choice", errors.getvalue())
                preflight.assert_not_called()

    def test_power_graphical_boot_keeps_serial_login(self):
        for port in ("hvc0", "hvc1"):
            with self.subTest(port=port), tempfile.TemporaryDirectory() as tmp, \
                    patch.object(installer, "firmware_world", return_value=""), \
                    patch.object(installer, "serial_console", return_value=port):
                etc = Path(tmp) / "etc"
                installer.make_overlay(Path(tmp), self.args("/mnt", arch="ppc64le"), "/media/apks\n")
                tab = (etc / "inittab").read_text()
                self.assertIn("::wait:/usr/libexec/uflinux-openrc default", tab)
                self.assertIn(f"{port}::respawn:/sbin/getty -L 115200 {port} vt100", tab)
                self.assertEqual((etc / "runlevels/default/greetd").readlink(), Path("/etc/init.d/greetd"))
                self.assertFalse((etc / "runlevels/tty/greetd").is_symlink())

    def test_only_oem_targets_carry_setup(self):
        for oem in (False, True):
            with tempfile.TemporaryDirectory() as d, patch.object(installer, "firmware_world", return_value=""):
                root = Path(d)
                installer.make_overlay(root, self.args("/mnt", oem=oem), "/media/apks\n")
                world = (root / "etc/apk/world").read_text().splitlines()
                self.assertEqual("uflinux-oobe" in world, oem)
                self.assertIn("uflinux-desktop-base", world)
                self.assertTrue({"hylki", "uflinux", "uflinux-desktop-meta"}.isdisjoint(world))
                self.assertNotIn("uflinux-live", world)
                self.assertNotIn("uflinux-install", world)
                self.assertIn("root:!:", (root / "etc/shadow").read_text())

    def test_oobe_worker_has_no_installer_operations(self):
        for arg in ("--apply-mounted", "--install", "--user", "--target", "--oem"):
            with self.subTest(arg=arg), patch.object(oobe, "apply_setup") as apply:
                self.assertEqual(oobe.main([arg]), 2)
                apply.assert_not_called()
        with patch.object(oobe.os, "geteuid", return_value=1000):
            with self.assertRaisesRegex(oobe.InstallError, "Setup is not pending"):
                oobe.main([])

    def test_first_boot_can_retry_and_skip_individual_suites(self):
        request = {"suites": ["email-client", "photography-design", "htpc"]}
        state = {"installed": []}
        progress = oobe.Progress(dict(nvidia=False, suites=request["suites"]), True)
        with tempfile.TemporaryDirectory() as directory, patch("sys.stdout", io.StringIO()), \
                patch.object(progress, "retry", side_effect=[True, False]) as retry, \
                patch.object(oobe, "stream_command", side_effect=[OSError(), None, OSError(), None]), \
                patch("sys.stderr", io.StringIO()):
            path = Path(directory) / "progress"
            oobe.setup_suites(request, "x86_64", state, path, progress)
            self.assertEqual([call.args[0] for call in retry.call_args_list],
                             ["email-client", "photography-design"])
            self.assertEqual(json.loads(path.read_text()), {"installed": ["email-client", "htpc"]})

    def test_setup_restores_normal_local_and_serial_login(self):
        normal = ("tty2::respawn:/sbin/getty 38400 tty2\n"
                  "ttyAMA0::respawn:/sbin/getty -L 115200 ttyAMA0 vt100\n"
                  "::shutdown:/sbin/openrc shutdown\n")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "inittab"
            path.write_text(normal.replace("/sbin/getty", "/usr/libexec/uflinux-oobe-console"))
            path.chmod(0o644)
            for _ in range(2):
                oobe.restore_consoles(path)
                self.assertEqual(path.read_text(), normal)
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o644)

    def test_resume_skips_installed_suites_without_saving_secrets(self):
        request = {"suites": ["office-productivity", "photography-design"],
                   "account": {"password": "test-secret"}}
        state = {"installed": ["office", "office-productivity"]}
        progress = installer.Progress(dict(nvidia=False, suites=request["suites"]), True)
        with tempfile.TemporaryDirectory() as directory, patch.object(oobe, "stream_command") as stream, \
                patch.object(installer, "target_runtime") as mount, patch("sys.stdout", io.StringIO()):
            journal = Path(directory) / "progress"
            oobe.setup_suites(request, "x86_64", state, journal, progress)
            mount.assert_not_called()
            self.assertEqual(stream.call_count, 1)
            command = stream.call_args.args[0]
            self.assertEqual(command, ["apk", "--timeout", "25", "--progress", "--cache-predownload",
                                       "add", "photocraft", "lightcraft", "vectorcraft"])
            self.assertEqual(json.loads(journal.read_text()),
                             {"installed": ["office", "office-productivity", "photography-design"]})
            self.assertEqual(stat.S_IMODE(journal.stat().st_mode), 0o600)
            oobe.setup_suites(request, "x86_64", state, journal, progress)
            self.assertEqual(stream.call_count, 1)

    def test_guided_locale_defaults(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            installer.write_localization(target, {
                "locale": "en_US.UTF-8", "region": "cs_CZ.UTF-8",
                "keyboard": "cz", "keyboard_variant": "qwerty", "timezone": "Europe/Prague",
            })
            etc = target / "etc"
            self.assertEqual((etc / "uflinux-locale").read_text(), "en_US.UTF-8\n")
            self.assertEqual((etc / "uflinux-region").read_text(), "cs_CZ.UTF-8\n")
            self.assertEqual((etc / "uflinux-keyboard").read_text(),
                             "XKB_DEFAULT_LAYOUT=cz\nXKB_DEFAULT_VARIANT=qwerty\n")
            self.assertEqual((etc / "localtime").readlink(), Path("/usr/share/zoneinfo/Europe/Prague"))

    def test_guided_helper_uses_wizard_catalogs_without_overriding_manual_cli(self):
        with patch.dict(installer.os.environ, {"UFLINUX_INSTALL_LANGUAGES": "zh_HK:zh_TW",
                                               "LANG": "sr_RS.UTF-8@latin"}, clear=True):
            self.assertEqual(installer.message_codes(["--apply-mounted"]), ["zh_HK", "zh_TW"])
            self.assertEqual(installer.message_codes(["--help"]), ["sr@latin"])
        with patch.dict(installer.os.environ, {"LANGUAGE": "ca_ES.UTF-8@valencia:C:sr"}, clear=True):
            self.assertEqual(installer.message_codes([]), ["ca@valencia", "ca"])

    def test_setup_and_installer_use_separate_czech_catalogs(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "cs/LC_MESSAGES"
            directory.mkdir(parents=True)
            for name, source in [("uflinux-oobe", ROOT / "settings/po/oobe/cs.po"),
                                 ("uflinux-install", PACKAGE.with_name("uflinux-install-cs.po"))]:
                subprocess.run(["msgfmt", "-o", directory / (name + ".mo"), source], check=True)
            lookup = installer.message_catalog
            with patch.dict(installer.os.environ, UFLINUX_INSTALL_LANGUAGES="cs"), \
                    patch.dict(lookup.__globals__, Path=lambda _: Path(tmp)):
                self.assertEqual(lookup(["--apply-mounted"]).gettext("Usage:"), "Použití:")
                catalog = lookup(["--apply-setup"], "uflinux-oobe")
                self.assertEqual(catalog.gettext("Resume setup with the original user name"),
                                 "Pokračujte v nastavení s původním uživatelským jménem")

    def test_guided_errors_translate_before_substituting_values(self):
        error = installer.InstallError("Expected exactly one mount at {path}", path="/run/target")
        with patch.object(installer, "apply_mounted", side_effect=error), \
                patch.object(installer, "tr", return_value="V {path} musí být právě jeden přípojný bod") as translate, \
                patch.object(installer.sys, "stderr", new_callable=io.StringIO) as stderr:
            self.assertEqual(installer.main(["--apply-mounted"]), 1)
            translate.assert_called_once_with("Expected exactly one mount at {path}")
            self.assertEqual(stderr.getvalue(), "uflinux-install: V /run/target musí být právě jeden přípojný bod\n")

    def test_installed_fstab_leaves_only_the_root_to_fsck(self):
        # setup-disk gives every entry it wrote a pass number, and a filesystem
        # fsck cannot check aborts the boot runlevel, which is what left a PowerPC
        # installation with a splash that never handed over and no greeter.
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp)
            (target / "etc").mkdir()
            (target / "etc/fstab").write_text(
                "# /etc/fstab\n"
                "UUID=root\t/\t\txfs\trw,seclabel,attr2,inode64\t0 1\n"
                "UUID=boot\t/boot\t\text4\trw,seclabel,relatime\t0 2\n"
                "UUID=root\t/var/cache/apk\txfs\trw,seclabel,attr2,inode64\t0 2\n")
            installer.relax_installed_fstab(target)
            lines = (target / "etc/fstab").read_text().splitlines()
        self.assertEqual(lines[0], "# /etc/fstab")
        self.assertTrue([line for line in lines if line.split()[1:2] == ["/"]
                         and line.split()[5] == "1"], "the root keeps its pass number")
        boot = next(line for line in lines if line.split()[1:2] == ["/boot"])
        self.assertEqual(boot.split()[5], "0", "the boot partition is not checked at boot")
        self.assertFalse([line for line in lines if "/var/cache/apk" in line],
                         "the installer's own cache mount is not the machine's")

    def test_a_missing_fstab_is_not_an_error(self):
        # The installer runs this after setup-disk, which is what writes the file;
        # a target without one is nothing for this step to undo.
        with tempfile.TemporaryDirectory() as tmp:
            installer.relax_installed_fstab(Path(tmp))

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
            self.assertEqual((target / 'etc/uflinux/early-gpu').read_text(), 'virtio_gpu\n')
            (driver / 'module').unlink()
            installer.configure_early_graphics(target, '6-lts', drm)
            self.assertEqual(feature.read_text(), '')

    def test_unbound_display_uses_target_kernel_aliases(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            modules = root / "lib/modules/6-lts"
            gpu = modules / "kernel/drivers/gpu/drm"
            gpu.mkdir(parents=True)
            for name in ("amdgpu", "i915", "xe", "nouveau"):
                (gpu / f"{name}.ko.zst").touch()
            pci = root / "sys/bus/pci/devices"
            for vendor, kind in (("1002", "03"), ("8086", "03"), ("10DE", "04")):
                device = pci / vendor
                device.mkdir(parents=True)
                (device / "modalias").write_text(f"pci:v0000{vendor}d00001111sv00000000bc{kind}sc00i00")
            (modules / "modules.alias").write_text(
                "alias pci:v00001002d*bc03* amdgpu\n"
                "alias pci:v00008086d* i915\nalias pci:v00008086d* xe\n"
                "alias pci:v000010DEd* nouveau\n")
            installer.configure_early_graphics(root, "6-lts", root / "sys/class/drm")
            self.assertEqual((root / "etc/uflinux/early-gpu").read_text(), "amdgpu\n")

    def test_live_root_rejected_before_commands(self):
        with patch.object(installer.os, "geteuid", return_value=0), patch.object(installer, "run") as run:
            with self.assertRaises(installer.InstallError):
                installer.preflight(self.args("/"))
            run.assert_not_called()

    def test_reserved_user_rejected(self):
        with patch.object(installer.os, "geteuid", return_value=0):
            for name in ("live", "guest", "nobody", "messagebus", "saned", "games"):
                with self.subTest(name=name), patch.object(installer, "mounted") as mounted, \
                        self.assertRaises(installer.InstallError):
                    installer.preflight(self.args("/mnt", user=name))
                mounted.assert_not_called()

    def test_non_root_rejected(self):
        with patch.object(installer.os, "geteuid", return_value=1000):
            with self.assertRaises(installer.InstallError):
                installer.preflight(self.args("/mnt"))

    def test_nonempty_root_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "important.txt").write_text("must survive")
            with patch.object(installer.os, "geteuid", return_value=0), patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vg/home"}, {"source": "/dev/vda2"}]), patch.object(installer, "output", return_value="x86_64"):
                with self.assertRaisesRegex(installer.InstallError, "empty"):
                    installer.preflight(self.args(tmp))
            self.assertEqual((Path(tmp) / "important.txt").read_text(), "must survive")

    def test_bios_requires_explicit_disk(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(installer.os, "geteuid", return_value=0), \
             patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vg/home"}, {"source": "/dev/vda2"}]), \
             patch.object(installer, "output", return_value="x86_64"):
            with self.assertRaisesRegex(installer.InstallError, "--boot-disk"):
                installer.preflight(self.args(tmp))

    def test_arm_native_rejected(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(installer.os, "geteuid", return_value=0), \
             patch.object(installer, "mounted", side_effect=[{"source": "/dev/vda3"}, {"source": "/dev/vg/home"}, {"source": "/dev/vda2"}]), \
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
                installer.make_overlay(root, self.args("/mnt"), "/media/apks\n")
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
                installer.make_overlay(root, self.args("/mnt"), "/media/apks\n")
            world = (root / "etc/apk/world").read_text().splitlines()
            self.assertIn("linux-firmware", world)

    def test_overlay_world_names_a_browser_the_architecture_has(self):
        # The installed system names the browser the live image carried: the apps
        # repository indexes the UFLinux web browser for every architecture an
        # image is built for, so an installed system of any architecture resolves
        # its world file, and the ad blocker the browser depends on is not listed
        # beside it.
        def world_for(arch):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                with patch.object(Path, "glob", return_value=[]), \
                     patch.object(installer, "firmware_world", return_value="linux-firmware\n"):
                    installer.make_overlay(root, self.args("/mnt", arch=arch),
                                           "https://example.org/apk\n")
                return (root / "etc/apk/world").read_text().splitlines()

        for arch in ("riscv64", "aarch64"):
            world = world_for(arch)
            self.assertIn("uflinux-webbrowser", world)
            self.assertNotIn("firefox-esr", world)
            self.assertNotIn("ublock-origin", world)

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
        self.assertEqual(installer.kernel_flavor("ppc64le"), "uflinux-ppc64le")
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


class SoftwareTests(unittest.TestCase):
    def test_base_requires_local_repositories_even_with_remote_mirrors(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repos = root / "repositories"
            repos.write_text(f"https://example.org/main\n{root}\n")
            with self.assertRaisesRegex(installer.InstallError, "media repository"):
                installer.media_repositories("x86_64", repos)
            (root / ".boot_repository").touch()
            with self.assertRaisesRegex(installer.InstallError, "kernel repository"):
                installer.media_repositories("x86_64", repos)
            kernel = root / "kernels/x86_64/Packages.adb"
            kernel.parent.mkdir(parents=True)
            kernel.touch()
            with self.assertRaisesRegex(installer.InstallError, "index is missing"):
                installer.media_repositories("x86_64", repos)
            main = root / "x86_64/Packages.adb"
            main.parent.mkdir()
            main.touch()
            repos.write_text(f"v3 {root}\n")
            self.assertEqual(installer.media_repositories("x86_64", repos), f"{main}\n{kernel}\n")

    def test_only_allowlisted_suites_and_native_emulators(self):
        expected = {
            "photography-design": ("photocraft", "lightcraft", "vectorcraft"),
            "layout-publishing": ("designcraft", "figcraft", "pdfcraft"),
            "video-animation-audio": ("filmcraft", "anicraft", "effectcraft", "soundcraft", "loopcraft"),
            "3d-cad-fabrication": ("cadcraft", "solidcraft", "stencilcraft", "texturecraft", "materialcraft"),
            "office-productivity": ("wordcraft", "gridcraft", "deckcraft", "notecraft"),
            "email-client": ("hylki>=2.3.2-r1",),
            "htpc": ("kodi-wayland",),
            "compatibility": ("uflinux-bridge",),
        }
        for arch, emulator in [("x86_64", "x86_64"), ("aarch64", "aarch64"),
                               ("riscv64", "riscv64"), ("ppc64le", "ppc64")]:
            packages = installer.suite_packages("virtualization", arch)
            self.assertEqual([p for p in packages if p.startswith("qemu-system-")], ["qemu-system-" + emulator])
            self.assertIn("virt-manager", packages)
            self.assertCountEqual(installer.suite_packages("development", arch),
                                  ("gnome-builder", "git", "build-base"))
            for name, packages in expected.items():
                if arch != "riscv64" and name == "video-animation-audio":
                    packages += ("obs-studio",)
                if arch != "riscv64" and name == "3d-cad-fabrication":
                    packages += ("blender",)
                self.assertEqual(installer.suite_packages(name, arch), packages)
            unsupported = ["--allow-untrusted", "anything", "office", "graphics"]
            if arch != "x86_64":
                unsupported.append("gaming")
            for bad in unsupported:
                with self.assertRaises(installer.InstallError):
                    installer.suite_packages(bad, arch)

    def test_only_supported_nvidia_graphics_devices_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            pci = Path(tmp)
            denylist = ROOT / "settings/data/nvidia-noopen-pciids.txt"

            def device(slot, pci_id, vendor="0x10de", kind="0x030000"):
                path = pci / slot
                path.mkdir(exist_ok=True)
                for key, value in (("class", kind), ("vendor", vendor), ("device", pci_id)):
                    (path / key).write_text(value + "\n")

            device("integrated", "0x0001", vendor="0x8086")
            device("audio", "0x10fe", kind="0x040300")
            self.assertFalse(installer.supported_nvidia("x86_64", pci, denylist))
            device("gtx1660", "0x2184")
            device("rtx2080", "0x1e87", kind="0x030200")
            self.assertTrue(installer.supported_nvidia("x86_64", pci, denylist))
            self.assertFalse(installer.supported_nvidia("aarch64", pci, denylist))
            self.assertFalse(installer.supported_nvidia("x86_64", pci, pci / "missing"))
            for old in ("0x1b00", "0x1180", "0xffff"):
                device("old", old)
                self.assertFalse(installer.supported_nvidia("x86_64", pci, denylist))

    def test_grub_preserves_stock_and_boots_nvidia_first(self):
        stock = installer.output("sh", str(ROOT / "aports/uflinux/uflinux-boot-menu"), "/vmlinuz-uflinux-x86_64",
                                 "/intel-ucode.img /initramfs-uflinux-x86_64", "", "root=UUID=abc rw", "/grub")
        cfg = installer.output("sh", str(ROOT / "aports/uflinux/uflinux-boot-menu"), "/vmlinuz-uflinux-x86_64",
                               "/intel-ucode.img /initramfs-uflinux-x86_64", "", "root=UUID=abc rw", "/grub", "nvidia")
        start, rest = cfg.split("# uflinux-nvidia begin\n")
        nvidia, end = rest.split("# uflinux-nvidia end\n")
        self.assertEqual(start + end, stock)
        self.assertIn("set default=0", start)
        self.assertEqual(nvidia.count("linux /vmlinuz-uflinux-nvidia root=UUID=abc"), 3)
        self.assertEqual(nvidia.count("initrd /intel-ucode.img /initramfs-uflinux-nvidia"), 3)
        self.assertIn("--id uflinux-nvidia-standard", nvidia)
        self.assertEqual(nvidia.count("modules=gpu_unlock gpu_unlock.targets=all"), 1)
        standard, bypass = nvidia.split("--id uflinux-nvidia-debug", 1)
        self.assertIn("modules=gpu_unlock gpu_unlock.targets=all", standard)
        self.assertNotIn("gpu_unlock", bypass)
        self.assertIn("function uflinux_driver_modes {", nvidia)
        self.assertIn("menuentry 'Start UFlinux' --id uflinux-nvidia-standard --hotkey=s", nvidia)
        self.assertNotIn("--hotkey", bypass)
        self.assertEqual(cfg.count("submenu "), 1)
        self.assertIn("uflinux_stock 'Start UFlinux (standard kernel)'", end)
        block = installer.output("sh", str(ROOT / "aports/uflinux/uflinux-boot-menu"), "/vmlinuz-uflinux-nvidia",
                                 "/intel-ucode.img /initramfs-uflinux-nvidia", "", "root=UUID=abc rw", "/grub",
                                 "driver-block")
        self.assertIn(block, cfg)

    def test_driver_menu_keeps_existing_initramfs_modules(self):
        menu = str(ROOT / "aports/uflinux/uflinux-boot-menu")
        args = ["/vmlinuz-uflinux-nvidia", "/initramfs-uflinux-nvidia", "",
                "root=UUID=abc modules=nvme,ahci rw", "/grub"]
        block = installer.output("sh", menu, *args, "driver-block")
        kernels = [line.strip() for line in block.splitlines() if line.strip().startswith("linux ")]
        self.assertEqual(len(kernels), 3)
        self.assertIn("modules=nvme,ahci,gpu_unlock gpu_unlock.targets=all", kernels[0])
        for line in kernels:
            self.assertEqual(line.count("modules="), 1)
        for line in kernels[1:]:
            self.assertIn("modules=nvme,ahci", line)
            self.assertNotIn("gpu_unlock", line)
        legacy = installer.output("sh", menu, *args, "legacy")
        self.assertEqual(legacy.count("menuentry 'UFLinux ("), 3)
        self.assertNotIn("submenu ", legacy)

    def test_offline_base_does_not_mount_or_download_extras(self):
        plan = dict(suites=[], nvidia=False)
        with patch.object(installer, "target_runtime") as runtime:
            installer.optional_software(Path("/target"), plan, "alice", installer.Progress(plan, True))
            runtime.assert_not_called()

    def test_target_resolver_and_mounts_are_restored_even_on_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "etc").mkdir()
            resolver = root / "etc/resolv.conf"
            resolver.symlink_to("/run/connman/resolv.conf")
            with patch.object(installer, "run") as run:
                with self.assertRaises(RuntimeError):
                    with installer.target_runtime(root):
                        self.assertFalse(resolver.is_symlink())
                        raise RuntimeError("interrupted")
                unmounts = [call.args[1] for call in run.call_args_list if call.args[0] == "umount"]
                self.assertEqual(unmounts, [str(root / name) for name in ("sys", "proc", "dev")])
            self.assertEqual(resolver.readlink(), Path("/run/connman/resolv.conf"))

    def test_driver_precedes_system_flatpaks_and_libvirt_is_enabled(self):
        plan = dict(suites=["gaming", "virtualization"], arch="x86_64", nvidia=True)
        with patch.object(installer, "target_runtime"), patch.object(installer, "clear_package_cache"), \
             patch.object(installer, "prepare_nvidia") as prepare, \
             patch.object(installer, "stream_command") as execute, patch.object(installer, "run") as run, \
             patch.object(installer, "output", return_value='[{"version":"620.85.02-r1"}]'):
            installer.optional_software(Path("/target"), plan, "alice", installer.Progress(plan, False))
        prepare.assert_called_once()
        self.assertTrue(plan["driver_ready"])
        driver, gaming, virt = execute.call_args_list
        self.assertIn("uflinux-nvidia", driver.args[0][-1])
        self.assertEqual(gaming.args[0][2:], ["flatpak", "install", "--system", "--noninteractive", "-y",
                                              "flathub", "com.valvesoftware.Steam", "com.discordapp.Discord"])
        self.assertIn("nvidia-620-85-02", gaming.kwargs["env"]["FLATPAK_GL_DRIVERS"])
        self.assertIn("libvirt-qemu", virt.args[0])
        run.assert_any_call("chroot", "/target", "rc-update", "add", "libvirtd", "default")
        run.assert_any_call("chroot", "/target", "addgroup", "alice", "libvirt")

    def test_optional_failure_retries_then_skips_and_continues(self):
        plan = dict(suites=["office-productivity", "htpc"], arch="x86_64", nvidia=False)
        progress = installer.Progress(plan, True)
        with patch.object(installer, "target_runtime"), patch.object(installer, "clear_package_cache"), \
             patch.object(installer, "stream_command",
                side_effect=[OSError(), OSError(), None]) as command, patch.object(progress, "send") as send, \
             patch("sys.stdin", io.StringIO("retry\nskip\n")), patch("sys.stderr", io.StringIO()):
            installer.optional_software(Path("/target"), plan, "alice", progress)
        self.assertEqual(command.call_count, 3)
        self.assertEqual(command.call_args.args[0][-1], "kodi-wayland")
        self.assertEqual(progress.skipped, ["office-productivity"])
        send.assert_any_call("skipped", "office-productivity")

    def test_progress_never_regresses_or_finishes_before_cleanup(self):
        progress = installer.Progress(dict(suites=["office-productivity"], nvidia=True), True)
        with patch.object(progress, "send") as send, patch("time.monotonic", side_effect=range(20)):
            for stage in range(6):
                progress.report(stage, .75)
                progress.report(stage, .1)
            progress.report(5, 1)
        values = [call.kwargs["progress"]["percent"] for call in send.call_args_list]
        self.assertEqual(values, sorted(values))
        self.assertEqual(values[-1], 99)
        with patch("sys.stderr", io.StringIO()):
            events = []
            installer.stream_command(["printf", "( 2/12) Installing git (1.0)\\n"], lambda *args: events.append(args))
            self.assertEqual(events, [(1 / 12, "git", 2, 12)])
            repaint = "\x1b7 42% ####  \x1b8\x1b[0K"
            installer.stream_command(["printf", "%s", repaint], lambda *args: events.append(args), io.StringIO())
            self.assertEqual(events[-1], (.42, "", 0, 0))


class TraceTests(unittest.TestCase):
    """A setup-disk that gives up quietly has to say where it stopped."""

    def failing(self, trace):
        """Run a command that fails after an error of its own, and return the console."""
        command = ["sh", "-x", "-c", "true; echo 'ERROR: nothing mounted' >&2; false"]
        with patch("sys.stderr", new_callable=io.StringIO) as console:
            with self.assertRaises(subprocess.CalledProcessError):
                installer.run_logged(command, trace)
        return console.getvalue()

    def test_the_trace_keeps_every_command(self):
        with tempfile.TemporaryDirectory() as tmp:
            trace = Path(tmp) / "setup-disk.trace"
            self.failing(trace)
            self.assertIn("+ true", trace.read_text())

    def test_only_real_errors_reach_the_console(self):
        with tempfile.TemporaryDirectory() as tmp:
            console = self.failing(Path(tmp) / "setup-disk.trace")
        self.assertIn("ERROR: nothing mounted", console)
        self.assertNotIn("+ true", console)

    def test_the_report_names_the_last_commands(self):
        with tempfile.TemporaryDirectory() as tmp:
            trace = Path(tmp) / "setup-disk.trace"
            self.failing(trace)
            with patch("sys.stderr", new_callable=io.StringIO) as console:
                installer.describe_trace(trace)
        self.assertIn("stopped after", console.getvalue())
        self.assertIn("+ false", console.getvalue())

    def test_a_missing_trace_is_said_so(self):
        with patch("sys.stderr", new_callable=io.StringIO) as console:
            installer.describe_trace(Path("/nonexistent/setup-disk.trace"))
        self.assertIn("no trace", console.getvalue())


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
