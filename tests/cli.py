"""Run the desktop CLI against two isolated Linux services."""

import json
import os
from pathlib import Path
import selectors
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager


@contextmanager
def process(*args, env):
    with subprocess.Popen(args, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()


@contextmanager
def device(root, name):
    home = root / name
    home.mkdir(mode=0o700)
    # Records links instead of opening them. Only the phone has a display.
    browser = home / "bin/xdg-open"
    browser.parent.mkdir()
    browser.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" >> "{home}/opened"\n')
    browser.chmod(0o755)
    # Without service files, the bus cannot start the portal of a real desktop.
    config = home / "bus.conf"
    config.write_text("""<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
        <policy context="default"><allow send_destination="*" eavesdrop="true"/>
        <allow eavesdrop="true"/><allow own="*"/></policy></busconfig>""")
    env = dict(os.environ, HOME=str(home), XDG_RUNTIME_DIR=str(home),
               XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"),
               SELO_DOWNLOAD_DIR=str(home / "received"), WAYLAND_DISPLAY="",
               DISPLAY=":selo-test" if name == "Phone" else "",
               PATH=f"{browser.parent}:{os.environ['PATH']}")
    with process("dbus-daemon", f"--config-file={config}", "--nofork", "--print-address=1", env=env) as bus:
        env["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().decode().strip()
        with process(BINARY, "daemon", env=env) as daemon:
            def cli(*args, data=None):
                return subprocess.check_output([BINARY, *args], env=env, timeout=30, input=data).decode()

            for _ in range(100):
                if subprocess.run([BINARY, "devices", "--json"], env=env, capture_output=True).returncode == 0:
                    break
                if daemon.poll() is not None:
                    raise RuntimeError("Selo failed to start")
                time.sleep(0.1)
            # Read after writing in the same process, before cached D-Bus signals arrive.
            assert f"Device: {name}" in cli("config", "--name", name)
            cli("config", "--notifications", "off")
            changed = cli("config", "--calls", "off")
            assert "Calls: off" in changed and "Notifications: off" in changed
            cli("config", "--notifications", "on")
            assert "Calls: on" in cli("config", "--calls", "on")
            yield cli, env


def link(invitation):
    with selectors.DefaultSelector() as selector:
        selector.register(invitation.stdout, selectors.EVENT_READ)
        assert selector.select(timeout=30), "No invitation"
        invitation.stdout.readline()  # Usage hint
        url = invitation.stdout.readline().decode().strip()
        assert url.startswith("selo://")
        return url


def check(root):
    with device(root, "Laptop") as (send, laptop):
        with device(root, "Phone") as (phone, env):
            with process(BINARY, "pair", env=env) as invite:
                send("pair", link(invite))
                assert invite.wait(timeout=30) == 0

            peer, = json.loads(send("devices", "--json"))
            assert peer["name"] == "Phone"
            assert {"file", "text", "clipboard"} <= set(peer["receives"])
            assert "ring" not in peer["receives"]
            receipt = json.loads(send("text", "-d", peer["id"], "-d", "ph", "--json", data=b"Private text"))
            assert receipt["status"] == "done" and len(receipt["ids"]) == 1
            refused = subprocess.run([BINARY, "ring", "Phone"], env=laptop, capture_output=True, text=True, timeout=30)
            assert refused.returncode == 1 and refused.stderr == "Phone can’t ring right now\n", refused
            history = send("transfers", "--json")
            assert "Private text" not in history
            row, = json.loads(history)
            assert row["phase"] == "done" and row["id"] == receipt["ids"][0]
            assert json.loads(phone("transfers", "--json"))[0]["incoming"]

            report = root / "report.txt"
            report.write_text("Contents")
            assert "Sent to Phone" in send("send", "--all", report)
            assert (root / "Phone/received/report.txt").read_text() == "Contents"
            with process(BINARY, "receive", env=env) as invite:
                receipt = json.loads(send("send-once", link(invite), "--text", "https://example.com/guest", "--json"))
                assert receipt["status"] == "done"
                assert invite.wait(timeout=30) == 0
                assert invite.stdout.read().strip() == b"https://example.com/guest"

            # A shared link opens once. Copied links, other text and guests do not open anything.
            send("clip", "-d", "Phone", "https://example.com/copied")
            send("text", "-d", "Phone", "See https://example.com/quoted")
            send("text", "-d", "Phone", "https://example.com/shared")
            phone("text", "-d", "Laptop", "https://example.com/no-display")
            opened = root / "Phone/opened"
            for _ in range(100):
                if opened.exists():
                    break
                time.sleep(0.1)
            time.sleep(1)
            assert opened.read_text() == "https://example.com/shared\n"
            assert not (root / "Laptop/opened").exists()

            # Both sides forget each other, and can pair again.
            assert phone("leave") == "This device left your network\n"
            assert json.loads(phone("devices", "--json")) == json.loads(send("devices", "--json")) == []
            with process(BINARY, "pair", env=env) as invite:
                send("pair", link(invite))
                assert invite.wait(timeout=30) == 0

        queued = json.loads(send("text", "--background", "--json", "Offline"))
        assert queued["status"] == "queued"
        transfer, = queued["ids"]
        assert json.loads(send("cancel", "--json", transfer)) == {"id": transfer}
        send("leave", "--anyway")
        assert json.loads(send("devices", "--json")) == []


if __name__ == "__main__":
    BINARY = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory))
    print("Linux CLI smoke test passed")
