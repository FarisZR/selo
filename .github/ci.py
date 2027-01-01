"""Choose checks for the source files affected by this push or pull request."""
import json
import os
import subprocess
from pathlib import Path


def checks(paths, full=False):
    paths = [p for p in paths if not p.endswith((".md", "/.gitignore")) and not p.startswith("docs/")]

    def changed(*prefixes):
        return full or any(p.startswith(prefixes) for p in paths)

    engine = changed("crates/engine/", "Cargo.toml", "Cargo.lock", ".cargo/", "rust-toolchain")
    translations = changed("locales/")
    cli = translations or changed("crates/commands/", "crates/selo/", "tests/cli.py", "tests/media.py")
    ffi = changed("crates/ffi/")
    desktop = translations or changed("linux/", "tests/flatpak", "tests/plasma.sh", ".github/actions/linux/")
    native = changed("windows/native/")

    ios = []
    if changed("ios/Tests/", "ios/test.sh", "ios/native.sh", "ios/Shared/Events.swift",
               "ios/Shared/Session.swift", "ios/Shared/History.swift", "ios/Shared/Status.swift", "ios/Shared/Outbox.swift"):
        ios.append("ubuntu-latest")
    if translations or changed("ios/App/", "ios/Share/", "ios/Shared/", "ios/project.yml", "ios/Selo.entitlements",
               "ios/native.sh", "ios/simulator.sh"):
        ios.append("macos-26")

    lint = []
    if engine:
        lint.append("selo-engine")
    if engine or cli:
        lint.extend(["selo", "selo-commands"])
    if engine or ffi:
        lint.append("selo-ffi")
    if native:
        lint.append("selo-windows")

    package = changed("windows/build.ps1", "windows/Selo.iss", "windows/tests/Smoke.ps1")
    bridge = native or changed("windows/app/Engine.cs") or any(
        p.startswith("windows/tests/") and p != "windows/tests/Smoke.ps1" for p in paths
    )
    app = native or package or translations or changed("windows/app/", "windows/updates/")
    updates = package or changed("windows/sign/", "windows/updates/", "windows/app/Updates.cs")

    return {
        "engine": engine,
        "cli": cli,
        "lint": " ".join(f"-p {crate}" for crate in lint),
        "desktop": desktop,
        "fmt": changed("rustfmt.toml", "crates/") or engine or native,
        "mac": translations or changed("macos/", "ios/Shared/Status.swift"),
        "ios": ios or None,
        "apple": changed("ios/package.sh", "ios/sideload.yml", "ios/project.yml", "macos/package.sh",
                         "ios/App/Crash", "ios/Tests/CheckCrashes.swift", "ios/Tests/check-symbols.sh",
                         "ios/native.sh", "macos/native.sh",
                         "macos/build.sh", "macos/release.py", "macos/sparkle.", "macos/App/Updates.swift",
                         "macos/Tests/check_update.py", "macos/Tests/test_release.py",
                         ".github/actions/xcodegen/", ".github/workflows/apple.yml",
                         ".github/workflows/release.yml"),
        "android": ffi or translations or changed("android/"),
        "listing": changed("store-assets/"),
        "windows": app or bridge or updates,
        # The engine's Windows-specific reads and path handling live here.
        "win_engine": changed("crates/engine/src/files.rs"),
        "win_dll": (app or bridge) and not package,
        "win_native": native,
        "win_bridge": bridge,
        "win_app": app,
        "win_updates": updates,
        "win_package": package,
    }


def changed_paths(start, end):
    # A push can span more commits than the shallow checkout contains.
    if subprocess.call(["git", "cat-file", "-e", start]):
        subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", start], check=True)
    files = subprocess.check_output(["git", "diff", "--name-only", "--no-renames", "-z", start, end])
    return set(os.fsdecode(files).split("\0")) - {""}


def affected(event):
    before = event.get("before")
    pr = event.get("pull_request")
    if not pr:
        if before == "0" * 40:
            before = subprocess.check_output(["git", "mktree"], input=b"").decode().strip()
        return changed_paths(before, "HEAD")

    # Compare the test merge with its first parent to exclude changes from main.
    paths = changed_paths(pr["base"]["sha"], "HEAD")
    if event["action"] == "synchronize" and before:
        endpoint = f'repos/{os.environ["GITHUB_REPOSITORY"]}/actions/runs?head_sha={before}&status=success'
        try:
            runs = json.loads(subprocess.check_output(["gh", "api", endpoint]))["workflow_runs"]
            passed = {(run["event"], run["path"]) for run in runs
                      if any(item["number"] == pr["number"] for item in run["pull_requests"])}
            ci = ("pull_request", ".github/workflows/native.yml") in passed
            # The manual walkthrough also builds the app and runs the Swift tests.
            if ci or ("workflow_dispatch", ".github/workflows/ios.yml") in passed:
                delta = changed_paths(before, pr["head"]["sha"])
                if ci and not delta.intersection({".github/ci.py", ".github/workflows/native.yml"}):
                    paths &= delta
                else:
                    paths -= {p for p in paths - delta if p.startswith("ios/")}
        except subprocess.CalledProcessError:
            print("Previous run unavailable. Checking the full pull request.")
    return paths


if __name__ == "__main__":
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    full = os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch"
    selected = checks([] if full else affected(event), full=full)
    print(", ".join(name for name, run in selected.items() if run) or "No build needed")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print("checks=" + json.dumps(selected), file=output)
