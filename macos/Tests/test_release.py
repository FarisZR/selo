import plistlib
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import call, patch

MAC = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MAC))
import release


def stable(version, *assets, **flags):
    return dict({"tag_name": version, "draft": False, "prerelease": False,
                 "assets": [{"name": a} for a in assets]}, **flags)


class ReleaseTests(unittest.TestCase):
    def test_zip_and_signed_build_can_share_a_release(self):
        releases = [stable("v1.0.0", "Selo-macOS.zip", "SHA256SUMS")]
        self.assertFalse(release.validate_release("v1.0.0", releases))

    def test_package_rejects_bad_versions_before_building(self):
        for args in [[], ["v1.2.3"], ["1.2"], ["1.2.3-rc1"], ["1.2.3", "extra"]]:
            with self.subTest(args=args):
                result = subprocess.run([MAC / "package.sh", *args], capture_output=True)
                self.assertEqual(result.returncode, 2)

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

    def test_resume_only_uploads_missing_assets_and_rejects_mismatches(self):
        tag = "v1.0.0"
        dmg, feed = Path(release.DMG), Path(release.FEED)
        hashes = {dmg.name: "sha256:abc", feed.name: "sha256:def"}
        for first, missing in [(dmg, feed), (feed, dmg)]:
            current = {first.name: dict(name=first.name, state="uploaded", digest=hashes[first.name])}
            items = [stable(tag, first.name), stable(release.CHANNEL, prerelease=True)]
            with patch.object(release, "releases", return_value=items), patch.object(release, "assets", return_value=current), \
                    patch.object(release, "upload") as upload, patch.object(release, "update_channel") as promote:
                release.publish(tag, "head", dmg, feed, hashes, True)
                upload.assert_called_once_with(tag, missing, hashes[missing.name])
                promote.assert_called_once_with(feed, hashes[feed.name])
                current[first.name]["digest"] = "sha256:different"
                with self.assertRaises(ValueError):
                    release.publish(tag, "head", dmg, feed, hashes, True)
                self.assertEqual(upload.call_count, 1)
                self.assertEqual(promote.call_count, 1)

    def test_failed_staging_keeps_live_feed_and_failed_switch_restores_it(self):
        with tempfile.TemporaryDirectory() as directory:
            feed = Path(directory) / release.FEED
            feed.write_bytes(b"signed feed")
            expected = release.digest(feed)
            live = dict(id=1, name=release.FEED, digest="sha256:old", state="uploaded")
            staged = dict(id=2, name=f"appcast-{expected[7:]}.xml", digest="sha256:wrong", state="uploaded")
            current = {a["name"]: a for a in [live, staged]}
            with patch.object(release, "assets", return_value=current), patch.object(release, "rename") as rename:
                with self.assertRaises(ValueError):
                    release.update_channel(feed, expected)
                rename.assert_not_called()
                staged["digest"] = expected
                rename.side_effect = [None, subprocess.CalledProcessError(1, "gh"), None]
                with self.assertRaises(subprocess.CalledProcessError):
                    release.update_channel(feed, expected)
                self.assertEqual(rename.call_args_list, [
                    call(live, "previous-1.xml"), call(staged, release.FEED), call(live, release.FEED)
                ])

    def test_agent_label_and_path(self):
        info = plistlib.loads((MAC / "Info.plist").read_bytes())
        label = info["CFBundleIdentifier"] + ".agent"
        agent = plistlib.loads((MAC / (label + ".plist")).read_bytes())
        self.assertEqual(agent["Label"], label)
        self.assertEqual(agent["MachServices"], {label: True})
        self.assertEqual(agent["BundleProgram"], "Contents/Helpers/selo-agent")
        self.assertTrue(agent["RunAtLoad"])
