"""A release may wait for publication, but must never accept an unverified feed."""
import importlib.util
import http.client
import io
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

spec = importlib.util.spec_from_file_location(
    "check_packages", Path(__file__).resolve().parents[1] / "scripts/check-packages.py")
checks = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checks)


def feed(browser=True, hylki="2.3.2-r1"):
    packages = {name: {"name": name, "project": "apps", "version": "9999.0-r0"}
                for name in checks.APPS_PACKAGES}
    packages["hylki"]["version"] = hylki
    packages["uflinux-files"]["provides"] = ["uflinux-files-picker=1"]
    packages["uflinux-rds-server"]["provides"] = ["uflinux-rds-moonlight-session"]
    if browser:
        packages["uflinux-webbrowser"]["provides"] = ["uflinux-webbrowser-secret-service=1"]
    return {"catalog": {arch: packages for arch in checks.apps["arches"]}}


class AppPreflightTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(checks, "required_apps_arches", {"x86_64"}))
        self.sleep = self.enterContext(patch.object(checks.time, "sleep"))
        self.enterContext(patch("sys.stdout", new_callable=io.StringIO))

    def http_error(self, code):
        error = HTTPError("manifest", code, "unavailable", {}, None)
        self.addCleanup(error.close)
        return error

    def test_desktop_requires_advisor_without_requiring_bridge(self):
        catalog = feed()["catalog"]
        self.assertNotIn("uflinux-bridge", catalog["x86_64"])
        checks.check_apps("x86_64", catalog)
        del catalog["x86_64"]["uflinux-bridge-advisor"]
        with self.assertRaisesRegex(checks.AppsPending, "uflinux-bridge-advisor"):
            checks.check_apps("x86_64", catalog)

    def test_outage_and_late_publication_use_only_the_ready_snapshot(self):
        current = feed()
        responses = [self.http_error(523),
                     feed(browser=False), feed(hylki="2.3.2-r0"), current]
        with patch.object(checks, "signed_manifest", side_effect=responses), \
                patch.object(checks, "check_keys") as keys:
            self.assertIs(checks.ready_manifest(1800), current)
        keys.assert_called_once()
        self.assertEqual(self.sleep.call_count, 3)

    def test_deadline_limits_sleep_and_still_requires_the_new_packages(self):
        with patch.object(checks.time, "monotonic", side_effect=[10, 12, 15]), \
                patch.object(checks, "signed_manifest", return_value=feed(False, "2.3.2-r0")):
            with self.assertRaisesRegex(checks.AppsPending, "hylki, uflinux-webbrowser"):
                checks.ready_manifest(5)
        self.sleep.assert_called_once_with(3)

    def test_bad_path_and_invalid_signature_are_fatal(self):
        for error in (self.http_error(404),
                      subprocess.CalledProcessError(1, "openssl")):
            with self.subTest(error=error), patch.object(checks, "signed_manifest", side_effect=error):
                with self.assertRaises(type(error)):
                    checks.ready_manifest(1800)
        self.sleep.assert_not_called()

    def test_wrong_published_key_is_fatal(self):
        with patch.object(checks, "signed_manifest", return_value=feed()), \
                patch.object(checks, "fetch", return_value=b"wrong key"):
            with self.assertRaisesRegex(RuntimeError, "Unexpected UFLinux signing key"):
                checks.ready_manifest(1800)
        self.sleep.assert_not_called()

    def test_transient_read_failure_retries_without_keeping_partial_bytes(self):
        responses = [http.client.IncompleteRead(b"partial"), io.BytesIO(b"complete")]
        with patch.object(checks.urllib.request, "urlopen", side_effect=responses):
            self.assertEqual(checks.fetch("test"), b"complete")
        self.sleep.assert_called_once_with(checks.RETRY_DELAY)
