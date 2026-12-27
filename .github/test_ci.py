import json
import unittest
from unittest.mock import patch

from ci import affected, checks


class Selection(unittest.TestCase):
    def test_ios(self):
        self.assertEqual(checks(["ios/App/HomeView.swift"]), {"ios": ["macos-26"]})
        self.assertEqual(checks(["ios/Share/ShareViewController.swift"]), {"ios": ["macos-26"]})
        self.assertEqual(checks(["ios/Tests/EngineSmoke.swift"]), {"ios": ["ubuntu-latest"]})
        self.assertEqual(checks(["ios/Shared/Session.swift"]), {"ios": ["ubuntu-latest", "macos-26"]})

    def test_platforms(self):
        self.assertEqual(checks(["ios/README.md", "README.md", "ios/.gitignore"]), {})
        self.assertEqual(checks(["android/app/build.gradle.kts"]), {"android": True})
        self.assertEqual(checks(["linux/app/main.js"]), {"linux": True})
        self.assertEqual(set(checks(["crates/ffi/src/lib.rs"])), {"rust", "android"})
        self.assertEqual(set(checks(["crates/engine/tests/mesh.rs"])), {"rust"})
        self.assertNotIn("ios", checks(["Cargo.toml", "Cargo.lock", "crates/engine/src/engine.rs"]))
        self.assertEqual(checks(["crates/selo/src/main.rs"])["rust"], ["ubuntu-latest"])

    @patch.dict("os.environ", GITHUB_REPOSITORY="owner/repo")
    @patch("ci.subprocess.run")
    @patch("ci.subprocess.check_output")
    @patch("ci.changed_paths")
    def test_follow_up_push(self, diff, api, fetch):
        pr = {"number": 1, "base": {"sha": "main"}, "head": {"sha": "new"}}
        event = {"action": "synchronize", "before": "old", "pull_request": pr}
        original = {"ios/App/HomeView.swift", "android/native.sh"}
        diff.side_effect = lambda start, end: {
            ("main", "HEAD"): original.copy(),
            ("old", "new"): {"linux/app/main.js", "android/native.sh"},
        }[start, end]
        api.return_value = json.dumps({"workflow_runs": []})
        self.assertEqual(affected(event), original)
        api.return_value = json.dumps({"workflow_runs": [{"pull_requests": [{"number": 2}]}]})
        self.assertEqual(affected(event), original)
        api.return_value = json.dumps({"workflow_runs": [{"pull_requests": [pr]}]})
        # iOS already passed and the Linux change came from merging main.
        self.assertEqual(affected(event), {"android/native.sh"})
        fetch.assert_called_once()


if __name__ == "__main__":
    unittest.main()
