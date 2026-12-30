#!/usr/bin/env python3
"""Sign and verify a stable Mac update before publishing its GitHub release."""

import argparse
import base64
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as xml

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "macos/build/sparkle/bin"
DMG = "Selo-macOS.dmg"
FEED = "appcast.xml"
RELEASES = "https://github.com/FarisZR/selo/releases/download"
SPARKLE = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"


def validate_feed(feed, tag, size):
    channel = xml.parse(feed).find("channel")
    if channel is None or channel.findtext(SPARKLE + "bundleIdentifier") != "io.github.fariszr.Selo":
        raise ValueError("Expected the Selo Mac update feed")
    item, = channel.findall("item")
    enclosure, = item.findall("enclosure")
    signature = enclosure.get(SPARKLE + "edSignature")
    # generate_appcast may only warn when the signing key does not match the app.
    if (item.findtext(SPARKLE + "version") != tag[1:] or enclosure.get("length") != str(size)
            or enclosure.get("url") != f"{RELEASES}/{tag}/{DMG}" or not signature):
        raise ValueError("Missing Mac signature or incorrect version, size or download URL")
    return signature


def sign_update(tag, directory, key):
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        raise ValueError("Expected a stable vX.Y.Z tag")
    if len(base64.b64decode(key, validate=True)) != 32:
        raise ValueError("Expected a base64-encoded Sparkle signing seed")

    def run(tool, *args):
        subprocess.run([TOOLS / tool, "--ed-key-file", "-", *args], input=key, check=True)

    # Limit the generator to this DMG. Other platforms also put archives in dist.
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        dmg = Path(tmp) / DMG
        feed = Path(tmp) / FEED
        shutil.copyfile(directory / DMG, dmg)
        run("generate_appcast", "--download-url-prefix", f"{RELEASES}/{tag}/",
            "--maximum-deltas", "0", "-o", feed, tmp)
        signature = validate_feed(feed, tag, dmg.stat().st_size)
        run("sign_update", "--verify", feed)
        run("sign_update", "--verify", dmg, signature)
        feed.replace(directory / FEED)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    args = parser.parse_args()
    secret = os.environ.pop("SELO_MACOS_PRIVATE_KEY", "").strip()
    if not secret:
        parser.error("SELO_MACOS_PRIVATE_KEY is required for a stable Mac release")
    sign_update(args.tag, ROOT / "dist", secret.encode())
