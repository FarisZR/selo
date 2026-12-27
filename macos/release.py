#!/usr/bin/env python3
"""Build the current stable release locally. Upload only with --publish."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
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


def validate_release(tag, releases, resume=False):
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
        if not resume and other == tag and assets.intersection({DMG, FEED}):
            raise ValueError("Mac assets already exist. Use --publish --resume with the original signed build.")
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


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(chunk)
    return "sha256:" + sha.hexdigest()


def assets(tag):
    return {a["name"]: a for a in api(f"releases/tags/{tag}")["assets"]}


def verify(asset, expected):
    if asset["state"] != "uploaded" or asset.get("digest") != expected:
        raise ValueError(f"GitHub asset {asset['name']} does not match the signed build")


def upload(tag, path, expected):
    subprocess.check_call(["gh", "release", "upload", tag, path, "--repo", REPO])
    asset = assets(tag)[path.name]
    verify(asset, expected)
    return asset


def rename(asset, name):
    read("gh", "api", "-X", "PATCH", f"repos/{REPO}/releases/assets/{asset['id']}", "-f", f"name={name}")


def update_channel(feed, expected):
    current = assets(CHANNEL)
    live = current.get(FEED)
    if live and live.get("digest") == expected and live["state"] == "uploaded":
        return

    # Upload and verify before touching the public URL. A retry can reuse the staged feed.
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / f"appcast-{expected[7:]}.xml"
        staged = current.get(path.name)
        if staged:
            verify(staged, expected)
        else:
            shutil.copyfile(feed, path)
            staged = upload(CHANNEL, path, expected)

    if live:
        rename(live, f"previous-{live['id']}.xml")
    try:
        rename(staged, FEED)
    except (subprocess.CalledProcessError, KeyboardInterrupt):
        if live:
            rename(live, FEED)
        raise
    if live:
        read("gh", "api", "-X", "DELETE", f"repos/{REPO}/releases/assets/{live['id']}")


def publish(tag, head, dmg, feed, hashes, resume):
    # Recheck after notarization. Never replace a versioned download.
    exists = validate_release(tag, releases(), resume)
    current = assets(tag)
    for path in (dmg, feed):
        if path.name in current:
            verify(current[path.name], hashes[path.name])
    for path in (dmg, feed):
        if path.name not in current:
            upload(tag, path, hashes[path.name])
    if not exists:
        subprocess.check_call(["gh", "release", "create", CHANNEL, "--repo", REPO, "--target", head,
                               "--prerelease", "--title", "Mac update feed", "--notes", "Signed Sparkle feed for Selo."])
    update_channel(feed, hashes[FEED])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--publish", action="store_true")
    parser.add_argument("--resume", action="store_true", help="Publish the original signed files after an interrupted upload")
    args = parser.parse_args()
    if args.resume and not args.publish:
        parser.error("--resume requires --publish")
    os.chdir(Path(__file__).resolve().parent)
    tag = args.tag
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        parser.error("Expected vX.Y.Z")
    version = re.search(r'^version = "([^"]+)"', Path("../Cargo.toml").read_text(), re.M)[1]
    head = read("git", "rev-parse", "HEAD")
    if (tag != "v" + version or read("git", "status", "--porcelain")
            or head != api(f"commits/{tag}")["sha"]):
        parser.error("Use a clean checkout of the GitHub tag with the same Cargo version")
    validate_release(tag, releases(), args.resume)
    directory = Path("build") / tag
    manifest = directory / "digests.json"
    if args.resume:
        dmg, feed = directory / DMG, directory / FEED
    else:
        dmg, feed = package(tag)
    hashes = {path.name: digest(path) for path in (dmg, feed)}
    if args.resume:
        if hashes != json.loads(manifest.read_text()):
            parser.error("Restore the original signed disk image and feed before resuming")
        validate_feed(feed, f"https://github.com/{REPO}/releases/download/{tag}/{DMG}", tag[1:], dmg.stat().st_size)
    else:
        manifest.write_text(json.dumps(hashes))
    if args.publish:
        publish(tag, head, dmg, feed, hashes, args.resume)
    else:
        print(f"Built {dmg} and {feed}. No uploads requested.")


if __name__ == "__main__":
    main()
