import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

import {tr} from './i18n.js';
export const BUS_NAME = 'io.github.fariszr.Selo';
export const OBJECT_PATH = '/io/github/fariszr/Selo';
export const IFACE_NAME = 'io.github.fariszr.Selo1';
const PROPS_IFACE = 'org.freedesktop.DBus.Properties';
const CONTROL_IFACE = 'io.github.fariszr.Selo.Control1';
const REPLIES_IFACE = 'io.github.fariszr.Selo.Replies1';

export function cleanBusError(err) {
    if (!err)
        return tr('Something went wrong');
    if (Gio.DBusError.is_remote_error(err))
        Gio.DBusError.strip_remote_error(err);
    return err.message || tr('Something went wrong');
}

function unpackTransfer(variant) {
    const dict = variant.recursiveUnpack();
    return {
        id: dict.id ?? '',
        device: dict.device ?? '',
        deviceName: dict['device-name'] ?? '',
        incoming: Boolean(dict.incoming),
        phase: dict.phase ?? '',
        title: dict.title ?? '',
        text: dict.text ?? '',
        done: Number(dict.done ?? 0),
        total: Number(dict.total ?? 0),
        bytesPerSecond: Number(dict['bytes-per-second'] ?? 0),
        secondsRemaining: Number(dict['seconds-remaining'] ?? 0),
        direct: Boolean(dict.direct),
        saved: Array.isArray(dict.saved) ? dict.saved : [],
        error: dict.error ?? '',
    };
}

// Anything the service did not mention stays undefined.
function unpackProperties(dict) {
    return {
        version: dict.Version,
        deviceName: dict.DeviceName,
        downloadFolder: dict.DownloadFolder,
        meshId: dict.MeshId,
        clipboardSync: dict.ClipboardSync,
        notificationSync: dict.NotificationSync,
        callAlerts: dict.CallAlerts,
        mediaControls: dict.MediaControls,
        muteOnCall: dict.MuteOnCall,
    };
}

export class SeloClient {
    constructor(handlers) {
        this._handlers = handlers;
        this._bus = Gio.DBus.session;
        this._signalIds = [];
        this._watchId = 0;
        this._daemonOwner = null;
    }

