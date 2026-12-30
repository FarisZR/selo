"""Exercise Sparkle with a temporary copy. CI artifacts keep the production public key."""
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile

MAC = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MAC))
import release


def check(directory):
    sparkle = MAC / "build/sparkle"
    test = directory / "CheckUpdates"
    subprocess.check_call(["swiftc", "-D", "SPARKLE", "-F", sparkle, "-Xlinker", "-rpath", "-Xlinker", sparkle,
                           MAC / "App/Updates.swift", MAC / "Tests/CheckUpdates.swift", "-o", test])
    subprocess.check_call([test])

    seed, public = subprocess.check_output(["swift", "-e", """
        import CryptoKit
        import Foundation
        let key = Curve25519.Signing.PrivateKey()
        print(key.rawRepresentation.base64EncodedString())
        print(key.publicKey.rawRepresentation.base64EncodedString())
    """]).splitlines()
    app = directory / "image/Selo.app"
    app.parent.mkdir()
    subprocess.check_call(["ditto", MAC / "build/Selo.app", app])
    info = app / "Contents/Info.plist"
    version = plistlib.loads(info.read_bytes())["CFBundleVersion"]
    subprocess.check_call(["plutil", "-replace", "SUPublicEDKey", "-string", public.decode(), info])
    subprocess.check_call(["codesign", "-fs", "-", "--entitlements", MAC / "Selo.entitlements", app])
    dmg = directory / release.DMG
    subprocess.check_call(["hdiutil", "create", "-srcfolder", app.parent, "-volname", "Selo test",
                           "-fs", "APFS", "-format", "ULFO", dmg])
    tag = "v" + version
    release.sign_update(tag, directory, seed)

    feed = directory / release.FEED
    signature = release.validate_feed(feed, tag, dmg.stat().st_size)
    feed.write_bytes(feed.read_bytes().replace(release.DMG.encode(), b"Fake-macOS.dmg"))
    with dmg.open("ab") as out:
        out.write(b"changed")
    for path, args in [(feed, []), (dmg, [signature])]:
        result = subprocess.run([release.TOOLS / "sign_update", "--ed-key-file", "-", "--verify", path, *args],
                                input=seed, capture_output=True)
        if result.returncode == 0:
            raise RuntimeError(f"Accepted a modified {path.name}")
    print("Verified the signed feed and disk image. Rejected modified copies.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
