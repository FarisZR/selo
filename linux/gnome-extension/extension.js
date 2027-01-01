import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Meta from 'gi://Meta';
import St from 'gi://St';

import {Extension, gettext} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as QuickSettings from 'resource:///org/gnome/shell/ui/quickSettings.js';

function tr(key, ...args) {
    return gettext(key).replace(/\{(\d+)\}/g, (_, i) => args[i]);
}

const BUS_NAME = 'io.github.fariszr.Selo';
const OBJECT_PATH = '/io/github/fariszr/Selo';
const IFACE_NAME = 'io.github.fariszr.Selo1';
const PROPS_IFACE = 'org.freedesktop.DBus.Properties';
const DESKTOP_ID = 'io.github.fariszr.Selo.desktop';

// Copying often happens in bursts; only the last text matters.
const CLIPBOARD_DELAY_MS = 100;
const MAX_CLIPBOARD = 256 * 1024;
// The service sends no larger one, so there is no use in reading on.
const MAX_IMAGE = 64 * 1024 * 1024;
// Password managers mark what they copy with this type.
const SECRET_MIME_TYPE = 'x-kde-passwordManagerHint';
const URI_LIST_MIME_TYPE = 'text/uri-list';
const TEXT_MIMETYPES = [
    'text/plain;charset=utf-8',
    'UTF8_STRING',
    'text/plain',
    'STRING',
];
const IMAGE_MIMETYPES = ['image/png', 'image/jpeg'];
// Browsers add the address of a copied picture.
const ADDRESS = /^(https?|file|data):\S*$/;

const PORTAL_BUS = 'org.freedesktop.portal.Desktop';
const PORTAL_PATH = '/org/freedesktop/portal/desktop';
const PORTAL_FILE_CHOOSER = 'org.freedesktop.portal.FileChooser';
const PORTAL_REQUEST = 'org.freedesktop.portal.Request';

function deviceIconName(kind) {
    switch (kind) {
    case 'phone':
        return 'phone-symbolic';
    case 'tablet':
        return 'tablet-symbolic';
    case 'desktop':
        return 'video-display-symbolic';
    default:
        return 'computer-symbolic';
    }
}

// Named like the ones in the panel.
function batteryIconName(percent, charging) {
    const level = Math.floor(percent / 10) * 10;
    if (!charging)
        return `battery-level-${level}-symbolic`;
    return level === 100
        ? 'battery-level-100-charged-symbolic'
        : `battery-level-${level}-charging-symbolic`;
}

function isRunningPhase(phase) {
    return phase === 'connecting' || phase === 'waiting' || phase === 'active';
}

function isActivePhase(phase) {
    return phase === 'connecting' || phase === 'active';
}

function devicesKey(devices) {
    return JSON.stringify(devices.map(d => [d.id, d.name, d.kind, d.connected, d.lastSeen, d.takesFiles, d.canRing, d.ring]));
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
        done: Number(dict.done ?? 0),
        total: Number(dict.total ?? 0),
        bytesPerSecond: Number(dict['bytes-per-second'] ?? 0),
        secondsRemaining: Number(dict['seconds-remaining'] ?? 0),
    };
}

function transferPercent(t) {
    if (t.total <= 0)
        return 0;
    return Math.min(100, Math.max(0, Math.round((t.done / t.total) * 100)));
}

function formatTransferSubtitle(t) {
    if (t.phase === 'connecting')
        return tr('Connecting to {0}', t.deviceName);
    if (t.phase === 'waiting')
        return tr('Waiting for {0}', t.deviceName);
    if (t.total > 0)
        return `${t.title} · ${transferPercent(t)}%`;
    return t.incoming ? tr('From {0}', t.deviceName) : tr('To {0}', t.deviceName);
}

function formatTransferMeta(t) {
    if (t.phase === 'connecting')
        return tr('Connecting to {0}', t.deviceName);
    if (t.phase === 'waiting')
        return tr('Waiting for {0}', t.deviceName);
    const dir = t.incoming ? tr('From {0}', t.deviceName) : tr('To {0}', t.deviceName);
    if (t.total > 0)
        return `${dir} · ${transferPercent(t)}%`;
    return dir;
}

function transferDetail(t) {
    if (t.phase === 'waiting')
        return tr('Will resume automatically');
    if (t.phase !== 'active' || !t.bytesPerSecond || !t.secondsRemaining)
        return '';
    const minutes = Math.floor(t.secondsRemaining / 60);
    const pad = n => String(n).padStart(2, '0');
    const prefix = minutes < 60 ? minutes : `${Math.floor(minutes / 60)}:${pad(minutes % 60)}`;
    return tr('{0}/s · {1} remaining', GLib.format_size(t.bytesPerSecond),
        `${prefix}:${pad(t.secondsRemaining % 60)}`);
}