    start() {
        this._signalIds.push(
            this._bus.signal_subscribe(
                BUS_NAME,
                IFACE_NAME,
                'DevicesChanged',
                OBJECT_PATH,
                null,
                Gio.DBusSignalFlags.NONE,
                () => this._handlers.onDevicesChanged?.()
            ),
            this._bus.signal_subscribe(
                BUS_NAME,
                IFACE_NAME,
                'Paired',
                OBJECT_PATH,
                null,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _path, _iface, _sig, params) => {
                    const [name] = params.deepUnpack();
                    this._handlers.onPaired?.(name);
                }
            ),
            this._bus.signal_subscribe(
                BUS_NAME,
                IFACE_NAME,
                'TransferChanged',
                OBJECT_PATH,
                null,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _path, _iface, _sig, params) => {
                    this._handlers.onTransferChanged?.(
                        unpackTransfer(params.get_child_value(0))
                    );
                }
            ),
            this._bus.signal_subscribe(
                BUS_NAME, IFACE_NAME, 'RelayWarning', OBJECT_PATH, null,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _path, _iface, _sig, params) =>
                    this._handlers.onRelayWarning?.(params.deepUnpack()[0])
            ),
            this._bus.signal_subscribe(
                BUS_NAME,
                PROPS_IFACE,
                'PropertiesChanged',
                OBJECT_PATH,
                IFACE_NAME,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _path, _iface, _sig, params) => {
                    const changed = params.get_child_value(1).recursiveUnpack();
                    this._handlers.onPropertiesChanged?.(unpackProperties(changed));
                }
            )
        );

        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            (_conn, _name, owner) => {
                this._daemonOwner = owner;
                this._handlers.onDaemonAppeared?.();
            },
            () => {
                this._daemonOwner = null;
                this._handlers.onDaemonVanished?.();
            }
        );
    }

    destroy() {
        if (this._watchId) {
            Gio.bus_unwatch_name(this._watchId);
            this._watchId = 0;
        }
        for (const id of this._signalIds)
            this._bus.signal_unsubscribe(id);
        this._signalIds = [];
        this._handlers = {};
    }

    _call(iface, method, params, replyType, timeoutMs = -1) {
        // Only the settings helper may start on demand. Opening the window
        // must not restart a daemon the user explicitly turned off.
        const control = iface === CONTROL_IFACE;
        return new Promise((resolve, reject) => {
            this._bus.call(
                control ? BUS_NAME + '.Control' : BUS_NAME,
                OBJECT_PATH,
                iface,
                method,
                params,
                replyType,
                control ? Gio.DBusCallFlags.NONE : Gio.DBusCallFlags.NO_AUTO_START,
                timeoutMs,
                null,
                (conn, res) => {
                    try {
                        resolve(conn.call_finish(res));
                    } catch (err) {
                        reject(err);
                    }
                }
            );
        });
    }

    async getServiceStatus() {
        const reply = await this._call(CONTROL_IFACE, 'GetStatus', null, new GLib.VariantType('(bbbb)'));
        const [disabled, installed, enabled, active] = reply.deepUnpack();
        return {disabled, installed, enabled, active};
    }

    setServiceEnabled(enabled) {
        return this._call(CONTROL_IFACE, 'SetEnabled', new GLib.Variant('(b)', [enabled]), null);
    }

    async getCrashReporting() {
        const reply = await this._call(IFACE_NAME, 'GetCrashReporting', null, new GLib.VariantType('(b)'), 1000);
        return reply.deepUnpack()[0];
    }

    setCrashReporting(enabled) {
        return this._call(IFACE_NAME, 'SetCrashReporting', new GLib.Variant('(b)', [enabled]), null);
    }

    async reportGuiError(component, line) {
        if (await this.getCrashReporting())
            await this._call(IFACE_NAME, 'ReportGuiError', new GLib.Variant('(su)', [component, line]), null, 1000);
    }

    async ensureDesktop(session) {
        const reply = await this._call(CONTROL_IFACE, 'EnsureDesktop', new GLib.Variant('(s)', [session]), null);
        return reply.deepUnpack()[0];
    }

    async missingFilesPackage() {
        const reply = await this._call(CONTROL_IFACE, 'MissingFilesPackage', null, new GLib.VariantType('(s)'));
        return reply.deepUnpack()[0];
    }

    async integrationInstalled(desktop) {
        const reply = await this._call(CONTROL_IFACE, desktop + 'Installed', null, new GLib.VariantType('(b)'));
        return reply.deepUnpack()[0];
    }

    setIntegrationInstalled(desktop, enabled) {
        return this._call(CONTROL_IFACE, 'Set' + desktop + 'Installed', new GLib.Variant('(b)', [enabled]), null);
    }

    async getMessage(id) {
        const reply = await this._call(REPLIES_IFACE, 'GetMessage', new GLib.Variant('(u)', [id]),
            new GLib.VariantType('(ss)'));
        return reply.deepUnpack();
    }

    sendReply(id, text) {
        return this._call(REPLIES_IFACE, 'Send', new GLib.Variant('(us)', [id, text]), null);
    }

    async listDevices() {
        // The daemon can acquire its bus name before its first read is served.
        const reply = await this._call(IFACE_NAME, 'ListDevices', null, null, 2000).catch(err => {
            if (!this._daemonOwner || !err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.TIMED_OUT))
                throw err;
            return this._call(IFACE_NAME, 'ListDevices', null, null);
        });
        const [rows] = reply.deepUnpack();
        const optional = async (method, type) => {
            try {
                const found = await this._call(IFACE_NAME, method, null, new GLib.VariantType(type));
                return found.deepUnpack()[0];
            } catch (err) {
                // The window may have upgraded before the running service.
                if (!err.matches(Gio.DBusError, Gio.DBusError.UNKNOWN_METHOD))
                    throw err;
                return {};
            }
        };
        // The v0.9 service returns the receive lists separately.
        const previous = reply.get_type_string() === '(a(sssb))'
            ? await optional('DeviceReceives', '(a{sas})') : {};
        const notes = await optional('DeviceVersionNotes', '(a{ss})');
        const batteries = await optional('DeviceBatteries', '(a{s(yb)})');
        const rings = await optional('DeviceRings', '(a{s(bbs)})');
        const lastSeen = await optional('DeviceLastSeen', '(a{st})');
        return rows.map(([id, name, kind, connected, receives]) => ({
            id,
            name,
            kind,
            connected,
            lastSeen: Number(lastSeen[id] ?? 0),
            versionNote: notes[id] ?? '',
            receives: receives ?? previous[id] ?? [],
            battery: batteries[id],
            ring: rings[id],
        }));
    }

    async ring(deviceId, on) {
        await this._call(IFACE_NAME, 'Ring', new GLib.Variant('(sb)', [deviceId, on]), null);
    }

    async listTransfers() {
        const reply = await this._call(
            IFACE_NAME,
            'ListTransfers',
            null,
            new GLib.VariantType('(aa{sv})')
        );
        const list = reply.get_child_value(0);
        const out = [];
        for (let i = 0; i < list.n_children(); i++)
            out.push(unpackTransfer(list.get_child_value(i)));
        return out;
    }

    async send(deviceId, files) {
        const reply = await this._call(
            IFACE_NAME,
            'Send',
            new GLib.Variant('(sas)', [deviceId, files]),
            new GLib.VariantType('(s)')
        );
        return reply.deepUnpack()[0];
    }

    async sendMany(deviceIds, files) {
        const reply = await this._call(
            IFACE_NAME,
            'SendMany',
            new GLib.Variant('(asas)', [deviceIds, files]),
            new GLib.VariantType('(as)')
        );
        return reply.deepUnpack()[0];
    }

    async pushClipboard(text, explicit) {
        await this._call(
            IFACE_NAME,
            'PushClipboard',
            new GLib.Variant('(sb)', [text, explicit]),
            null
        );
    }

    async pushClipboardTo(deviceIds, text) {
        await this._call(
            IFACE_NAME,
            'PushClipboardTo',
            new GLib.Variant('(ass)', [deviceIds, text]),
            null
        );
    }

    async pushClipboardImageTo(deviceIds, bytes) {
        await this._call(
            IFACE_NAME,
            'PushClipboardImageTo',
            GLib.Variant.new_tuple([
                new GLib.Variant('as', deviceIds),
                GLib.Variant.new_from_bytes(new GLib.VariantType('ay'), bytes, true),
            ]),
            null
        );
    }

    async getClipboard() {
        const reply = await this._call(
            IFACE_NAME,
            'GetClipboard',
            null,
            new GLib.VariantType('(sst)')
        );
        const [text, deviceName, timestampMs] = reply.deepUnpack();
        return {text, deviceName, timestampMs: Number(timestampMs)};
    }

    async sendText(deviceId, text) {
        const reply = await this._call(
            IFACE_NAME,
            'SendText',
            new GLib.Variant('(ss)', [deviceId, text]),
            new GLib.VariantType('(s)')
        );
        return reply.deepUnpack()[0];
    }

    async cancel(transferId) {
        await this._call(
            IFACE_NAME,
            'Cancel',
            new GLib.Variant('(s)', [transferId]),
            null
        );
    }

    async clearFinished() {
        await this._call(IFACE_NAME, 'ClearFinished', null, null);
    }

    async getRelay() {
        const reply = await this._call(IFACE_NAME, 'GetRelay', null, new GLib.VariantType('(s)'));
        return reply.deepUnpack()[0];
    }

    async setRelay(url) {
        await this._call(IFACE_NAME, 'SetRelay', new GLib.Variant('(s)', [url]), null);
    }

    async startReceiving() {
        const reply = await this._call(
            IFACE_NAME, 'StartReceiving', null, new GLib.VariantType('(ssuay)')
        );
        return {
            link: reply.get_child_value(0).get_string()[0],
            id: reply.get_child_value(1).get_string()[0],
            width: reply.get_child_value(2).get_uint32(),
            modules: reply.get_child_value(3).get_data_as_bytes().toArray(),
        };
    }

    async stopReceiving(id) {
        await this._call(IFACE_NAME, 'StopReceiving', new GLib.Variant('(s)', [id]), null);
    }

    async sendOnce(link, files, text) {
        await this._call(
            IFACE_NAME, 'SendOnce', new GLib.Variant('(sass)', [link, files, text]),
            new GLib.VariantType('(s)')
        );
    }

    async startPairing() {
        const reply = await this._call(
            IFACE_NAME,
            'StartPairing',
            null,
            new GLib.VariantType('(suay)')
        );
        const link = reply.get_child_value(0).get_string()[0];
        const width = reply.get_child_value(1).get_uint32();
        const modules = reply.get_child_value(2).get_data_as_bytes().toArray();
        return {link, width, modules};
    }

    async stopPairing() {
        await this._call(IFACE_NAME, 'StopPairing', null, null);
    }

    async pair(link) {
        // Pairing can wait up to 28s for QUIC connection and reply.
        const reply = await this._call(
            IFACE_NAME,
            'Pair',
            new GLib.Variant('(s)', [link]),
            new GLib.VariantType('(s)'),
            60000
        );
        return reply.deepUnpack()[0];
    }

    async unpair(deviceId) {
        await this._call(
            IFACE_NAME,
            'Unpair',
            new GLib.Variant('(s)', [deviceId]),
            null
        );
    }

    async leave(anyway) {
        // Waking a phone can take 45s.
        const reply = await this._call(
            IFACE_NAME,
            'Leave',
            new GLib.Variant('(b)', [anyway]),
            new GLib.VariantType('(b)'),
            90000
        );
        return reply.deepUnpack()[0];
    }

    async getNotificationApps(deviceId) {
        const reply = await this._call(
            IFACE_NAME,
            'GetNotificationApps',
            new GLib.Variant('(s)', [deviceId]),
            new GLib.VariantType('(ba(ssb))')
        );
        return reply.deepUnpack();
    }

    async setNotificationApp(deviceId, appId, enabled) {
        await this._call(
            IFACE_NAME,
            'SetNotificationApp',
            new GLib.Variant('(ssb)', [deviceId, appId, enabled]),
            null
        );
    }

    async getDeviceFeatures(deviceId) {
        const reply = await this._call(
            IFACE_NAME,
            'GetDeviceFeatures',
            new GLib.Variant('(s)', [deviceId]),
            new GLib.VariantType('(bbb)')
        );
        const [clipboard, notifications, calls] = reply.deepUnpack();
        // An older service does not know about these.
        const media = await this._call(
            IFACE_NAME,
            'GetDeviceMediaControls',
            new GLib.Variant('(s)', [deviceId]),
            new GLib.VariantType('(b)')
        ).then(r => r.deepUnpack()[0], () => undefined);
        return {clipboard, notifications, calls, media};
    }

    async setDeviceFeatures(deviceId, {clipboard, notifications, calls, media}) {
        if (media !== undefined) {
            await this._call(
                IFACE_NAME,
                'SetDeviceMediaControls',
                new GLib.Variant('(sb)', [deviceId, media]),
                null
            );
        }
        await this._call(
            IFACE_NAME,
            'SetDeviceFeatures',
            new GLib.Variant('(sbbb)', [deviceId, clipboard, notifications, calls]),
            null
        );
    }

    async getProperties() {
        const reply = await this._call(
            PROPS_IFACE,
            'GetAll',
            new GLib.Variant('(s)', [IFACE_NAME]),
            new GLib.VariantType('(a{sv})')
        );
        const dict = reply.get_child_value(0).recursiveUnpack();
        return unpackProperties(dict);
    }

    async setDeviceName(name) {
        await this._setProperty('DeviceName', new GLib.Variant('s', name));
    }

    async setClipboardSync(enabled) {
        await this._setProperty('ClipboardSync', new GLib.Variant('b', enabled));
    }

    async setNotificationSync(enabled) {
        await this._setProperty('NotificationSync', new GLib.Variant('b', enabled));
    }

    async setCallAlerts(enabled) {
        await this._setProperty('CallAlerts', new GLib.Variant('b', enabled));
    }

    async setMediaControls(enabled) {
        await this._setProperty('MediaControls', new GLib.Variant('b', enabled));
    }

    async setMuteOnCall(enabled) {
        await this._setProperty('MuteOnCall', new GLib.Variant('b', enabled));
    }

    async _setProperty(name, value) {
        await this._call(
            PROPS_IFACE,
            'Set',
            new GLib.Variant('(ssv)', [IFACE_NAME, name, value]),
            null
        );
    }
}
