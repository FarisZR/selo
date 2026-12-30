"""Control a player on one Linux service from the desktop of another."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import cli

PLAYER = "org.mpris.MediaPlayer2.Player"
PREFIX = "org.mpris.MediaPlayer2."
OBJECT = "/org/mpris/MediaPlayer2"

# Keeps to what a browser does: no property for what it cannot do, and one
# signal for each of several changes.
FAKE = """
import sys, time
from gi.repository import Gio, GLib

name, title = sys.argv[1:]
state = {'PlaybackStatus': GLib.Variant('s', 'Playing'), 'Rate': GLib.Variant('d', 1.0),
         'Position': GLib.Variant('x', 60_000_000)}
for key in ('CanControl', 'CanPlay', 'CanPause', 'CanGoNext', 'CanSeek'):
    state[key] = GLib.Variant('b', True)

def track(title):
    state['Metadata'] = GLib.Variant('a{sv}', {
        'mpris:trackid': GLib.Variant('o', '/track/1'), 'mpris:length': GLib.Variant('x', 600_000_000),
        'xesam:title': GLib.Variant('s', title), 'xesam:artist': GLib.Variant('as', ['One', 'Two'])})

def changed(*keys):
    for key in keys:
        bus.emit_signal(None, PATH, 'org.freedesktop.DBus.Properties', 'PropertiesChanged',
                        GLib.Variant('(sa{sv}as)', (PLAYER, {key: state[key]}, [])))

def call(_bus, _sender, _path, interface, method, args, reply):
    print(method, *args.unpack(), flush=True)
    if method == 'GetAll':
        root = {'Identity': GLib.Variant('s', 'Browser')}
        return reply.return_value(GLib.Variant('(a{sv})', (state if args[0] == PLAYER else root,)))
    if method in ('Play', 'Pause'):
        state['PlaybackStatus'] = GLib.Variant('s', 'Playing' if method == 'Play' else 'Paused')
        changed('PlaybackStatus')
    elif method == 'Next':
        track('Next video')
        changed('Metadata')
    elif method == 'SetPosition':
        state['Position'] = GLib.Variant('x', args[1])
        bus.emit_signal(None, PATH, PLAYER, 'Seeked', GLib.Variant('(x)', (args[1],)))
    reply.return_value(None)

PLAYER, PATH = 'org.mpris.MediaPlayer2.Player', '/org/mpris/MediaPlayer2'
XML = '''<node><interface name="org.freedesktop.DBus.Properties"><method name="GetAll">
<arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method></interface>
<interface name="org.mpris.MediaPlayer2.Player"><method name="Play"/><method name="Pause"/>
<method name="Next"/><method name="SetPosition"><arg type="o" direction="in"/>
<arg type="x" direction="in"/></method></interface></node>'''
track(title)
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
for interface in Gio.DBusNodeInfo.new_for_xml(XML).interfaces:
    bus.register_object(PATH, interface, call)