const SeloTransferItem = GObject.registerClass(
class SeloTransferItem extends PopupMenu.PopupBaseMenuItem {
    _init(transfer, onCancel) {
        super._init({
            reactive: true,
            activate: false,
            hover: false,
            can_focus: false,
            style_class: 'selo-transfer-item',
        });

        this._transferId = transfer.id;

        const box = new St.BoxLayout({
            orientation: Clutter.Orientation.VERTICAL,
            x_expand: true,
            style_class: 'selo-transfer-box',
        });

        this._titleLabel = new St.Label({
            x_align: Clutter.ActorAlign.START,
        });
        this._metaLabel = new St.Label({
            x_align: Clutter.ActorAlign.START,
            style_class: 'selo-transfer-meta',
        });
        this._detailLabel = new St.Label({
            x_align: Clutter.ActorAlign.START,
            style_class: 'selo-transfer-meta',
        });

        this._track = new St.Bin({
            style_class: 'selo-progress-track',
            x_expand: true,
            x_align: Clutter.ActorAlign.FILL,
        });
        this._fill = new St.Widget({
            style_class: 'selo-progress-fill',
            // Clutter.BinLayout centers children unless they expand.
            x_expand: true,
            x_align: Clutter.ActorAlign.START,
        });
        this._track.set_child(this._fill);

        box.add_child(this._titleLabel);
        box.add_child(this._metaLabel);
        box.add_child(this._detailLabel);
        box.add_child(this._track);
        this.add_child(box);

        const cancelBtn = new St.Button({
            style_class: 'selo-row-button icon-button',
            can_focus: true,
            y_align: Clutter.ActorAlign.CENTER,
            accessible_name: tr('Cancel {0}', transfer.title || tr('transfer')),
            child: new St.Icon({
                icon_name: 'process-stop-symbolic',
                icon_size: 16,
            }),
        });
        cancelBtn.connect('clicked', () => onCancel(this._transferId));
        this.add_child(cancelBtn);

        this._trackNotifyId = this._track.connect('notify::allocation', () => {
            this._syncBarWidth();
        });
        this._fraction = 0;

        this.update(transfer);
    }

    update(transfer) {
        this._titleLabel.text = transfer.title || tr('Transfer');
        this._metaLabel.text = formatTransferMeta(transfer);
        this._detailLabel.text = transferDetail(transfer);
        this._detailLabel.visible = Boolean(this._detailLabel.text);

        const showBar = transfer.phase === 'active' && transfer.total > 0;
        this._track.visible = showBar;
        this._fraction = showBar
            ? Math.min(1, Math.max(0, transfer.done / transfer.total))
            : 0;
        this._syncBarWidth();
    }

    _syncBarWidth() {
        if (!this._track || !this._fill || !this._track.visible || !this._track.mapped)
            return;
        const width = this._track.width;
        if (width > 0)
            this._fill.width = Math.round(width * this._fraction);
    }

    destroy() {
        if (this._track && this._trackNotifyId) {
            this._track.disconnect(this._trackNotifyId);
            this._trackNotifyId = 0;
        }
        super.destroy();
    }
});

