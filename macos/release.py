#!/usr/bin/env python3
"""Build the current stable release locally. Upload only with --publish."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import xml.etree.ElementTree as xml

REPO = "FarisZR/selo"
CHANNEL = "macos-updates"
DMG = "Selo-macOS.dmg"
FEED = "appcast.xml"


def read(*command):
    return subprocess.check_output(command, text=True).strip()


def api(path):
    return json.loads(read("gh", "api", f"repos/{REPO}/{path}"))


def releases():
    result = read("gh", "api", "--paginate", "--slurp", f"repos/{REPO}/releases?per_page=100")
    return [release for page in json.loads(result) for release in page]


def validate_release(tag, releases):
    stable = [r for r in releases if not r["draft"] and not r["prerelease"]
              and re.fullmatch(r"v\d+\.\d+\.\d+", r["tag_name"])]
    if tag not in {r["tag_name"] for r in stable}:
        raise ValueError("Publish the stable GitHub release first")
    version = tuple(map(int, tag[1:].split(".")))
    for release in stable:
        other = release["tag_name"]
        assets = {a["name"] for a in release["assets"]}
        if DMG in assets and tuple(map(int, other[1:].split("."))) > version:
            raise ValueError(f"Would roll back the Mac feed from {other}")
        if other == tag and assets.intersection({DMG, FEED}):
            raise ValueError("Mac assets already exist. Never replace a versioned download.")
    for release in releases:
        if release["tag_name"] == CHANNEL:
            if release["draft"] or not release["prerelease"]:
                raise ValueError("The update channel must be a published prerelease")
            return True
    return False


def validate_feed(path, url, version, size):
    feed = path.read_text()
    item = xml.fromstring(feed).find("./channel/item")
    enclosure = item.find("enclosure") if item is not None else None
    if (enclosure is None or item.findtext("{*}version") != version
            or enclosure.get("url") != url or enclosure.get("length") != str(size)
            or not any(k.endswith("}edSignature") and v for k, v in enclosure.items())
            or "<!-- sparkle-signatures:" not in feed):
        raise ValueError("Missing signatures or incorrect version, URL or size in the Sparkle feed")


def package(tag):
    identity = os.environ["DEVELOPER_ID"]
    profile = os.environ["NOTARY_PROFILE"]
    subprocess.check_call(["./build.sh", "distribution"])
    directory = Path("build") / tag
    directory.mkdir(exist_ok=True)
    dmg = directory / DMG
    feed = directory / FEED
    if dmg.exists() or feed.exists():
        raise ValueError(f"Move the previous build out of {directory} first")
    with tempfile.TemporaryDirectory(dir="build") as stage:
        subprocess.check_call(["ditto", "build/Selo.app", f"{stage}/Selo.app"])
        Path(stage, "Applications").symlink_to("/Applications")
        subprocess.check_call(["hdiutil", "create", "-srcfolder", stage, "-volname", "Selo",
                               "-fs", "APFS", "-format", "ULFO", dmg])
    subprocess.check_call(["codesign", "-s", identity, "--timestamp", dmg])
    subprocess.check_call(["xcrun", "notarytool", "submit", dmg, "--keychain-profile", profile, "--wait"])
    subprocess.check_call(["xcrun", "stapler", "staple", dmg])
    subprocess.check_call(["xcrun", "stapler", "validate", dmg])
    prefix = f"https://github.com/{REPO}/releases/download/{tag}/"
    subprocess.check_call(["build/sparkle/bin/generate_appcast", "--download-url-prefix", prefix,
                           "--maximum-deltas", "0", "-o", feed, directory])
    validate_feed(feed, prefix + DMG, tag[1:], dmg.stat().st_size)
    return dmg, feed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()
    os.chdir(Path(__file__).resolve().parent)
    tag = args.tag
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        parser.error("Expected vX.Y.Z")
    version = re.search(r'^version = "([^"]+)"', Path("../Cargo.toml").read_text(), re.M)[1]
    head = read("git", "rev-parse", "HEAD")
    if (tag != "v" + version or read("git", "status", "--porcelain")
            or head != api(f"commits/{tag}")["sha"]):
        parser.error("Use a clean checkout of the GitHub tag with the same Cargo version")
    validate_release(tag, releases())
    dmg, feed = package(tag)
    if not args.publish:
        print(f"Built {dmg} and {feed}. No uploads requested.")
        return

    # Recheck after notarization. Only the channel alias is replaceable.
    exists = validate_release(tag, releases())
    gh = ["gh", "release", "--repo", REPO]
    subprocess.check_call([*gh, "upload", tag, dmg, feed])
    if exists:
        subprocess.check_call([*gh, "upload", CHANNEL, feed, "--clobber"])
    else:
        subprocess.check_call([*gh, "create", CHANNEL, "--target", head, "--prerelease",
                               "--title", "Mac update feed", "--notes", "Signed Sparkle feed for Selo.", feed])


if __name__ == "__main__":
    main()
