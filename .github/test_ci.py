import json
import subprocess
import unittest
from unittest.mock import patch

from ci import affected, checks


class Selection(unittest.TestCase):
    def test_no_native_work(self):
        self.assertFalse(any(checks(["README.md", "windows/README.md", "ios/README.md", "ios/.gitignore",
                                     "docs/image.png", "web/app.js"]).values()))

    def test_translations(self):
        selected = checks(["locales/de.json"])
        for client in ("cli", "desktop", "android", "mac", "win_app"):
            self.assertTrue(selected[client])
        self.assertIn("macos-26", selected["ios"])

    def test_ios_runners(self):
        for source in ("ios/App/HomeView.swift", "ios/Share/ShareViewController.swift", "ios/project.yml"):
            self.assertEqual(checks([source])["ios"], ["macos-26"])
        self.assertEqual(checks(["ios/Tests/EngineSmoke.swift"])["ios"], ["ubuntu-latest"])
        for source in ("ios/Shared/Session.swift", "ios/Shared/Status.swift", "ios/native.sh"):
            self.assertEqual(checks([source])["ios"], ["ubuntu-latest", "macos-26"])

        self.assertTrue(checks(["ios/Shared/Status.swift"])["mac"])

    def test_apple_packages(self):
        for path in ("ios/sideload.yml", "ios/package.sh", "ios/project.yml", "macos/build.sh",
                     "ios/App/CrashEnvelope.swift", "ios/App/CrashReports.swift", "ios/native.sh", "macos/native.sh",
                     "ios/Tests/CheckCrashes.swift", "ios/Tests/check-symbols.sh",
                     "macos/package.sh", "macos/release.py", "macos/sparkle.pub", "macos/sparkle.sh",
                     "macos/App/Updates.swift", "macos/Tests/check_update.py", "macos/Tests/test_release.py",
                     ".github/actions/xcodegen/action.yml", ".github/workflows/apple.yml",
                     ".github/workflows/release.yml"):
            self.assertTrue(checks([path])["apple"], path)

    def test_platform_boundaries(self):
        cases = {
            "android/app/Main.kt": {"android"},
            "store-assets/google-play/en-US/title.txt": {"listing"},
            "ios/Shared/Session.swift": {"ios"},
            "crates/ffi/src/lib.rs": {"android", "fmt", "lint"},
            "linux/app/main.js": {"desktop"},
            "tests/flatpak.sh": {"desktop"},
            "macos/App/Home.swift": {"mac"},
            "crates/selo/src/bus.rs": {"cli", "fmt", "lint"},
            "crates/commands/src/lib.rs": {"cli", "fmt", "lint"},
            "crates/engine/src/files.rs": {"engine", "fmt", "lint", "win_engine"},
            "crates/engine/src/lib.rs": {"engine", "fmt", "lint"},
            "Cargo.lock": {"engine", "fmt", "lint"},
            "windows/sign/Program.cs": {"windows", "win_updates"},
            "windows/updates/UpdateFeed.cs": {"windows", "win_dll", "win_app", "win_updates"},
            "windows/app/MainWindow.xaml": {"windows", "win_dll", "win_app"},
            "windows/tests/Program.cs": {"windows", "win_dll", "win_bridge"},
            "windows/native/src/lib.rs": {"windows", "win_dll", "win_native", "win_bridge", "win_app", "fmt", "lint"},
            "windows/Selo.iss": {"windows", "win_app", "win_package", "win_updates"},
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual({k for k, v in checks([path]).items() if v}, expected)

    @patch.dict("os.environ", GITHUB_REPOSITORY="owner/repo")
    @patch("ci.subprocess.check_output")
    @patch("ci.changed_paths")
    def test_follow_up_push(self, diff, api):
        pr = {"number": 1, "base": {"sha": "main"}, "head": {"sha": "new"}}
        event = {"action": "synchronize", "before": "old", "pull_request": pr}
        original = {"windows/app/Phone.cs", "android/native.sh"}
        delta = {"linux/app/main.js", "android/native.sh"}
        diff.side_effect = lambda start, end: {
            ("main", "HEAD"): original.copy(),
            ("old", "new"): delta,
        }[start, end]
        api.return_value = json.dumps({"workflow_runs": []})
        self.assertEqual(affected(event), original)
        api.return_value = json.dumps({"workflow_runs": [{"pull_requests": [{"number": 2}]}]})
        self.assertEqual(affected(event), original)
        api.return_value = json.dumps({"workflow_runs": [{"pull_requests": [pr], "event": "pull_request",
                                                          "path": ".github/workflows/native.yml"}]})
        # Windows already passed and the Linux change came from merging main.
        self.assertEqual(affected(event), {"android/native.sh"})
        delta.add(".github/ci.py")
        self.assertEqual(affected(event), original)
        original.add("ios/App/HomeView.swift")
        self.assertEqual(affected(event), original - {"ios/App/HomeView.swift"})
        api.return_value = json.dumps({"workflow_runs": [{"pull_requests": [pr], "event": "workflow_dispatch",
                                                          "path": ".github/workflows/ios.yml"}]})
        delta.remove(".github/ci.py")
        self.assertEqual(affected(event), original - {"ios/App/HomeView.swift"})
        delta.add("ios/App/HomeView.swift")
        self.assertEqual(affected(event), original)
        api.side_effect = subprocess.CalledProcessError(1, "gh")
        self.assertEqual(affected(event), original)

    def test_windows_and_shared_engine_skip_macos(self):
        result = checks(["Cargo.lock", "crates/engine/src/files.rs", "windows/native/src/lib.rs"])
        self.assertTrue(result["win_engine"] and result["win_native"])
        self.assertFalse(result["mac"])

    def test_mixed_paths_and_full_run(self):
        result = checks(["windows/app/Engine.cs", "android/app/Main.kt", "windows/updates/UpdateFeed.cs"])
        self.assertTrue(result["win_bridge"] and result["win_updates"] and result["android"])
        self.assertFalse(result["win_package"])
        full = checks([], full=True)
        self.assertFalse(full.pop("win_dll"))
        self.assertTrue(all(full.values()))


if __name__ == "__main__":
    unittest.main()