const SeloQuickToggle = GObject.registerClass(
class SeloQuickToggle extends QuickSettings.QuickMenuToggle {
    _init(gicon, callbacks) {
        super._init({
            title: 'Selo',
            gicon,
            toggleMode: false,
            visible: false,
        });

        this._callbacks = callbacks;
        this._devices = [];
        this._devicesKey = null;
        this._batteries = {};
        this._connectedRows = [];
        this._runningTransfers = [];
        this._transferItems = new Map();

        this.connect('clicked', () => this.menu.open());
        this.menu.setHeader(gicon, 'Selo');
        this.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen)
                this._callbacks?.onMenuOpened?.();
        });

        this._transferSection = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._transferSection);

        this._transferSeparator = new PopupMenu.PopupSeparatorMenuItem();
        this._transferSeparator.visible = false;
        this.menu.addMenuItem(this._transferSeparator);

        this._deviceSection = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._deviceSection);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._clipboardItem = new PopupMenu.PopupImageMenuItem(
            tr('Send clipboard'),
            'edit-paste-symbolic'
        );
        this._clipboardItem.visible = false;
        this._clipboardItem.connect('activate', () => {
            Main.panel.statusArea.quickSettings?.menu.close();
            this._callbacks.onSendClipboard();
        });
        this.menu.addMenuItem(this._clipboardItem);

        const addItem = new PopupMenu.PopupImageMenuItem(tr('Add device'), 'list-add-symbolic');
        addItem.connect('activate', () => {
            Main.panel.statusArea.quickSettings?.menu.close();
            this._callbacks.onAddDevice();
        });
        this.menu.addMenuItem(addItem);
    }

    setDaemonPresent(present) {
        this.visible = present;
        if (!present) {
            this.checked = false;
            this.subtitle = null;
            this._devices = [];
            this._devicesKey = null;
            this._batteries = {};
            this._connectedRows = [];
            this._runningTransfers = [];
            this._clearTransfers();
            this._deviceSection.removeAll();
            this._clipboardItem.visible = false;
        }
    }

    updateDevices(devices, canSendClipboard) {
        this._devices = devices;
        this._clipboardItem.visible = canSendClipboard;
        const key = devicesKey(devices);
        if (key !== this._devicesKey) {
            this._devicesKey = key;
            this._rebuildDevices(devices);
            this.updateBatteries(this._batteries);
        }
        this._syncSubtitle();
    }

    // By device: percent, and whether it is charging. Apart from the devices,
    // so that a new level does not replace the row under the pointer.
    updateBatteries(batteries) {
        this._batteries = batteries;
        for (const {device, item, icon, level} of this._connectedRows) {
            const battery = batteries[device.id];
            icon.visible = level.visible = Boolean(battery);
            const status = [device.name, device.connected && tr('Connected'), device.lastSeen, device.ring?.[2]].filter(Boolean);
            if (battery) {
                const [percent, charging] = battery;
                icon.icon_name = batteryIconName(percent, charging);
                level.text = `${percent}%`;
                status.push(tr('battery {0}%', percent));
                if (charging)
                    status.push(tr('charging'));
            }
            item.accessible_name = status.join(', ');
        }
    }

    updateTransfers(runningTransfers) {
        this._runningTransfers = runningTransfers;
        this._updateTransfers(runningTransfers);
        this._syncSubtitle();
    }

    _syncSubtitle() {
        const active = this._runningTransfers.find(t => isActivePhase(t.phase));
        const running = active ?? this._runningTransfers[0] ?? null;

        this.checked = Boolean(active);

        if (running) {
            this.subtitle = formatTransferSubtitle(running);
        } else if (this._devices.length === 0) {
            this.subtitle = tr('No devices');
        } else if (this._devices.length === 1) {
            this.subtitle = this._devices[0].name;
        } else {
            this.subtitle = tr('{0} devices', this._devices.length);
        }
    }

    _rebuildDevices(devices) {
        this._deviceSection.removeAll();
        this._connectedRows = [];

        if (devices.length === 0) {
            const empty = new PopupMenu.PopupMenuItem(tr('No devices paired'), {
                reactive: false,
                can_focus: false,
            });
            this._deviceSection.addMenuItem(empty);
            return;
        }

        for (const device of devices) {
            const item = new PopupMenu.PopupImageMenuItem(
                device.name,
                deviceIconName(device.kind)
            );
            item.label.x_expand = true;
            if (device.lastSeen) {
                const labels = new St.BoxLayout({orientation: Clutter.Orientation.VERTICAL, x_expand: true});
                item.replace_child(item.label, labels);
                labels.add_child(item.label);
                labels.add_child(new St.Label({text: device.lastSeen, style_class: 'selo-device-status'}));
                item.label_actor = null;
                item.accessible_name = `${device.name}, ${device.lastSeen}`;
            }
            const [ringing, , ringNote] = device.ring ?? [];
            if (ringNote || device.connected) {
                const status = new St.Label({
                    text: ringNote || tr('Connected'),
                    style_class: 'selo-device-status',
                    y_align: Clutter.ActorAlign.CENTER,
                });
                const icon = new St.Icon({style_class: 'popup-menu-icon'});
                const level = new St.Label({
                    style_class: 'selo-device-status',
                    y_align: Clutter.ActorAlign.CENTER,
                });
                item.add_child(status);
                item.add_child(icon);
                item.add_child(level);
                // Its label is only the name.
                item.label_actor = null;
                this._connectedRows.push({device, item, icon, level});
            }
            if (device.ring && device.canRing) {
                const ringBtn = new St.Button({
                    style_class: 'selo-row-button icon-button',
                    can_focus: true,
                    y_align: Clutter.ActorAlign.CENTER,
                    accessible_name: ringing ? tr('Stop ringing {0}', device.name) : tr('Ring {0}', device.name),
                    child: new St.Icon({
                        icon_name: ringing ? 'media-playback-stop-symbolic' : 'alarm-symbolic',
                        icon_size: 16,
                    }),
                });
                ringBtn.connect('clicked', () => this._callbacks.onRing(device.id, !ringing));
                item.add_child(ringBtn);
            }
            if (device.takesFiles) {
                item.connect('activate', () => {
                    Main.panel.statusArea.quickSettings?.menu.close();
                    this._callbacks.onDeviceClicked(device);
                });
            } else {
                item.reactive = false;
                item.can_focus = false;
            }
            this._deviceSection.addMenuItem(item);
        }
    }

    _updateTransfers(runningTransfers) {
        const nextIds = new Set(runningTransfers.map(t => t.id));

        for (const [id, item] of this._transferItems) {
            if (!nextIds.has(id)) {
                item.destroy();
                this._transferItems.delete(id);
            }
        }

        for (const transfer of runningTransfers) {
            const existing = this._transferItems.get(transfer.id);
            if (existing) {
                existing.update(transfer);
            } else {
                const item = new SeloTransferItem(transfer, id => {
                    this._callbacks.onCancelTransfer(id);
                });
                this._transferSection.addMenuItem(item);
                this._transferItems.set(transfer.id, item);
            }
        }

        this._transferSeparator.visible = runningTransfers.length > 0;
    }

    _clearTransfers() {
        for (const item of this._transferItems.values())
            item.destroy();
        this._transferItems.clear();
        this._transferSeparator.visible = false;
    }

    destroy() {
        this._clearTransfers();
        this._callbacks = null;
        super.destroy();
    }
});

