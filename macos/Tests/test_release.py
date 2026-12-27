import plistlib
import sys
import tempfile
import unittest
from pathlib import Path

MAC = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MAC))
import release


def stable(version, *assets, **flags):
    return dict({"tag_name": version, "draft": False, "prerelease": False,
                 "assets": [{"name": a} for a in assets]}, **flags)


class ReleaseTests(unittest.TestCase):
    def test_stable_channel_skips_newer_linux_only_versions(self):
        releases = [stable("v1.10.0", "selo-cli-linux-arm64.tar.gz"), stable("v1.9.0")]
        self.assertFalse(release.validate_release("v1.9.0", releases))
        releases.append(stable(release.CHANNEL, release.FEED, prerelease=True))
        self.assertTrue(release.validate_release("v1.9.0", releases))
        releases.append(stable("v1.11.0", release.DMG))
        with self.assertRaises(ValueError):
            release.validate_release("v1.9.0", releases)

    def test_rejects_unpublished_and_existing_builds(self):
        for candidate in [stable("v1.0.0", draft=True), stable("v1.0.0", prerelease=True),
                          stable("v1.0.0", release.DMG), stable("v1.0.0", release.FEED)]:
            with self.assertRaises(ValueError):
                release.validate_release("v1.0.0", [candidate])

    def test_feed_matches_the_stapled_image(self):
        url = "https://github.com/FarisZR/selo/releases/download/v1.2.3/Selo-macOS.dmg"
        xml = f"""<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
        <channel><item><sparkle:version>1.2.3</sparkle:version>
        <enclosure url="{url}" length="100" sparkle:edSignature="example"/>
        </item></channel></rss><!-- sparkle-signatures: example -->"""
        with tempfile.TemporaryDirectory() as directory:
            feed = Path(directory, "appcast.xml")
            feed.write_text(xml)
            release.validate_feed(feed, url, "1.2.3", 100)
            for field in ["1.2.3", "100", url, "edSignature", "sparkle-signatures"]:
                feed.write_text(xml.replace(field, "invalid"))
                with self.assertRaises(ValueError):
                    release.validate_feed(feed, url, "1.2.3", 100)

    def test_agent_label_and_path(self):
        info = plistlib.loads((MAC / "Info.plist").read_bytes())
        label = info["CFBundleIdentifier"] + ".agent"
        agent = plistlib.loads((MAC / (label + ".plist")).read_bytes())
        self.assertEqual(agent["Label"], label)
        self.assertEqual(agent["MachServices"], {label: True})
        self.assertEqual(agent["BundleProgram"], "Contents/Helpers/selo-agent")
        self.assertTrue(agent["RunAtLoad"])
