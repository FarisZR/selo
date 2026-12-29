import base64
import io
import os
import plistlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

MAC = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MAC))
import release


class ReleaseTests(unittest.TestCase):
    def test_package_rejects_bad_versions_before_building(self):
        for args in [[], ["v1.2.3"], ["1.2"], ["1.2.3-rc1"], ["1.2.3", "extra"]]:
            with self.subTest(args=args):
                result = subprocess.run([MAC / "package.sh", *args], capture_output=True)
                self.assertEqual(result.returncode, 2)

    def test_feed_matches_one_versioned_disk_image(self):
        url = f"{release.RELEASES}/v1.2.3/{release.DMG}"
        item = f"""<item><sparkle:version>1.2.3</sparkle:version>
        <enclosure url="{url}" length="100" sparkle:edSignature="example"/></item>"""
        feed = f"""<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
        <channel><sparkle:bundleIdentifier>io.github.fariszr.Selo</sparkle:bundleIdentifier>
        {item}</channel></rss>"""
        self.assertEqual(release.validate_feed(io.StringIO(feed), "v1.2.3", 100), "example")
        for before, after in [("Selo</", "Other</"), ("1.2.3", "1.2.4"), (url, url + ".zip"),
                              ("100", "99"), ("edSignature", "invalid"), (item, item * 2)]:
            with self.subTest(field=before), self.assertRaises(ValueError):
                release.validate_feed(io.StringIO(feed.replace(before, after)), "v1.2.3", 100)

    def test_no_prerelease_or_empty_key(self):
        for tag, key in [("v1.2.3-beta", base64.b64encode(os.urandom(32))), ("v1.2.3", b"")]:
            with self.assertRaises(ValueError):
                release.sign_update(tag, Path("."), key)

    def test_both_signatures_must_verify_before_publication(self):
        key = base64.b64encode(os.urandom(32))
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            (directory / release.DMG).write_bytes(b"sample")
            for failure in (1, 2):
                calls = []
                def run(command, input, check):
                    self.assertTrue(check)
                    self.assertEqual(input, key)
                    self.assertEqual(command[1:3], ["--ed-key-file", "-"])
                    self.assertNotIn(key.decode(), command)
                    calls.append(command[0].name)
                    if len(calls) == 1:
                        command[-2].write_text("new")
                    elif len(calls) == failure + 1:
                        raise subprocess.CalledProcessError(1, command)

                with patch("release.subprocess.run", side_effect=run), patch("release.validate_feed", return_value="sig"):
                    with self.assertRaises(subprocess.CalledProcessError):
                        release.sign_update("v1.2.3", directory, key)
                self.assertEqual(calls, ["generate_appcast"] + ["sign_update"] * failure)
                self.assertFalse((directory / release.FEED).exists())

    def test_agent_label_and_path(self):
        info = plistlib.loads((MAC / "Info.plist").read_bytes())
        label = info["CFBundleIdentifier"] + ".agent"
        agent = plistlib.loads((MAC / (label + ".plist")).read_bytes())
        self.assertEqual(agent["Label"], label)
        self.assertEqual(agent["MachServices"], {label: True})
        self.assertEqual(agent["BundleProgram"], "Contents/Helpers/selo-agent")
        self.assertTrue(agent["RunAtLoad"])