Gio.bus_own_name_on_connection(bus, 'org.mpris.MediaPlayer2.' + name, 0, None, None)
GLib.MainLoop().run()
"""


def wait(description, check, seconds=20):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if (result := check()) is not None:
            return result
        time.sleep(0.1)
    raise AssertionError(f"Timed out waiting for {description}")


def busctl(env, *args):
    result = subprocess.run(["busctl", f"--address={env['DBUS_SESSION_BUS_ADDRESS']}", "--json=short", *args],
                            env=env, capture_output=True, text=True, timeout=20)
    return json.loads(result.stdout or "null") if result.returncode == 0 else None


def remote(env):
    names = busctl(env, "list") or []
    return next((n["name"] for n in names if n["name"].startswith(PREFIX + "selo.")), None)


def state(env, player):
    reply = busctl(env, "call", player, OBJECT, "org.freedesktop.DBus.Properties", "GetAll", "s", PLAYER)
    return {key: value["data"] for key, value in reply["data"][0].items()} if reply else {}


def is_state(env, player, key, wanted):
    return state(env, player).get(key) == wanted or None


def press(env, player, method, *args):
    subprocess.run(["busctl", f"--address={env['DBUS_SESSION_BUS_ADDRESS']}", "call", player, OBJECT, PLAYER, method, *args],
                   env=env, check=True, timeout=20)


def check(root):
    sessions = root / "share/wayland-sessions"
    sessions.mkdir(parents=True)
    (sessions / "test.desktop").touch()
    os.environ["XDG_DATA_DIRS"] = str(root / "share")
    with cli.device(root, "Laptop") as (laptop, here), cli.device(root, "Tablet") as (tablet, there):
        with cli.process(cli.BINARY, "pair", env=there) as invite:
            laptop("pair", cli.link(invite))
            assert invite.wait(timeout=30) == 0

        def play(name, title, log, env=there):
            return subprocess.Popen([sys.executable, "-W", "ignore", "-c", FAKE, name, title], env=env, stdout=log)

        def connection():
            return next((n["connection"] for n in busctl(here, "list") or [] if n["name"] == player), None)

        with open(root / "video", "w+") as video_log, open(root / "music", "w+") as music_log:
            video = play("browser", "A video", video_log)
            music = local = None
            try:
                player = wait("the video on the laptop", lambda: remote(here))
                assert remote(there) is None, "The laptop sent the video back"
                shown = state(here, player)
                track = {key: value["data"] for key, value in shown["Metadata"].items()}
                assert track["xesam:title"] == "A video" and track["xesam:artist"] == ["One, Two"], track
                assert track["mpris:length"] == 600_000_000
                assert 60_000_000 <= shown["Position"] < 90_000_000, shown
                assert shown["CanGoNext"] and not shown["CanGoPrevious"]
                name = busctl(here, "get-property", player, OBJECT, "org.mpris.MediaPlayer2", "Identity")
                assert name["data"] == "Browser · Tablet", name

                press(here, player, "PlayPause")
                wait("a pause", lambda: is_state(here, player, "PlaybackStatus", "Paused"))
                press(here, player, "PlayPause")
                wait("playing again", lambda: is_state(here, player, "PlaybackStatus", "Playing"))
                press(here, player, "Next")
                wait("the next video", lambda: state(here, player)["Metadata"]["xesam:title"]["data"]
                     == "Next video" or None)
                press(here, player, "SetPosition", "ox", "/any", "300000000")
                wait("a new position", lambda: state(here, player)["Position"] >= 300_000_000 or None)

                # The one that started last comes first, then the other one.
                music = play("music", "A song", music_log)
                wait("the song", lambda: state(here, player)["Metadata"]["xesam:title"]["data"]
                     == "A song" or None)
                press(here, player, "Pause")
                wait("the video behind it", lambda: state(here, player)["Metadata"]["xesam:title"]["data"]
                     == "Next video" or None)
                # With both quiet, it goes on with the one that paused last.
                press(here, player, "Pause")
                wait("a pause of both", lambda: is_state(here, player, "PlaybackStatus", "Paused"))
                assert state(here, player)["Metadata"]["xesam:title"]["data"] == "Next video"
                press(here, player, "Play")
                wait("the video going on", lambda: is_state(here, player, "PlaybackStatus", "Playing"))

                # What plays on the laptop goes first: the video steps back behind it,
                # and away once it is paused, until it plays again.
                before = connection()
                local = play("local", "Here", subprocess.DEVNULL, here)
                wait("the video behind the laptop's own player",
                     lambda: (now := connection()) and now != before or None)
                press(here, player, "Pause")
                wait("the paused video to go", lambda: remote(here) is None or None)
                press(here, PREFIX + "local", "Pause")
                time.sleep(1)
                assert remote(here) is None, "The paused video is in the way of the laptop's own player"
                press(there, PREFIX + "browser", "Play")
                wait("the video again", lambda: remote(here))
                local.terminate()
                local.wait()

                # Switched off for one device, it can neither see nor press anything.
                assert "Media: off" in tablet("config", "-d", "Laptop", "--media", "off")
                wait("nothing to show", lambda: remote(here) is None or None)
                assert "Media: on" in tablet("config", "-d", "Laptop", "--media", "on")
                wait("the video again", lambda: remote(here))
            finally:
                video.terminate()
                if local:
                    local.terminate()
                if music:
                    music.terminate()
            wait("the end of the players", lambda: remote(here) is None or None)
            music_log.seek(0)
            pressed = [line.strip() for line in music_log if not line.startswith("GetAll")]
            assert pressed == ["Pause"], pressed


if __name__ == "__main__":
    cli.BINARY = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory))
    print("Media control test passed")
