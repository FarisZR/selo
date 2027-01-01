pragma ComponentBehavior: Bound

import QtQuick
import org.kde.plasma.workspace.dbus as DBus

Item {
    id: root

    readonly property string service: "io.github.fariszr.Selo"
    readonly property string path: "/io/github/fariszr/Selo"
    readonly property string iface: "io.github.fariszr.Selo1"
    readonly property bool online: watcher.registered
    readonly property bool syncClipboard: online && settings.properties.ClipboardSync === true
    onSyncClipboardChanged: lastRemote = ""
    property var devices: []
    property var lastSeen: ({})
    property var rings: ({})
    // By device: percent, and whether it is charging.
    property var batteries: ({})
    readonly property alias transfers: running
    property string error: ""

    function call(member, signature, args, done, failed) {
        if (!online)
            return;
        DBus.SessionBus.asyncCall({
            service, path, iface, member, signature, arguments: args
        }, reply => {
            if (online && done)
                done(reply.value);
        }, failed ?? (reply => root.error = reply.error.message));
    }

    function refreshDevices() {
        call("ListDevices", "()", [], rows => {
            const next = rows.map(row => ({
                id: String(row[0]), name: String(row[1]), kind: String(row[2]), connected: row[3],
                receives: Array.from(row[4], String)
            }));
            // A new list replaces the row under the pointer, and a battery is no reason to.
            if (JSON.stringify(next) !== JSON.stringify(devices))
                devices = next;
        });
        call("DeviceRings", "()", [], reply => {
            const found = {};
            for (const id in reply)
                found[id] = { on: reply[id][0], failed: reply[id][1], note: String(reply[id][2]) };
            rings = found;
        }, () => rings = {});
        // Older services may not provide these.
        call("DeviceLastSeen", "()", [], found => lastSeen = found, () => lastSeen = {});
        call("DeviceBatteries", "()", [], found => batteries = found, () => batteries = {});
    }

    function takes(id, name) {
        return devices.some(d => d.id === id && d.receives.includes(name));
    }

    readonly property var fileTargets: devices.filter(d => d.receives.includes("file")).map(d => d.id)

    function send(ids, urls) {
        const files = Array.from(urls, url => String(url));
        if (!files.length || files.some(url => !url.startsWith("file:///"))) {
            error = i18n("Only local files can be sent");
            return;
        }
        error = "";
        call("SendMany", "(asas)", [ids, files]);
    }

    ListModel { id: running }

    function updateTransfer(t) {
        const id = String(t.id);
        let index = 0;
        while (index < running.count && running.get(index).transferId !== id)
            ++index;
        const phase = String(t.phase);
        if (!["waiting", "connecting", "active"].includes(phase)) {
            if (index < running.count)
                running.remove(index);
            return;
        }
        running.set(index, {
            transferId: id, title: String(t.title), device: String(t["device-name"]),
            phase, incoming: t.incoming, total: Number(t.total), done: Number(t.done),
            bytesPerSecond: Number(t["bytes-per-second"] ?? 0),
            secondsRemaining: Number(t["seconds-remaining"] ?? 0)
        });
    }

    DBus.DBusServiceWatcher {
        id: watcher
        busType: DBus.BusType.Session
        watchedService: root.service
        onRegisteredChanged: {
            running.clear();
            root.devices = [];
            root.lastSeen = {};
            root.batteries = {};
            root.rings = {};
            root.error = "";
            if (registered) {
                root.refreshDevices();
                // Klipper only offers copied text here. The service handles
                // images, except in an X11 session.
                root.call("UseWaylandClipboard", "()", [], null, () => {});
                root.call("ListTransfers", "()", [], rows => rows.forEach(t => root.updateTransfer(t)));
            }
        }
    }

    DBus.Properties {
        id: settings
        busType: DBus.BusType.Session
        service: root.online ? root.service : ""
        path: root.path
        iface: root.iface
    }

    DBus.SignalWatcher {
        busType: DBus.BusType.Session
        service: root.service
        path: root.path
        iface: root.iface
        function dbusDevicesChanged() { root.refreshDevices(); }
        function dbusTransferChanged(transfer) { root.updateTransfer(transfer); }
        function dbusClipboardReceived(id, name, text, timestamp) {
            if (root.syncClipboard)
                root.copy(String(text));
        }
        function dbusCopyRequested(text) { root.copy(String(text)); }
    }

    // Klipper owns the clipboard even when the panel has no Wayland focus.
    property string lastRemote: ""
    function copy(text) {
        lastRemote = syncClipboard ? text : "";
        DBus.SessionBus.asyncCall({
            service: "org.kde.klipper", path: "/klipper", iface: "org.kde.klipper.klipper",
            member: "setClipboardContents", signature: "(s)", arguments: [text]
        }, () => {}, reply => root.error = reply.error.message);
    }

    function copied(text) {
        const echo = text === lastRemote;
        lastRemote = "";
        if (syncClipboard && text && !echo && devices.some(d => d.receives.includes("clipboard")) && text.length <= 256 * 1024
            && !/^selo:\/\/(pair|receive)\//.test(text.trim()))
            call("PushClipboard", "(sb)", [text, false]);
    }
}
