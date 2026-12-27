"""Select native checks from git diff --name-only --no-renames -z."""
import json
import os
import sys


def checks(paths, full=False):
    paths = [p for p in paths if not p.endswith(".md") and not p.startswith("docs/")]

    def changed(*prefixes):
        return full or any(p.startswith(prefixes) for p in paths)

    engine = changed("crates/engine/", "Cargo.toml", "Cargo.lock", ".cargo/", "rust-toolchain")
    cli = changed("crates/commands/", "crates/selo/", "tests/cli.py")
    ffi = changed("crates/ffi/")
    desktop = changed("linux/", "tests/flatpak", "tests/plasma.sh", ".github/actions/linux/")

    lint = []
    if engine:
        lint.append("selo-engine")
    if engine or cli:
        lint.extend(["selo", "selo-commands"])
    if engine or ffi:
        lint.append("selo-ffi")

    package = changed("windows/build.ps1", "windows/Selo.iss", "windows/tests/Smoke.ps1")
    native = changed("windows/native/")
    bridge = native or changed("windows/app/Engine.cs") or any(
        p.startswith("windows/tests/") and p != "windows/tests/Smoke.ps1" for p in paths
    )
    app = native or package or changed("windows/app/", "windows/updates/")
    updates = package or changed("windows/sign/", "windows/updates/", "windows/app/Updates.cs")

    return {
        "engine": engine,
        "cli": cli,
        "lint": " ".join(f"-p {crate}" for crate in lint),
        "desktop": desktop,
        "fmt": changed("rustfmt.toml", "crates/") or engine,
        "mac": changed("macos/"),
        "android": ffi or changed("android/"),
        "windows": app or bridge or updates,
        # The engine's Windows-specific reads and path handling live here.
        "win_engine": changed("crates/engine/src/files.rs"),
        "win_dll": (app or bridge) and not full,
        "win_native": native,
        "win_bridge": bridge,
        "win_app": app,
        "win_updates": updates,
        "win_package": package,
    }


if __name__ == "__main__":
    files = os.fsdecode(sys.stdin.buffer.read()).split("\0")
    print("checks=" + json.dumps(checks(files, full="--all" in sys.argv)))
