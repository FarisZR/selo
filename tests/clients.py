"""Exercise the same Selo events on two Android emulators and a Linux daemon.

Run in a disposable three-device mesh, with Selo installed, paired, and
notification access, call detection and all sharing options enabled. The
emulators must use English. The daemon must run on this session bus. This
sends test files, changes clipboards and simulates calls on the emulators.
"""
import argparse
import json
import re
import subprocess
import time
import uuid
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

APP = "io.github.fariszr.selo"
BUS = "io.github.fariszr.Selo"
OBJECT = "/io/github/fariszr/Selo"


def wait(description, check, seconds=25):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if result := check():
            return result
        time.sleep(0.4)
    raise AssertionError(f"Timed out waiting for {description}")


def bus(method, *args):
    result = subprocess.check_output([
        "busctl", "--user", "--json=short", "call", BUS, OBJECT, BUS + "1", method, *args,
    ])
    if result:
        return json.loads(result)["data"]


class Android:
    def __init__(self, serial):
        self.serial = serial
        if not re.fullmatch("emulator-[0-9]+", serial) or self.shell("getprop ro.kernel.qemu") != "1":
            raise ValueError("Use two disposable Android emulators")

    def adb(self, *args, data=None):
        output = subprocess.check_output(
            ["adb", "-s", self.serial, *args], input=data, timeout=20
        ).decode().strip()
        if args[0] == "emu" and not output.endswith("OK"):
            raise RuntimeError(f"Emulator console failed on {self.serial}: {output}")
        return output

    def shell(self, command):
        return self.adb("shell", command)

    def open(self):
        self.shell(f"am start -W -f 0x10008000 -n {APP}/.MainActivity")

    def ui(self):
        raw = self.adb("exec-out", "uiautomator", "dump", "/dev/tty")
        return ElementTree.fromstring(raw.split("</hierarchy>")[0] + "</hierarchy>")

    def tap(self, label):
        def find():
            for node in self.ui().iter():
                if label in (node.get("text"), node.get("content-desc")):
                    return node.get("bounds")
        bounds = wait(f"{self.serial} to show {label}", find)
        x, y, right, bottom = map(int, re.findall(r"\d+", bounds))
        self.shell(f"input tap {(x + right) // 2} {(y + bottom) // 2}")
        time.sleep(0.6)

    def share(self, extras):
        self.shell(f"am start -W -n {APP}/.ShareActivity -a android.intent.action.SEND -t text/plain {extras}")
        self.tap("All devices")

    def file(self, name, content):
        downloads = "content://media/external/downloads"
        self.shell(f"content insert --uri {downloads} --bind _display_name:s:{name} "
                   "--bind mime_type:s:text/plain --bind relative_path:s:Download/")
        rows = self.shell(f"content query --uri {downloads} --projection _id:_display_name")
        row_id = re.search(r"_id=(\d+), _display_name=" + re.escape(name), rows)[1]
        uri = f"{downloads}/{row_id}"
        self.adb("shell", "-T", "content", "write", "--uri", uri, data=content)
        self.share(f"-d {uri} --eu android.intent.extra.STREAM {uri} --grant-read-uri-permission")

    def notifications(self):
        return self.shell("cmd notification list")

    def mirrored(self, key):
        for line in self.notifications().splitlines():
            if f"|{APP}|" in line and f"|{key}|" in line:
                return line.split("|")[3]

    def picker(self, peer):
        for label in (f"More options for {peer}", "Sharing", "Choose notification apps"):
            self.tap(label)

    def paste(self, peer, expected):
        self.picker(peer)
        self.tap("Search apps")
        self.shell("input keyevent PASTE")
        wait("pasted Android clipboard", lambda: any(n.get("text") == expected for n in self.ui().iter()))
        # Back closes the whole sheet on tablets with a hardware keyboard.
        self.tap("Done")

    def post(self):
        tag = "Selo" + uuid.uuid4().hex[:10]
        self.shell(f"cmd notification post -t {tag} {tag} {tag}")
        return wait("original notification", lambda: next(
            (k for k in self.notifications().splitlines() if tag in k), None))

    def check_text(self, text):
        wait("Android text", lambda: any(n.get("text") == text for n in self.ui().iter()))

    def check_file(self, filename, content):
        path = "/sdcard/Download/" + filename
        wait("Android file", lambda: self.shell(f"test -f {path} && echo yes || true"))
        assert subprocess.check_output(["adb", "-s", self.serial, "exec-out", "cat", path]) == content