const SeloIndicator = GObject.registerClass(
class SeloIndicator extends QuickSettings.SystemIndicator {
    _init(gicon, callbacks) {
        super._init();

        this._panelIcon = this._addIndicator();
        this._panelIcon.gicon = gicon;
        this._panelIcon.visible = false;

        this.toggle = new SeloQuickToggle(gicon, callbacks);
        this.quickSettingsItems.push(this.toggle);
    }

    setTransferActive(active) {
        if (this._panelIcon)
            this._panelIcon.visible = active;
    }

    destroy() {
        this.quickSettingsItems.forEach(item => item.destroy());
        this.quickSettingsItems = [];
        this.toggle = null;
        this._panelIcon = null;
        super.destroy();
    }
});

export default class SeloExtension extends Extension {
    enable() {
        this._devices = [];
        this._lastSeen = {};
        this._rings = {};
        this._transfers = new Map();
        this._daemonOwner = null;
        this._daemonCancellable = null;
        this._signalIds = [];
        this._portalSubIds = new Set();
        this._portalCancellable = new Gio.Cancellable();
        this._portalSeq = 0;
        this._clipboardSync = true;
        this._lastRemoteClip = null;
        this._takesText = false;
        this._takesImages = false;
        this._imageAddress = null;
        this._isKept = false;
        this._received = 0;
        this._ownSelectionSource = null;
        this._transferring = false;
        this._selectionId = 0;
        this._clipIdleId = 0;
        this._clipDebounceId = 0;

        const iconFile = this.dir
            .get_child('icons')
            .get_child('io.github.fariszr.Selo-symbolic.svg');
        const gicon = Gio.FileIcon.new(iconFile);

        this._indicator = new SeloIndicator(gicon, {
            onDeviceClicked: device => this._chooseAndSend(device),
            onCancelTransfer: id => this._cancelTransfer(id),
            onRing: (id, on) => this._callDaemon('Ring', new GLib.Variant('(sb)', [id, on]), null, null),
            onSendClipboard: () => this._sendClipboard(),
            onAddDevice: () => this._launchPairWindow(),
            onMenuOpened: () => this._refreshTransfers(),
        });
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);

