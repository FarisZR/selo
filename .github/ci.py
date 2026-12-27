"""Choose checks for the source files affected by this push or pull request."""
import json
import os
import subprocess
from pathlib import Path


def checks(paths):
    jobs = set()
    for path in paths:
        if path.endswith((".md", "/.gitignore")):
            continue
        cargo = path in ("Cargo.toml", "Cargo.lock")
        if cargo or path.startswith("crates/") or path == "rustfmt.toml":
            jobs.add("rust")
        if cargo or path.startswith("crates/engine/"):
            jobs.add("engine")
        if cargo or path.startswith(("android/", "crates/ffi/")):
            jobs.add("android")
        if path.startswith(("linux/", ".github/actions/linux/", "tests/flatpak", "tests/plasma",
                            "crates/selo/", "crates/commands/")):
            jobs.add("linux")
        if path.startswith(("ios/App/", "ios/Share/", "ios/Shared/")) or path in (
            "ios/native.sh", "ios/simulator.sh", "ios/project.yml", "ios/Selo.entitlements"
        ):
            jobs.add("ios")
        if path.startswith("ios/Tests/") or path in (
            "ios/test.sh", "ios/native.sh", "ios/Shared/Events.swift", "ios/Shared/History.swift",
            "ios/Shared/Outbox.swift", "ios/Shared/Session.swift"
        ):
            jobs.add("swift")
    selected = {}
    if "rust" in jobs:
        selected["rust"] = ["ubuntu-latest"]
        if "engine" in jobs:
            selected["rust"] += ["macos-latest", "windows-latest"]
    if "ios" in jobs or "swift" in jobs:
        selected["ios"] = [runner for job, runner in (("swift", "ubuntu-latest"), ("ios", "macos-26"))
                           if job in jobs]
    for platform in ("android", "linux"):
        if platform in jobs:
            selected[platform] = True
    return selected


def comparison(event):
    before = event.get("before")
    pr = event.get("pull_request")
    if not pr:
        if before == "0" * 40:
            before = subprocess.check_output(["git", "mktree"], input=b"").decode().strip()
        elif subprocess.call(["git", "cat-file", "-e", before]):
            # One push can contain more commits than the shallow checkout.
            subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", before], check=True)
        return before, "HEAD"

    # A PR path filter sees the whole branch on every push. Reuse a green
    # run only for the same PR and base, so a failure or rebase gets retested.
    base = pr["base"]["sha"]
    if event["action"] == "synchronize" and before:
        endpoint = (f'repos/{os.environ["GITHUB_REPOSITORY"]}/actions/workflows/native.yml/runs'
                    f'?event=pull_request&head_sha={before}&status=success')
        try:
            runs = json.loads(subprocess.check_output(["gh", "api", endpoint]))["workflow_runs"]
            if any(item["number"] == pr["number"] and item["base"]["sha"] == base
                   for run in runs for item in run["pull_requests"]):
                subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", before], check=True)
                return before, pr["head"]["sha"]
        except subprocess.CalledProcessError:
            print("Previous run unavailable. Checking the full pull request.")
    return base, "HEAD"


if __name__ == "__main__":
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    start, end = comparison(event)
    files = subprocess.check_output(["git", "diff", "--name-only", "--no-renames", "-z", start, end])
    jobs = checks(os.fsdecode(files).split("\0"))
    print(f"{start}..{end} — {', '.join(jobs) or 'no build needed'}")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        for name, value in jobs.items():
            print(f"{name}={json.dumps(value)}", file=output)
