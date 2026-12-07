"""The release package updates its stock Alpine entries in place."""
from pathlib import Path
import subprocess
import tempfile
import unittest

HOOK = Path(__file__).resolve().parents[1] / "aports/uflinux/uflinux-release.post-upgrade"
OLD = "https://dl-cdn.alpinelinux.org/alpine/v3.25"
NEW = "https://cdn.alpinelinux.org/v3.25"


class AlpineRepositoryUpgradeTests(unittest.TestCase):
    def test_upgrades_stock_entries_without_changing_other_repositories(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            repositories = directory / "repositories"
            hook = HOOK.read_text().replace("/etc/apk/", f"{directory}/")
            repositories.write_text(
                f"# {OLD}/main\n{OLD}/main\n@custom {OLD}/main\n"
                f"https://mirror.example/v3.25/main\n{OLD}/community\n{NEW}/community\n"
            )
            repositories.chmod(0o640)
            expected = (
                f"# {OLD}/main\n{NEW}/main\n@custom {OLD}/main\n"
                f"https://mirror.example/v3.25/main\n{NEW}/community\n"
            )
            for _ in range(2):
                subprocess.run(["sh", "-ec", hook], check=True)
                self.assertEqual(repositories.read_text(), expected)
                self.assertEqual(repositories.stat().st_mode & 0o777, 0o640)