        this._watchId = Gio.bus_watch_name(
            Gio.BusType.SESSION,
            BUS_NAME,
            Gio.BusNameWatcherFlags.NONE,
            (_conn, _name, owner) => this._onDaemonAppeared(owner),
            () => this._onDaemonVanished()
        );
    }

    disable() {
        if (this._watchId) {
            Gio.bus_unwatch_name(this._watchId);
            this._watchId = 0;
        }

        this._disconnectDaemon();

        if (this._portalCancellable) {
            this._portalCancellable.cancel();
            this._portalCancellable = null;
        }

        for (const subId of this._portalSubIds)
            Gio.DBus.session.signal_unsubscribe(subId);
        this._portalSubIds.clear();

        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }

        this._devices = null;
        this._lastSeen = null;
        this._rings = null;
        this._transfers = null;
    }

    _onDaemonAppeared(owner) {
        this._disconnectDaemon();
        this._daemonOwner = owner;
        this._daemonCancellable = new Gio.Cancellable();

        const sub = (member, cb) => Gio.DBus.session.signal_subscribe(
            owner,
            IFACE_NAME,
            member,
            OBJECT_PATH,
            null,
            Gio.DBusSignalFlags.NONE,
            cb
        );

        this._signalIds.push(
            sub('DevicesChanged', () => this._refreshDevices()),
            sub('TransferChanged', (_conn, _sender, _path, _iface, _sig, params) => {
                this._onTransferChanged(params);
            }),
            sub('CopyRequested', (_conn, _sender, _path, _iface, _sig, params) => {
                const [text] = params.deepUnpack();
                if (typeof text === 'string' && text.length > 0)
                    this._setClipboardText(text);
            }),
            sub('ClipboardReceived', (_conn, _sender, _path, _iface, _sig, params) => {
                const [, , text] = params.deepUnpack();
                this._onClipboardReceived(text);
            }),
            sub('ClipboardImageReceived', (_conn, _sender, _path, _iface, _sig, params) => {
                const [, , path] = params.deepUnpack();
                this._onImageReceived(path);
            }),
            Gio.DBus.session.signal_subscribe(
                owner,
                PROPS_IFACE,
                'PropertiesChanged',
                OBJECT_PATH,
                IFACE_NAME,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _path, _iface, _sig, params) => {
                    this._onProperties(params.get_child_value(1));
                }
            )
        );

        this._selectionId = global.display.get_selection().connect(
            'owner-changed',
            (_selection, type, source) => {
                if (type === Meta.SelectionType.SELECTION_CLIPBOARD)
                    this._onClipboardOwnerChanged(source);
            }
        );

        this._indicator?.toggle?.setDaemonPresent(true);
        this._callDaemon(
            'GetAll',
            new GLib.Variant('(s)', [IFACE_NAME]),
            new GLib.VariantType('(a{sv})'),
            reply => this._onProperties(reply.get_child_value(0)),
            PROPS_IFACE
        );
        this._callDaemon('ReceiveClipboardImages', null, null, null);
        this._refreshDevices();
        this._refreshTransfers();
    }

    _onDaemonVanished() {
        this._disconnectDaemon();
        this._devices = [];
        this._lastSeen = {};
        this._takesText = false;
        this._takesImages = false;
        this._rings = {};
        this._transfers?.clear();
        this._indicator?.setTransferActive(false);
        this._indicator?.toggle?.setDaemonPresent(false);
    }

    _disconnectDaemon() {
        if (this._daemonCancellable) {
            this._daemonCancellable.cancel();
            this._daemonCancellable = null;
        }
        for (const id of this._signalIds)
            Gio.DBus.session.signal_unsubscribe(id);
        this._signalIds = [];
        if (this._selectionId) {
            global.display.get_selection().disconnect(this._selectionId);
            this._selectionId = 0;
        }
        this._clearClipDebounce();
        this._lastRemoteClip = null;
        this._ownSelectionSource = null;
        this._transferring = false;
        this._daemonOwner = null;
    }

    _clearClipDebounce() {
        if (this._clipIdleId) {
            GLib.Source.remove(this._clipIdleId);
            this._clipIdleId = 0;
        }
        if (this._clipDebounceId) {
            GLib.Source.remove(this._clipDebounceId);
            this._clipDebounceId = 0;
        }
        this._transferring = false;
    }

    _onProperties(properties) {
        const {ClipboardSync: sync} = properties.recursiveUnpack();
        if (typeof sync !== 'boolean')
            return;
        this._clipboardSync = sync;
        if (!sync)
            this._clearClipDebounce();
    }

    _setClipboardText(text) {
        const bytes = GLib.Bytes.new(new TextEncoder().encode(text));
        if (!this._setClipboard('text/plain;charset=utf-8', bytes))
            St.Clipboard.get_default().set_text(St.ClipboardType.CLIPBOARD, text);
    }

    _setClipboard(mimetype, bytes) {
        const selection = global.display.get_selection();
        if (typeof Meta.SelectionSourceMemory?.new !== 'function' ||
            typeof selection?.set_owner !== 'function')
            return false;
        const source = Meta.SelectionSourceMemory.new(mimetype, bytes);
        this._ownSelectionSource = source;
        selection.set_owner(Meta.SelectionType.SELECTION_CLIPBOARD, source);
        return true;
    }

    _onImageReceived(path) {
        const received = ++this._received;
        const cancellable = this._daemonCancellable;
        Gio.File.new_for_path(path).load_bytes_async(cancellable, (file, res) => {
            try {
                const [bytes] = file.load_bytes_finish(res);
                if (this._clipboardSync && received === this._received && !cancellable?.is_cancelled())
                    this._setClipboard('image/png', bytes);
            } catch (err) {
                if (!err.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                    console.error(`Selo: could not read a received image: ${err.message}`);
            }
        });
    }

    _onClipboardReceived(text) {
        this._received++;
        if (!this._clipboardSync || !text)
            return;
        this._lastRemoteClip = text;
        this._setClipboardText(text);
    }

    _onClipboardOwnerChanged(source) {
        if (!this._clipboardSync)
            return;
        // Ignore changes we made ourselves so remote text never echoes back.
        if (source && source === this._ownSelectionSource)
            return;
        this._isKept = source instanceof Meta.SelectionSourceMemory;
        // On Wayland an intermediate stream emits a second owner-changed; match GSConnect.
        if (this._transferring)
            return;
        this._transferring = true;
        if (this._clipIdleId)
            GLib.Source.remove(this._clipIdleId);
        // Wait for Mutter to finish updating selection state before reading mimetypes.
        this._clipIdleId = GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._clipIdleId = 0;
            this._transferring = false;
            if (this._clipDebounceId)
                GLib.Source.remove(this._clipDebounceId);
            this._clipDebounceId = GLib.timeout_add(
                GLib.PRIORITY_DEFAULT,
                CLIPBOARD_DELAY_MS,
                () => {
                    this._clipDebounceId = 0;
                    this._readClipboardForSync();
                    return GLib.SOURCE_REMOVE;
                }
            );
            return GLib.SOURCE_REMOVE;
        });
    }

    _readClipboardForSync() {
        if (!this._takesText && !this._takesImages)
            return;
        const mimetypes = this._getClipboardMimeTypes();
        if (mimetypes !== null) {
            if (mimetypes.length === 0 ||
                mimetypes.includes(SECRET_MIME_TYPE) ||
                mimetypes.includes(URI_LIST_MIME_TYPE)) {
                this._lastRemoteClip = null;
                return;
            }
            const mimetype = TEXT_MIMETYPES.find(type => mimetypes.includes(type));
            const image = this._takesImages &&
                IMAGE_MIMETYPES.find(type => mimetypes.includes(type));
            if (!mimetype || !this._takesText) {
                this._lastRemoteClip = null;
                if (image)
                    this._sendImage(image, false);
                return;
            }
            this._readClipboard(text => {
                // After a browser quits, Mutter only keeps the address of the
                // image it had copied. The other devices still have the image.
                if (this._isKept && text === this._imageAddress)
                    return;
                this._imageAddress = image && ADDRESS.test(text.trim()) ? text : null;
                this._shareCopiedText(text);
                if (this._imageAddress)
                    this._sendImage(image, false);
            }, mimetype);
            return;
        }
        if (this._takesText)
            this._readClipboard(text => this._shareCopiedText(text), null);
    }

    _getClipboardMimeTypes() {
        try {
            const types = global.display.get_selection()
                .get_mimetypes(Meta.SelectionType.SELECTION_CLIPBOARD);
            return Array.isArray(types) ? types : null;
        } catch {
            return null;
        }
    }

    _shareCopiedText(text) {
        // Only the change that we caused ourselves is an echo. Copying the
        // same text again later is news.
        const isEcho = text === this._lastRemoteClip;
        this._lastRemoteClip = null;
        if (isEcho || !this._clipboardSync || text.length > MAX_CLIPBOARD)
            return;
        // A copied invitation grants access only to its intended recipient.
        if (text.startsWith('selo://receive/') || text.startsWith('selo://pair/'))
            return;
        this._pushClipboard(text, false);
    }

    _sendClipboard() {
        const mimetypes = this._getClipboardMimeTypes();
        const mimetype = mimetypes
            ? TEXT_MIMETYPES.find(type => mimetypes.includes(type)) ?? null
            : null;
        const image = IMAGE_MIMETYPES.find(type => mimetypes?.includes(type));
        if (!this._takesText || (image && !mimetype)) {
            if (image)
                this._sendImage(image, true);
            return;
        }
        this._readClipboard(text => {
            this._pushClipboard(text, true);
            if (image && this._takesImages && ADDRESS.test(text.trim()))
                this._sendImage(image, true);
        }, mimetype);
    }

    _sendImage(mimetype, explicit) {
        if (!this._takesImages)
            return;
        const cancellable = this._daemonCancellable;
        const stream = Gio.MemoryOutputStream.new_resizable();
        global.display.get_selection().transfer_async(
            Meta.SelectionType.SELECTION_CLIPBOARD,
            mimetype,
            MAX_IMAGE + 1,
            stream,
            cancellable,
            (selection, res) => {
                try {
                    selection.transfer_finish(res);
                    stream.close(null);
                    this._callDaemon(
                        'PushClipboardImage',
                        GLib.Variant.new_tuple([
                            GLib.Variant.new_from_bytes(new GLib.VariantType('ay'), stream.steal_as_bytes(), true),
                            GLib.Variant.new_boolean(explicit),
                        ]),
                        null,
                        null,
                        IFACE_NAME,
                        explicit ? message => Main.notify('Selo', message) : null
                    );
                } catch (err) {
                    if (!err.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                        console.error(`Selo: clipboard read failed: ${err.message}`);
                }
            }
        );
    }

    _readClipboard(onText, mimetype = null) {
        const cancellable = this._daemonCancellable;
        const selection = global.display.get_selection();
        if (mimetype &&
            typeof selection?.transfer_async === 'function' &&
            typeof selection?.transfer_finish === 'function' &&
            typeof Gio.MemoryOutputStream?.new_resizable === 'function') {
            const stream = Gio.MemoryOutputStream.new_resizable();
            selection.transfer_async(
                Meta.SelectionType.SELECTION_CLIPBOARD,
                mimetype,
                -1,
                stream,
                cancellable,
                (sel, res) => {
                    try {
                        sel.transfer_finish(res);
                        const bytes = stream.steal_as_bytes();
                        const data = bytes?.get_data?.();
                        const text = data ? new TextDecoder().decode(data) : '';
                        if (text && cancellable && !cancellable.is_cancelled())
                            onText(text);
                    } catch (err) {
                        if (!err.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                            console.error(`Selo: clipboard read failed: ${err.message}`);
                    }
                }
            );
            return;
        }
        St.Clipboard.get_default().get_text(
            St.ClipboardType.CLIPBOARD,
            (_clipboard, text) => {
                if (text && cancellable && !cancellable.is_cancelled())
                    onText(text);
            }
        );
    }

    _pushClipboard(text, explicit) {
        if (!this._takesText)
            return;
        this._callDaemon(
            'PushClipboard',
            new GLib.Variant('(sb)', [text, explicit]),
            null,
            null
        );
    }

    _callDaemon(method, params, replyType, onSuccess, iface = IFACE_NAME, onError = null) {
        if (!this._daemonOwner)
            return;
        const cancellable = this._daemonCancellable;
        Gio.DBus.session.call(
            this._daemonOwner,
            OBJECT_PATH,
            iface,
            method,
            params,
            replyType,
            Gio.DBusCallFlags.NO_AUTO_START,
            -1,
            cancellable,
            (conn, res) => {
                try {
                    const reply = conn.call_finish(res);
                    if (onSuccess && !cancellable?.is_cancelled())
                        onSuccess(reply);
                } catch (err) {
                    if (err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                        return;
                    if (!err.matches(Gio.DBusError, Gio.DBusError.UNKNOWN_METHOD))
                        console.error(`Selo: ${method} failed: ${err.message}`);
                    Gio.DBusError.strip_remote_error(err);
                    onError?.(err.message);
                }
            }
        );
    }

    _refreshDevices() {
        this._callDaemon(
            'ListDevices',
            null,
            new GLib.VariantType('(a(sssbas))'),
            reply => {
                const [rows] = reply.deepUnpack();
                this._takesText = rows.some(row => row[4].includes('clipboard'));
                this._takesImages = rows.some(row => row[4].includes('clipboard_image'));
                this._devices = rows.map(([id, name, kind, connected, receives]) => ({
                    id,
                    name,
                    kind,
                    connected,
                    takesFiles: receives.includes('file'),
                    canRing: receives.includes('ring'),
                }));
                this._syncDevices();
            }
        );
        this._callDaemon(
            'DeviceLastSeen',
            null,
            new GLib.VariantType('(a{st})'),
            reply => {
                [this._lastSeen] = reply.deepUnpack();
                this._syncDevices();
            }
        );
        this._callDaemon(
            'DeviceBatteries',
            null,
            new GLib.VariantType('(a{s(yb)})'),
            reply => {
                const [batteries] = reply.deepUnpack();
                this._indicator?.toggle?.updateBatteries(batteries);
            }
        );
        this._callDaemon(
            'DeviceRings',
            null,
            new GLib.VariantType('(a{s(bbs)})'),
            reply => {
                [this._rings] = reply.deepUnpack();
                this._syncDevices();
            },
        );
    }

    _refreshTransfers() {
        this._callDaemon(
            'ListTransfers',
            null,
            new GLib.VariantType('(aa{sv})'),
            reply => {
                this._transfers.clear();
                const list = reply.get_child_value(0);
                const count = list.n_children();
                for (let i = 0; i < count; i++) {
                    const t = unpackTransfer(list.get_child_value(i));
                    if (t.id && isRunningPhase(t.phase))
                        this._transfers.set(t.id, t);
                }
                this._syncTransfers();
            }
        );
    }

    _onTransferChanged(params) {
        const t = unpackTransfer(params.get_child_value(0));
        if (!t.id)
            return;
        if (isRunningPhase(t.phase))
            this._transfers.set(t.id, t);
        else
            this._transfers.delete(t.id);
        this._syncTransfers();
    }

    _syncDevices() {
        this._indicator?.toggle?.updateDevices(
            this._devices.map(d => ({
                ...d,
                ring: this._rings[d.id],
                lastSeen: !d.connected && this._lastSeen[d.id] > 0
                    ? tr('Last seen {0}', new Date(this._lastSeen[d.id]).toLocaleString(undefined,
                        {dateStyle: 'short', timeStyle: 'short'})) : '',
            })),
            this._takesText || this._takesImages
        );
    }

    _syncTransfers() {
        if (!this._indicator?.toggle)
            return;
        const running = Array.from(this._transfers.values());
        const hasActive = running.some(t => isActivePhase(t.phase));
        this._indicator.setTransferActive(hasActive);
        this._indicator.toggle.updateTransfers(running);
    }

    _cancelTransfer(transferId) {
        this._callDaemon(
            'Cancel',
            new GLib.Variant('(s)', [transferId]),
            null,
            null
        );
    }

    _sendFiles(deviceId, uris) {
        if (!uris.length)
            return;
        this._callDaemon(
            'Send',
            new GLib.Variant('(sas)', [deviceId, uris]),
            new GLib.VariantType('(s)'),
            () => this._refreshTransfers()
        );
    }

    _chooseAndSend(device) {
        const bus = Gio.DBus.session;
        const uniqueName = bus.get_unique_name();
        if (!uniqueName)
            return;

        this._portalSeq += 1;
        const token = `selo_${GLib.get_monotonic_time()}_${this._portalSeq}`;
        const sender = uniqueName.slice(1).replace(/\./g, '_');
        const expectedPath = `/org/freedesktop/portal/desktop/request/${sender}/${token}`;

        let subId = 0;
        const unsubscribe = () => {
            if (subId) {
                bus.signal_unsubscribe(subId);
                this._portalSubIds.delete(subId);
                subId = 0;
            }
        };

        const subscribePath = path => {
            subId = bus.signal_subscribe(
                PORTAL_BUS,
                PORTAL_REQUEST,
                'Response',
                path,
                null,
                Gio.DBusSignalFlags.NONE,
                (_conn, _sender, _objPath, _iface, _sig, params) => {
                    unsubscribe();
                    const response = params.get_child_value(0).get_uint32();
                    if (response !== 0)
                        return;
                    const results = params.get_child_value(1).recursiveUnpack();
                    const uris = Array.isArray(results.uris) ? results.uris : [];
                    if (uris.length > 0)
                        this._sendFiles(device.id, uris);
                }
            );
            this._portalSubIds.add(subId);
        };

        // Subscribe before OpenFile so a fast portal reply cannot race us.
        subscribePath(expectedPath);

        const options = {
            handle_token: new GLib.Variant('s', token),
            multiple: new GLib.Variant('b', true),
            accept_label: new GLib.Variant('s', tr('Send')),
        };

        const cancellable = this._portalCancellable;
        bus.call(
            PORTAL_BUS,
            PORTAL_PATH,
            PORTAL_FILE_CHOOSER,
            'OpenFile',
            new GLib.Variant('(ssa{sv})', ['', tr('Send to {0}', device.name), options]),
            new GLib.VariantType('(o)'),
            Gio.DBusCallFlags.NONE,
            -1,
            cancellable,
            (conn, res) => {
                try {
                    const reply = conn.call_finish(res);
                    const [handlePath] = reply.deepUnpack();
                    if (handlePath && handlePath !== expectedPath && subId) {
                        unsubscribe();
                        subscribePath(handlePath);
                    }
                } catch (err) {
                    unsubscribe();
                    if (!err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                        console.error(`Selo: file chooser failed: ${err.message}`);
                }
            }
        );
    }

    _launchPairWindow() {
        try {
            const app = Gio.DesktopAppInfo.new(DESKTOP_ID);
            if (app?.list_actions().includes('pair')) {
                app.launch_action('pair', global.create_app_launch_context(0, -1));
                return;
            }
            // Older native installations have no desktop action.
            Gio.Subprocess.new([app?.get_executable() || 'selo-app', '--pair'], Gio.SubprocessFlags.NONE);
        } catch (err) {
            console.error(`Selo: could not open Add device: ${err.message}`);
        }
    }
}