def received(signals, key):
    return any("NotificationReceived" in line and key in line for line in signals.read_text().splitlines())


def filters(sender, receiver, name, desktop, signals):
    sender.open()
    receiver.open()
    sender.picker(desktop)
    sender.tap("Search apps")
    sender.shell("input text Shell")
    sender.shell("input keyevent ENTER")
    receiver.picker(name)
    receiver.tap("Receive")
    app = "com.android.shell"
    sender.tap(app)
    try:
        outbound = sender.post()
        wait("delivery only to Android", lambda: receiver.mirrored(outbound))
    finally:
        sender.tap(app)
    receiver.tap(app)
    try:
        inbound = sender.post()
        wait("delivery only to Linux", lambda: received(signals, inbound))
    finally:
        receiver.tap(app)
    enabled = sender.post()
    wait("delivery after unmuting", lambda: received(signals, enabled) and receiver.mirrored(enabled))
    assert not received(signals, outbound), "sender leaked a blocked app to Linux"
    assert not receiver.mirrored(inbound), "Android displayed a blocked app"
    print("  per-device send and receive filters passed", flush=True)


def from_linux(phones, desktop, directory):
    print("Linux → both Android devices", flush=True)
    for phone in phones:
        phone.open()
    devices = [row[0] for row in bus("ListDevices")[0]]
    token = "Selo" + uuid.uuid4().hex[:10]
    bus("PushClipboard", "sb", token, "true")
    for phone in phones:
        phone.paste(desktop, token)
    text = token + "Text"
    file = Path(directory) / (token + ".txt")
    file.write_bytes((token + " • desktop\n").encode())
    bus("SendTextMany", "ass", "2", *devices, text)
    bus("SendMany", "asas", "2", *devices, "1", str(file))
    for phone in phones:
        phone.check_text(text)
        phone.check_file(file.name, file.read_bytes())
    print("  clipboard, text and file passed", flush=True)


def transfer(peer, value):
    for raw in bus("ListTransfers")[0]:
        t = {k: v["data"] for k, v in raw.items()}
        if (t["device"] == peer and t["incoming"] and t["phase"] == "done"
                and value in (t["text"], t["title"])):
            return t


def background(phones, directory):
    print("Background delivery with both apps closed", flush=True)
    for phone in phones:
        phone.open()
        phone.shell("input keyevent HOME")

    def idle(phone):
        services = phone.shell(f"dumpsys activity services {APP}")
        return (".ConnectionService" in services and ".TransferService" not in services
                and f"|{APP}|1005|" in phone.notifications())

    def no_locks(phone):
        locks = phone.shell("dumpsys power | grep PARTIAL_WAKE_LOCK || true")
        return "selo:burst" not in locks and "selo:transfer" not in locks

    def connected():
        devices = bus("ListDevices")[0]
        return len(devices) == 2 and all(row[3] for row in devices)

    wait("quiet connection services", lambda: all(map(idle, phones)), 60)
    wait("persistent links", connected, 45)
    # Outlast both the short disconnect grace and the transfer service's linger.
    time.sleep(12)
    assert connected(), "a phone disconnected after leaving the app"
    assert all(idle(phone) and no_locks(phone) for phone in phones)
    a, b = phones
    for sender, receiver in ((a, b), (b, a)):
        key = sender.post()
        peer = wait("background notification", lambda: receiver.mirrored(key))
        bus("DismissNotification", "ss", peer, key)
        wait("background dismissal", lambda: all(key not in p.notifications() for p in phones))
    file = Path(directory) / ("Background" + uuid.uuid4().hex[:10] + ".txt")
    file.write_bytes(b"background delivery\n")
    devices = [row[0] for row in bus("ListDevices")[0]]
    bus("SendMany", "asas", "2", *devices, "1", str(file))
    for phone in phones:
        phone.check_file(file.name, file.read_bytes())
    wait("idle after transfers", lambda: all(idle(p) and no_locks(p) for p in phones), 60)
    assert connected()
    print("  persistent links, notifications, dismissals and files passed", flush=True)


def exercise(sender, receiver, signals):
    print(f"{sender.serial} → {receiver.serial} and Linux", flush=True)
    sender.open()
    receiver.open()
    prefix = "Selo" + uuid.uuid4().hex[:10]
    key = sender.post()
    wait("Linux notification", lambda: received(signals, key))
    peer = wait("Android notification", lambda: receiver.mirrored(key))
    name = next(name for device, name, _, _ in bus("ListDevices")[0] if device == peer)
    bus("DismissNotification", "ss", peer, key)
    wait("dismissal on sender and other Android", lambda: all(
        key not in phone.notifications() for phone in (sender, receiver)))
    print("  notification and dismissal passed", flush=True)

    clip = prefix + "Clip"
    sender.shell(f"am start -W -n {APP}/.ProcessTextClipboardActivity "
                 f"-a android.intent.action.PROCESS_TEXT -t text/plain --es android.intent.extra.PROCESS_TEXT {clip}")
    wait("Linux clipboard", lambda: bus("GetClipboard")[:2] == [clip, name])
    receiver.paste(name, clip)
    assert bus("GetClipboard")[:2] == [clip, name], "stale clipboard after focus change"
    print("  clipboard passed", flush=True)

    text = prefix + "Text"
    sender.share(f"--es android.intent.extra.TEXT {text}")
    wait("Linux text", lambda: transfer(peer, text))
    receiver.check_text(text)
    filename = prefix + ".txt"
    content = (prefix + " • file\n").encode()
    sender.file(filename, content)
    saved = wait("Linux file", lambda: transfer(peer, filename))
    assert Path(saved["saved"][0]).read_bytes() == content
    receiver.check_file(filename, content)
    print("  text and file passed", flush=True)

    offset = signals.stat().st_size

    def phases():
        calls = signals.read_bytes()[offset:].decode().splitlines()
        return [line.split("'")[-2] for line in calls if "CallReceived" in line and peer in line]

    def ringing():
        return f"|{peer}|gsm:" in receiver.notifications()

    number = "5550101"
    sender.adb("emu", "gsm", "call", number)
    try:
        wait("ring on both receivers", lambda: phases() == ["ringing"] and ringing())
        sender.adb("emu", "gsm", "accept", number)
        wait("answer on both receivers", lambda: phases() == ["ringing", "talking"] and not ringing())
    finally:
        sender.adb("emu", "gsm", "cancel", number)
    wait("call end", lambda: "ended" in phases())
    time.sleep(2)
    assert phases() == ["ringing", "talking", "ended"] and not ringing(), phases()
    print("  call phases passed", flush=True)
    return name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phones", nargs=2, type=Android)
    parser.add_argument("--background", action="store_true",
                        help="also test background connections on Wi-Fi")
    args = parser.parse_args()
    a, b = args.phones
    if a.serial == b.serial or len(bus("ListDevices")[0]) != 2:
        parser.error("Use a test daemon paired with exactly two different emulators")
    desktop = json.loads(subprocess.check_output([
        "busctl", "--user", "--json=short", "get-property", BUS, OBJECT, BUS + "1", "DeviceName",
    ]))["data"]
    with TemporaryDirectory() as directory:
        signals = Path(directory) / "signals"
        with signals.open("w") as output, subprocess.Popen([
            "gdbus", "monitor", "--session", "--dest", BUS, "--object-path", OBJECT,
        ], stdout=output) as monitor:
            try:
                wait("D-Bus monitor", lambda: signals.stat().st_size)
                name = exercise(a, b, signals)
                exercise(b, a, signals)
                from_linux(args.phones, desktop, directory)
                filters(a, b, name, desktop, signals)
                if args.background:
                    background(args.phones, directory)
            finally:
                monitor.terminate()


if __name__ == "__main__":
    main()
