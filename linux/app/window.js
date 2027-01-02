import Adw from 'gi://Adw?version=1';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango';

import {tr} from './i18n.js';
import {cleanBusError, SeloClient} from './bus.js';
import {QrCodeWidget} from './qr.js';

Gio._promisify(Gio.OutputStream.prototype, 'splice_async');

const INSTALL_COMMANDS = 'curl -fsSL https://getselo.app/install.sh | bash -s -- --cli';

// Read the app's own version from the source tree or installed package,
// even if the host service is stopped or has a different version.
function appVersion() {
    const root = Gio.File.new_for_uri(import.meta.url).get_parent().get_parent();
    for (const dir of ['data', 'metainfo']) {
        const file = root.resolve_relative_path(`${dir}/io.github.fariszr.Selo.metainfo.xml`);
        try {
            const [, bytes] = file.load_contents(null);
            const match = new TextDecoder().decode(bytes).match(/<release\s+version="([^"]+)"/);
            if (match)
                return match[1];
        } catch (err) {
            if (!err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.NOT_FOUND))
                console.warn(err.message);
        }
    }
    return '';
}

const APP_VERSION = appVersion();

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

const CONTINUITY = [
    {
        key: 'clipboardSync',
        title: tr('Shared clipboard'),
        subtitle: tr('Sync copied text across your devices'),
        save: (client, enabled) => client.setClipboardSync(enabled),
    },
    {
        key: 'notificationSync',
        title: tr('Phone notifications'),
        subtitle: tr('Show notifications from paired phones'),
        save: (client, enabled) => client.setNotificationSync(enabled),
    },
    {
        key: 'callAlerts',
        title: tr('Call alerts'),
        subtitle: tr('Show incoming calls from paired phones'),
        save: (client, enabled) => client.setCallAlerts(enabled),
    },
    {
        key: 'mediaControls',
        title: tr('Media controls'),
        subtitle: tr('Pause or skip what plays on one device from another'),
        save: (client, enabled) => client.setMediaControls(enabled),
    },
    {
        key: 'muteOnCall',
        title: tr('Mute during calls'),
        subtitle: tr('Mute audio and pause media during calls'),
        save: (client, enabled) => client.setMuteOnCall(enabled),
    },
];

function isRunningPhase(phase) {
    return phase === 'connecting' || phase === 'waiting' || phase === 'active';
}

function isFinalPhase(phase) {
    return phase === 'done' || phase === 'failed' || phase === 'cancelled';
}

function devicesKey(devices) {
    return JSON.stringify(devices.map(d => [d.id, d.name, d.kind, d.connected, d.versionNote, d.receives, d.ring]));
}

function deviceStatus({connected, lastSeen, battery, versionNote, ring}) {
    const [percent, charging] = battery ?? [];
    return [
        connected && tr('Connected'),
        !connected && lastSeen > 0 && tr('Last seen {0}',
            new Date(lastSeen).toLocaleString(undefined, {dateStyle: 'short', timeStyle: 'short'})),
        battery && tr(charging ? 'Battery {0}%, charging' : 'Battery {0}%', percent),
        ring?.[2],
        versionNote,
    ].filter(Boolean).join(' · ');
}

function devicesLabel(devices) {
    return devices.length === 1 ? devices[0].name : tr('all devices');
}

function isLink(text) {
    const trimmed = text.trim();
    return (trimmed.startsWith('https://') || trimmed.startsWith('http://'))
        && !/\s/.test(trimmed);
}

function formatSize(bytes) {
    if (bytes < 1000)
        return `${bytes} B`;
    let value = bytes;
    let unit = 'B';
    for (const next of ['kB', 'MB', 'GB', 'TB']) {
        value /= 1000;
        unit = next;
        if (value < 1000)
            break;
    }
    return `${value.toFixed(1)} ${unit}`;
}

function formatDuration(seconds) {
    const minutes = Math.floor(seconds / 60);
    const pad = n => String(n).padStart(2, '0');
    const prefix = minutes < 60 ? minutes : `${Math.floor(minutes / 60)}:${pad(minutes % 60)}`;
    return `${prefix}:${pad(seconds % 60)}`;
}

function formatTransferSubtitle(t) {
    switch (t.phase) {
    case 'connecting':
        return tr('Connecting to {0}', t.deviceName);
    case 'waiting':
        return tr('Waiting for {0}', t.deviceName) + '\n' + tr('Will resume automatically');
    case 'active': {
        const dir = t.incoming ? tr('From {0}', t.deviceName) : tr('To {0}', t.deviceName);
        if (t.total > 0) {
            const pct = Math.min(100, Math.max(0, Math.round((t.done / t.total) * 100)));
            const progress = tr('{0} · {1}% of {2}', dir, pct, formatSize(t.total));
            if (t.bytesPerSecond > 0 && t.secondsRemaining > 0)
                return progress + '\n' + tr('{0}/s · {1} remaining',
                    formatSize(t.bytesPerSecond), formatDuration(t.secondsRemaining));
            return progress;
        }
        return dir;
    }
    case 'done': {
        const dir = t.incoming ? tr('From {0}', t.deviceName) : tr('Sent to {0}', t.deviceName);
        if (t.text) {
            const preview = t.text.replace(/\s+/g, ' ').trim();
            const short = preview.length > 60 ? `${preview.slice(0, 57)}…` : preview;
            return `${dir} · ${short}`;
        }
        return dir;
    }
    case 'failed':
        return t.error
            ? `${t.deviceName} · ${t.error}`
            : tr('Failed with {0}', t.deviceName);
    case 'cancelled':
        return tr('Cancelled · {0}', t.deviceName);
    default:
        return t.deviceName;
    }
}

function transferIconName(t) {
    if (t.phase === 'failed')
        return 'dialog-error-symbolic';
    if (t.phase === 'done')
        return 'object-select-symbolic';
    return t.incoming ? 'folder-download-symbolic' : 'document-send-symbolic';
}

export const SeloWindow = GObject.registerClass(
class SeloWindow extends Adw.ApplicationWindow {
    _init(application) {
        super._init({
            application,
            title: 'Selo',
            default_width: 460,
            default_height: 580,
            width_request: 340,
            height_request: 360,
        });

        this._devices = [];
        this._devicesKey = null;
        this._transfers = new Map();
        this._transferOrder = [];
        this._deviceName = '';
        this._downloadFolder = '';
        this._continuity = {};
        this._continuityRows = new Map();
        this._pairingActive = false;
        this._pairingLink = '';
        this._daemonAvailable = false;
        this._pendingRequest = null;
        this._serviceRow = null;
        this._serviceSyncing = false;
        this._serviceBusy = false;

        this._deviceRows = [];
        this._transferRows = new Map();

        this._toastOverlay = new Adw.ToastOverlay();
        this._navView = new Adw.NavigationView();
        this._toastOverlay.set_child(this._navView);
        this.set_content(this._toastOverlay);

        this._buildActions();
        this._buildMainPage();
        this._buildPairPage();

        this._navView.add(this._mainPage);

        this._navView.connect('popped', (_view, page) => {
            if (page === this._pairPage)
                this._stopPairingSession();
        });

        this.connect('close-request', () => {
            if (this._pairingActive) {
                this._pairingActive = false;
                this._client?.stopPairing()
                    .catch(() => {})
                    .finally(() => {
                        this._client?.destroy();
                        this._client = null;
                        this.destroy();
                    });
                return true;
            }
            this._cleanup();
            return false;
        });

        this._client = new SeloClient({
            onDaemonAppeared: () => this._loadAll(),
            onDaemonVanished: () => {
                this._daemonAvailable = false;
                this._daemonVersion = null;
                this._devices = [];
                this._devicesKey = null;
                this._transfers.clear();
                this._transferOrder = [];
                this._mainStack.set_visible_child_name('loading');
                this._syncMainStack();
            },
            onDevicesChanged: () => this._refreshDevices(),
            onTransferChanged: t => this._onTransferChanged(t),
            onPaired: name => this._onDevicePaired(name),
            onRelayWarning: message => this._toast(message),
            onPropertiesChanged: props => this._applyProperties(props),
        });
        this._client.start();
    }

    _applyProperties(props) {
        this._deviceName = props.deviceName ?? this._deviceName;
        this._downloadFolder = props.downloadFolder ?? this._downloadFolder;
        for (const {key} of CONTINUITY) {
            if (typeof props[key] === 'boolean')
                this._setContinuity(key, props[key]);
        }
    }

    // Stored before the switch moves, which is how its handler tells this
    // from a click.
    _setContinuity(key, enabled) {
        this._continuity[key] = enabled;
        const row = this._continuityRows.get(key);
        if (row)
            row.active = enabled;
    }

    _cleanup() {
        if (this._pairingActive) {
            this._pairingActive = false;
            this._client?.stopPairing().catch(() => {});
        }
        this._client?.destroy();
        this._client = null;
    }

    _buildActions() {
        const pairAction = new Gio.SimpleAction({name: 'pair', enabled: false});
        pairAction.connect('activate', () => this.openPairPage());
        this.add_action(pairAction);

        const prefsAction = new Gio.SimpleAction({name: 'preferences', enabled: false});
        prefsAction.connect('activate', () => this._openPreferences());
        this.add_action(prefsAction);

        const aboutAction = new Gio.SimpleAction({name: 'about'});
        aboutAction.connect('activate', () => this._openAbout());
        this.add_action(aboutAction);

        const closeAction = new Gio.SimpleAction({name: 'close'});
        closeAction.connect('activate', () => this.close());
        this.add_action(closeAction);
    }

    _buildMainPage() {
        const toolbar = new Adw.ToolbarView();
        const header = new Adw.HeaderBar();

        const addButton = new Gtk.Button({
            icon_name: 'list-add-symbolic',
            tooltip_text: tr('Add device'),
            action_name: 'win.pair',
        });
        addButton.update_property([Gtk.AccessibleProperty.LABEL], [tr('Add device')]);
        header.pack_start(addButton);
        this._onceButton = new Gtk.Button({label: tr('One-time transfer'), sensitive: false});
        this._onceButton.connect('clicked', () => this.openOneTime());
        header.pack_start(this._onceButton);

        const menu = new Gio.Menu();
        menu.append(tr('Preferences'), 'win.preferences');
        menu.append(tr('About Selo'), 'win.about');

        const menuButton = new Gtk.MenuButton({
            icon_name: 'open-menu-symbolic',
            tooltip_text: tr('Main menu'),
            menu_model: menu,
            primary: true,
        });
        menuButton.update_property([Gtk.AccessibleProperty.LABEL], [tr('Main menu')]);
        header.pack_end(menuButton);

        toolbar.add_top_bar(header);

        this._selection = new Adw.Banner({button_label: tr('Cancel'), use_markup: false});
        this._selection.connect('button-clicked', () => this.selectFiles([]));
        toolbar.add_top_bar(this._selection);

        this._desktopNotice = new Adw.Banner({button_label: tr('Dismiss'), use_markup: false});
        this._desktopNotice.connect('button-clicked', () => this._desktopNotice.revealed = false);
        toolbar.add_top_bar(this._desktopNotice);

        this._mainStack = new Gtk.Stack({
            transition_type: Gtk.StackTransitionType.CROSSFADE,
        });
        this._mainStack.add_named(new Gtk.Spinner({
            spinning: true, halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER,
        }), 'loading');
        this._mainStack.add_named(this._buildSetupPage(), 'setup');

        // Empty state
        const emptyStatus = new Adw.StatusPage({
            icon_name: 'io.github.fariszr.Selo-symbolic',
            title: tr('No devices yet'),
            description: tr('Pair a phone or computer to send files between them.'),
        });
        const emptyAddBtn = new Gtk.Button({
            label: tr('Add device'),
            halign: Gtk.Align.CENTER,
            action_name: 'win.pair',
        });
        emptyAddBtn.add_css_class('suggested-action');
        emptyAddBtn.add_css_class('pill');
        emptyStatus.set_child(emptyAddBtn);
        this._mainStack.add_named(emptyStatus, 'empty');

        // Unavailable daemon state
        this._offlineStatus = new Adw.StatusPage({
            icon_name: 'network-offline-symbolic',
            title: tr('Service unavailable'),
            description: tr('Could not reach the Selo background service.'),
        });
        const offlineActions = new Gtk.Box({
            orientation: Gtk.Orientation.HORIZONTAL,
            spacing: 12,
            halign: Gtk.Align.CENTER,
        });
        this._enableServiceBtn = new Gtk.Button({
            label: tr('Start service'),
        });
        this._enableServiceBtn.add_css_class('suggested-action');
        this._enableServiceBtn.add_css_class('pill');
        this._enableServiceBtn.connect('clicked', () => this._toggleService(true));
        offlineActions.append(this._enableServiceBtn);

        this._retryBtn = new Gtk.Button({
            label: tr('Try again'),
        });
        this._retryBtn.add_css_class('pill');
        this._retryBtn.connect('clicked', () => this._loadAll());
        offlineActions.append(this._retryBtn);

        this._offlineStatus.set_child(offlineActions);
        this._mainStack.add_named(this._offlineStatus, 'offline');

        // Content list (devices + recent transfers)
        const scrolled = new Gtk.ScrolledWindow({
            hscrollbar_policy: Gtk.PolicyType.NEVER,
            vexpand: true,
        });
        const clamp = new Adw.Clamp({
            maximum_size: 560,
            tightening_threshold: 360,
            margin_top: 18,
            margin_bottom: 24,
            margin_start: 12,
            margin_end: 12,
        });
        const contentBox = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 24,
        });

        this._devicesGroup = new Adw.PreferencesGroup({
            title: tr('Devices'),
            description: tr('Select a device or drop files on it to send.'),
        });
        this._sendAllBtn = new Gtk.Button({
            label: tr('Send to all'),
            tooltip_text: tr('Send files to all devices'),
            valign: Gtk.Align.CENTER,
            visible: false,
        });
        this._sendAllBtn.add_css_class('flat');
        this._sendAllBtn.connect('clicked', () => this._chooseAndSend(this._devices.filter(d => d.receives.includes('file'))));
        this._devicesGroup.set_header_suffix(this._sendAllBtn);
        contentBox.append(this._devicesGroup);

        this._transfersGroup = new Adw.PreferencesGroup({
            title: tr('Recent transfers'),
            visible: false,
        });
        this._clearBtn = new Gtk.Button({
            label: tr('Clear'),
            valign: Gtk.Align.CENTER,
            visible: false,
        });
        this._clearBtn.add_css_class('flat');
        this._clearBtn.connect('clicked', () => this._clearFinished());
        this._transfersGroup.set_header_suffix(this._clearBtn);
        contentBox.append(this._transfersGroup);

        clamp.set_child(contentBox);
        scrolled.set_child(clamp);
        this._mainStack.add_named(scrolled, 'content');

        toolbar.set_content(this._mainStack);

        this._mainPage = new Adw.NavigationPage({
            tag: 'main',
            title: 'Selo',
            child: toolbar,
        });
    }

    _buildSetupPage() {
        const page = new Adw.StatusPage({
            icon_name: 'io.github.fariszr.Selo',
            title: tr('Set up Selo'),
            description: tr('Selo needs a background service to send and receive files. Run these {0} commands in a terminal to install it.',
                'Bash'),
        });
        const box = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 16,
            halign: Gtk.Align.CENTER,
        });
        const commands = new Gtk.Label({
            label: INSTALL_COMMANDS,
            selectable: true,
            wrap: true,
            wrap_mode: Pango.WrapMode.WORD_CHAR,
            xalign: 0,
            css_classes: ['monospace', 'card', 'selo-install-commands'],
        });
        box.append(commands);
        const actions = new Gtk.Box({spacing: 12, halign: Gtk.Align.CENTER});
        const copy = new Gtk.Button({
            label: tr('Copy commands'),
            css_classes: ['pill', 'suggested-action'],
        });
        copy.connect('clicked', () => {
            this.get_clipboard().set(INSTALL_COMMANDS);
            this._toast(tr('Commands copied'));
        });
        actions.append(copy);
        const retry = new Gtk.Button({label: tr('Check again'), css_classes: ['flat']});
        retry.connect('clicked', async () => {
            await this._loadAll();
            if (this._client && !this._daemonAvailable)
                this._toast(tr('Still waiting for the Selo service'));
        });
        actions.append(retry);
        box.append(actions);
        box.append(new Gtk.Label({
            label: tr('Selo will connect automatically.') + '\n' +
                '<a href="https://github.com/FarisZR/selo/blob/main/linux/README.md">' + tr('Installation guide') + '</a>',
            use_markup: true,
            wrap: true,
            justify: Gtk.Justification.CENTER,
        }));
        page.child = box;
        return page;
    }

    _buildPairPage() {
        const toolbar = new Adw.ToolbarView();
        toolbar.add_top_bar(new Adw.HeaderBar());

        const scrolled = new Gtk.ScrolledWindow({
            hscrollbar_policy: Gtk.PolicyType.NEVER,
            vexpand: true,
        });
        const clamp = new Adw.Clamp({
            maximum_size: 460,
            tightening_threshold: 340,
            margin_top: 18,
            margin_bottom: 24,
            margin_start: 12,
            margin_end: 12,
        });
        const box = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 20,
        });

        // QR card
        const qrSection = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 12,
            halign: Gtk.Align.CENTER,
        });

        this._qrFrame = new Gtk.Box({
            halign: Gtk.Align.CENTER,
            valign: Gtk.Align.CENTER,
        });
        this._qrFrame.add_css_class('selo-qr-frame');

        this._qrStack = new Gtk.Stack({
            transition_type: Gtk.StackTransitionType.CROSSFADE,
        });

        const spinnerBox = new Gtk.Box({
            width_request: 224,
            height_request: 224,
            halign: Gtk.Align.CENTER,
            valign: Gtk.Align.CENTER,
        });
        spinnerBox.append(new Adw.Spinner({
            halign: Gtk.Align.CENTER,
            valign: Gtk.Align.CENTER,
            hexpand: true,
            vexpand: true,
        }));
        this._qrStack.add_named(spinnerBox, 'loading');

        this._qrWidget = new QrCodeWidget();
        this._qrStack.add_named(this._qrWidget, 'qr');

        this._qrErrorLabel = new Gtk.Label({
            label: tr('Could not generate pairing code.'),
            wrap: true,
            width_request: 224,
            height_request: 224,
            halign: Gtk.Align.CENTER,
            valign: Gtk.Align.CENTER,
        });
        this._qrStack.add_named(this._qrErrorLabel, 'error');

        this._qrFrame.append(this._qrStack);
        qrSection.append(this._qrFrame);

        const qrHint = new Gtk.Label({
            label: tr('Scan with Selo on a device you trust. It will join your network and can send files without asking.'),
            wrap: true,
            justify: Gtk.Justification.CENTER,
        });
        qrHint.add_css_class('dim-label');
        qrSection.append(qrHint);

        this._copyLinkBtn = new Gtk.Button({
            label: tr('Copy pairing link'),
            halign: Gtk.Align.CENTER,
            sensitive: false,
        });
        this._copyLinkBtn.add_css_class('flat');
        this._copyLinkBtn.connect('clicked', () => {
            if (!this._pairingLink)
                return;
            this.get_clipboard().set(this._pairingLink);
            this._toast(tr('Pairing link copied'));
        });
        qrSection.append(this._copyLinkBtn);
        box.append(qrSection);

        // Paste a link group
        const linkGroup = new Adw.PreferencesGroup({
            title: tr('Or paste a link'),
        });

        this._linkEntry = new Adw.EntryRow({
            title: tr('Pairing link'),
            show_apply_button: false,
        });
        this._linkEntry.connect('entry-activated', () => this._submitPairLink());

        this._pairSubmitBtn = new Gtk.Button({
            label: tr('Pair'),
            valign: Gtk.Align.CENTER,
            sensitive: false,
        });
        this._pairSubmitBtn.add_css_class('suggested-action');
        this._pairSubmitBtn.connect('clicked', () => this._submitPairLink());
        this._linkEntry.add_suffix(this._pairSubmitBtn);

        this._linkEntry.connect('notify::text', () => {
            const hasText = this._linkEntry.get_text().trim().length > 0;
            this._pairSubmitBtn.sensitive = hasText && !this._pairingInFlight;
        });

        linkGroup.add(this._linkEntry);
        box.append(linkGroup);

        clamp.set_child(box);
        scrolled.set_child(clamp);
        toolbar.set_content(scrolled);

        this._pairPage = new Adw.NavigationPage({
            tag: 'pair',
            title: tr('Add device'),
            child: toolbar,
        });
    }

    openPairPage() {
        if (this._navView.visible_page !== this._pairPage)
            this._navView.push(this._pairPage);
        this._startPairingSession();
    }

    // Pairing and one-time links may be the first thing a new user opens.
    openRequest(link) {
        if (!this._daemonAvailable) {
            this._pendingRequest = link ?? '';
            return;
        }
        if (!link)
            return this.openPairPage();
        if (link.startsWith('selo://receive/'))
            return this.openOneTime(link);

        const dialog = new Adw.AlertDialog({
            heading: tr('Pair with this device?'),
            body: tr('Paired devices join your network and can share files and clipboard without asking.'),
        });
        dialog.add_response('cancel', tr('Cancel'));
        dialog.add_response('pair', tr('Pair'));
        dialog.set_response_appearance('pair', Adw.ResponseAppearance.SUGGESTED);
        dialog.set_default_response('pair');
        dialog.set_close_response('cancel');

        dialog.connect('response', (_dlg, response) => {
            if (response === 'pair')
                this._pairWithLink(link.trim());
        });
        dialog.present(this);
    }

    async _loadAll() {
        try {
            const devices = await this._client.listDevices();
            const transfers = await this._client.listTransfers();
            const props = await this._client.getProperties();
            this._daemonAvailable = true;
            this._devices = devices;
            this._daemonVersion = props.version ?? null;
            this._applyProperties(props);

            this._transfers.clear();
            this._transferOrder = [];
            for (const t of transfers) {
                this._transfers.set(t.id, t);
                this._transferOrder.push(t.id);
            }
            this._renderMainState();
        } catch {
            this._daemonAvailable = false;
            this._renderMainState();
            return;
        }
        // Also cover custom Flatpak installations and sessions where the
        // service started before the desktop was available.
        if (GLib.getenv('FLATPAK_ID') === 'io.github.fariszr.Selo') {
            const session = GLib.getenv('XDG_CURRENT_DESKTOP') || GLib.getenv('XDG_SESSION_DESKTOP')
                || GLib.getenv('DESKTOP_SESSION');
            if (session) {
                this._client.ensureDesktop(session).then(notice => {
                    if (notice && this._client) {
                        this._desktopNotice.title = notice;
                        this._desktopNotice.revealed = true;
                    }
                }).catch(err => console.warn(cleanBusError(err)));
            }
        }
        if (this._pendingRequest !== null) {
            const link = this._pendingRequest;
            this._pendingRequest = null;
            this.openRequest(link);
        }
    }

    async _refreshDevices() {
        try {
            this._devices = await this._client.listDevices();
            this._daemonAvailable = true;
            if (this._syncMainStack())
                this._rebuildDevicesGroup();
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    async _refreshTransfers() {
        try {
            const transfers = await this._client.listTransfers();
            this._transfers.clear();
            this._transferOrder = [];
            for (const t of transfers) {
                this._transfers.set(t.id, t);
                this._transferOrder.push(t.id);
            }
            if (this._syncMainStack())
                this._rebuildTransfersGroup();
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    _onTransferChanged(transfer) {
        if (!transfer.id)
            return;
        this._daemonAvailable = true;
        if (this._receiver?.id === transfer.id)
            this._receiver.dialog.close();
        const known = this._transfers.has(transfer.id);
        this._transfers.set(transfer.id, transfer);
        if (!known) {
            this._transferOrder.unshift(transfer.id);
            if (this._syncMainStack())
                this._rebuildTransfersGroup();
            return;
        }
        const rowHandle = this._transferRows.get(transfer.id);
        if (rowHandle && rowHandle.phase === transfer.phase && isRunningPhase(transfer.phase)) {
            rowHandle.update(transfer);
        } else if (this._syncMainStack()) {
            this._rebuildTransfersGroup();
        }
    }

    _onDevicePaired(name) {
        this._refreshDevices();
        if (this._navView.visible_page === this._pairPage) {
            this._pairingActive = false;
            this._navView.pop();
        }
        this._toast(tr('Paired with {0}', name));
    }

    async _updateOfflineStatus() {
        if (!this._client)
            return;
        // Only offer installation when the helper or service is missing.
        const status = await this._client.getServiceStatus().catch(err =>
            err.matches?.(Gio.DBusError, Gio.DBusError.SERVICE_UNKNOWN) ? {installed: false} : null);
        if (!this._client || this._daemonAvailable)
            return;
        if (status?.installed === false) {
            this._mainStack.set_visible_child_name('setup');
            return;
        }
        this._mainStack.set_visible_child_name('offline');
        this._enableServiceBtn.visible = Boolean(status);
        this._retryBtn.visible = !status?.disabled;
        if (status?.disabled) {
            this._offlineStatus.title = tr('Background service is off');
            this._offlineStatus.description =
                tr('Turn on the background service to send and receive files.');
            this._enableServiceBtn.label = tr('Enable service');
        } else {
            this._offlineStatus.title = tr('Service unavailable');
            this._offlineStatus.description = tr('Could not reach the Selo background service.');
            this._enableServiceBtn.label = tr('Start service');
        }
    }

    async _toggleService(enabled) {
        if (this._serviceBusy)
            return;
        this._serviceBusy = true;
        this._enableServiceBtn.sensitive = false;
        if (this._serviceRow)
            this._serviceRow.sensitive = false;
        try {
            await this._client.setServiceEnabled(enabled);
            this._toast(enabled ? tr('Background service enabled') : tr('Background service disabled'));
            if (enabled) {
                await this._loadAll();
            } else {
                this._daemonAvailable = false;
                this._syncMainStack();
            }
        } catch (err) {
            this._setServiceRowActive(!enabled);
            this._toast(cleanBusError(err));
        } finally {
            this._serviceBusy = false;
            this._enableServiceBtn.sensitive = true;
            if (this._serviceRow)
                this._serviceRow.sensitive = true;
        }
    }

    _setServiceRowActive(active) {
        if (!this._serviceRow)
            return;
        this._serviceSyncing = true;
        this._serviceRow.active = active;
        this._serviceSyncing = false;
    }

    _syncMainStack() {
        this.lookup_action('pair').enabled = this._daemonAvailable;
        this.lookup_action('preferences').enabled = this._daemonAvailable;
        this._onceButton.sensitive = this._daemonAvailable;
        this._desktopNotice.visible = this._daemonAvailable && !this._selection.revealed;
        if (!this._daemonAvailable) {
            this._updateOfflineStatus();
            return false;
        }

        if (this._devices.length === 0 && this._transferOrder.length === 0) {
            this._mainStack.set_visible_child_name('empty');
            return false;
        }

        this._mainStack.set_visible_child_name('content');
        return true;
    }

    _renderMainState() {
        if (!this._syncMainStack())
            return;
        this._rebuildDevicesGroup();
        this._rebuildTransfersGroup();
    }

    _rebuildDevicesGroup() {
        const key = devicesKey(this._devices);
        if (key === this._devicesKey) {
            // New rows would lose the keyboard focus with every few percent.
            this._deviceRows.forEach((row, i) => (row.subtitle = deviceStatus(this._devices[i])));
            return;
        }
        this._devicesKey = key;

        for (const row of this._deviceRows)
            this._devicesGroup.remove(row);
        this._deviceRows = [];

        this._devicesGroup.visible = this._devices.length > 0;
        this._sendAllBtn.visible = this._devices.filter(d => d.receives.includes('file')).length > 1;

        for (const device of this._devices) {
            const [ringing] = device.ring ?? [];
            const row = new Adw.ActionRow({
                title: device.name,
                subtitle: deviceStatus(device),
                activatable: device.receives.includes('file'),
                use_markup: false,
            });

            row.add_prefix(new Gtk.Image({
                icon_name: deviceIconName(device.kind),
                valign: Gtk.Align.CENTER,
            }));

            const actions = new Gtk.Box({
                spacing: 4,
                valign: Gtk.Align.CENTER,
            });

            const clipBtn = new Gtk.Button({
                icon_name: 'edit-paste-symbolic',
                tooltip_text: tr('Send clipboard'),
                visible: ['text', 'clipboard', 'clipboard_image'].some(name => device.receives.includes(name)),
                valign: Gtk.Align.CENTER,
            });
            clipBtn.add_css_class('flat');
            clipBtn.update_property(
                [Gtk.AccessibleProperty.LABEL],
                [tr('Send clipboard to {0}', device.name)]
            );
            clipBtn.connect('clicked', () => this._sendClipboard(device));
            actions.append(clipBtn);

            if (device.ring && device.receives.includes('ring')) {
                const ringBtn = new Gtk.Button({
                    icon_name: ringing ? 'media-playback-stop-symbolic' : 'alarm-symbolic',
                    tooltip_text: ringing ? tr('Stop ringing') : tr('Ring to find it'),
                    valign: Gtk.Align.CENTER,
                });
                ringBtn.add_css_class('flat');
                ringBtn.update_property(
                    [Gtk.AccessibleProperty.LABEL],
                    [ringing ? tr('Stop ringing {0}', device.name) : tr('Ring {0}', device.name)]
                );
                ringBtn.connect('clicked', () => {
                    this._client.ring(device.id, !ringing)
                        .catch(err => this._toast(cleanBusError(err)));
                });
                actions.append(ringBtn);
            }

            const shareBtn = new Gtk.Button({
                icon_name: 'emblem-system-symbolic',
                tooltip_text: tr('Sharing settings'),
                valign: Gtk.Align.CENTER,
            });
            shareBtn.add_css_class('flat');
            shareBtn.update_property(
                [Gtk.AccessibleProperty.LABEL],
                [tr('Sharing settings for {0}', device.name)]
            );
            shareBtn.connect('clicked', () => this._openDeviceSharing(device));
            actions.append(shareBtn);

            const removeBtn = new Gtk.Button({
                icon_name: 'user-trash-symbolic',
                tooltip_text: tr('Remove device'),
                valign: Gtk.Align.CENTER,
            });
            removeBtn.add_css_class('flat');
            removeBtn.update_property(
                [Gtk.AccessibleProperty.LABEL],
                [tr('Remove {0}', device.name)]
            );
            removeBtn.connect('clicked', () => this._confirmRemoveDevice(device));
            actions.append(removeBtn);

            row.add_suffix(actions);
            row.connect('activated', () => this._chooseAndSend([device]));

            // Accept files dragged onto the device row.
            const dropTarget = Gtk.DropTarget.new(Gdk.FileList.$gtype, Gdk.DragAction.COPY);
            dropTarget.connect('enter', () => {
                row.add_css_class('selo-drop-hover');
                return Gdk.DragAction.COPY;
            });
            dropTarget.connect('leave', () => {
                row.remove_css_class('selo-drop-hover');
            });
            dropTarget.connect('drop', (_target, value) => {
                row.remove_css_class('selo-drop-hover');
                const files = value?.get_files?.() ?? [];
                const uris = [];
                for (const file of files) {
                    if (file.get_path() !== null)
                        uris.push(file.get_uri());
                }
                if (uris.length === 0) {
                    this._toast(tr('Only local files can be sent'));
                    return false;
                }
                this._sendFiles([device], uris);
                return true;
            });
            if (device.receives.includes('file'))
                row.add_controller(dropTarget);

            this._devicesGroup.add(row);
            this._deviceRows.push(row);
        }
    }

    _rebuildTransfersGroup() {
        for (const handle of this._transferRows.values())
            this._transfersGroup.remove(handle.row);
        this._transferRows.clear();

        const transfers = this._transferOrder
            .map(id => this._transfers.get(id))
            .filter(Boolean);

        // Running transfers first, then most recent finished.
        transfers.sort((a, b) => Number(isRunningPhase(b.phase)) - Number(isRunningPhase(a.phase)));

        this._transfersGroup.visible = transfers.length > 0;
        this._clearBtn.visible = transfers.some(t => isFinalPhase(t.phase));

        for (const t of transfers) {
            const handle = this._createTransferRow(t);
            this._transfersGroup.add(handle.row);
            this._transferRows.set(t.id, handle);
        }
    }

    _createTransferRow(t) {
        const row = new Adw.ActionRow({
            title: t.title || tr('Transfer'),
            subtitle: formatTransferSubtitle(t),
            use_markup: false,
            activatable: false,
        });

        const icon = new Gtk.Image({
            icon_name: transferIconName(t),
            valign: Gtk.Align.CENTER,
        });
        if (t.phase === 'failed')
            icon.add_css_class('error');
        else if (t.phase === 'done')
            icon.add_css_class('success');
        row.add_prefix(icon);

        let progressBar = null;
        if (isRunningPhase(t.phase)) {
            const suffixBox = new Gtk.Box({
                spacing: 8,
                valign: Gtk.Align.CENTER,
            });

            if (t.phase === 'active' && t.total > 0) {
                progressBar = new Gtk.ProgressBar({
                    fraction: Math.min(1, Math.max(0, t.done / t.total)),
                    width_request: 72,
                    valign: Gtk.Align.CENTER,
                });
                progressBar.add_css_class('selo-transfer-progress');
                suffixBox.append(progressBar);
            }

            const cancelBtn = new Gtk.Button({
                icon_name: 'process-stop-symbolic',
                tooltip_text: tr('Cancel'),
                valign: Gtk.Align.CENTER,
            });
            cancelBtn.add_css_class('flat');
            cancelBtn.update_property(
                [Gtk.AccessibleProperty.LABEL],
                [tr('Cancel {0}', t.title || tr('transfer'))]
            );
            cancelBtn.connect('clicked', () => this._cancelTransfer(t.id));
            suffixBox.append(cancelBtn);
            row.add_suffix(suffixBox);
        } else if (t.phase === 'done') {
            const suffixBox = new Gtk.Box({
                spacing: 4,
                valign: Gtk.Align.CENTER,
            });

            if (t.text) {
                if (isLink(t.text)) {
                    const openBtn = new Gtk.Button({
                        label: tr('Open'),
                        valign: Gtk.Align.CENTER,
                    });
                    openBtn.add_css_class('flat');
                    openBtn.connect('clicked', () => this._openUri(t.text.trim()));
                    suffixBox.append(openBtn);
                }
                const copyBtn = new Gtk.Button({
                    icon_name: 'edit-copy-symbolic',
                    tooltip_text: tr('Copy text'),
                    valign: Gtk.Align.CENTER,
                });
                copyBtn.add_css_class('flat');
                copyBtn.update_property([Gtk.AccessibleProperty.LABEL], [tr('Copy text')]);
                copyBtn.connect('clicked', () => {
                    this.get_clipboard().set(t.text);
                    this._toast(tr('Copied'));
                });
                suffixBox.append(copyBtn);
            } else if (t.incoming && t.saved.length > 0) {
                const openBtn = new Gtk.Button({
                    icon_name: 'folder-open-symbolic',
                    tooltip_text: tr('Open'),
                    valign: Gtk.Align.CENTER,
                });
                openBtn.add_css_class('flat');
                openBtn.update_property(
                    [Gtk.AccessibleProperty.LABEL],
                    [tr('Open {0}', t.title || tr('received files'))]
                );
                openBtn.connect('clicked', () => this._openSaved(t.saved));
                suffixBox.append(openBtn);
            }

            if (suffixBox.get_first_child())
                row.add_suffix(suffixBox);
        }

        return {
            row,
            phase: t.phase,
            update(next) {
                row.subtitle = formatTransferSubtitle(next);
                if (progressBar && next.total > 0)
                    progressBar.fraction = Math.min(1, Math.max(0, next.done / next.total));
            },
        };
    }

    openOneTime(initialLink = '') {
        const client = this._client;
        const dialog = new Adw.Dialog({
            title: tr('One-time transfer'), content_width: 400, content_height: 492,
        });
        const toolbar = new Adw.ToolbarView();
        toolbar.add_top_bar(new Adw.HeaderBar());
        dialog.child = toolbar;
        const body = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL, spacing: 16,
            margin_top: 12, margin_bottom: 24, margin_start: 24, margin_end: 24,
        });
        toolbar.content = new Gtk.ScrolledWindow({
            hscrollbar_policy: Gtk.PolicyType.NEVER, child: body,
        });
        const message = new Gtk.Label({wrap: true, visible: false});
        message.add_css_class('error');
        body.append(message);
        const showError = err => {
            message.label = cleanBusError(err);
            message.visible = true;
        };
        const form = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL, spacing: 12});
        body.append(form);
        const title = new Gtk.Label({label: tr('Send without pairing'), xalign: 0});
        title.add_css_class('title-3');
        form.append(title);
        const link = new Gtk.Entry({placeholder_text: tr('Paste a one-time link'), text: initialLink});
        form.append(link);
        const files = new Gtk.Button({label: tr('Choose files to send')});
        files.add_css_class('suggested-action');
        form.append(files);
        const text = new Gtk.Entry({placeholder_text: tr('Or enter text')});
        form.append(text);
        const sendText = new Gtk.Button({label: tr('Send text')});
        form.append(sendText);
        form.append(new Gtk.Separator({margin_top: 8, margin_bottom: 8}));
        const receive = new Gtk.Label({label: tr('Receive once'), xalign: 0});
        receive.add_css_class('title-3');
        form.append(receive);
        form.append(new Gtk.Label({
            label: tr('Let someone send files or text without adding them to your devices.'),
            xalign: 0, wrap: true,
        }));
        const show = new Gtk.Button({label: tr('Show code')});
        form.append(show);

        let active = true;
        let timer = 0;
        const update = () => {
            files.sensitive = link.text.trim().startsWith('selo://receive/');
            sendText.sensitive = files.sensitive && text.text.trim().length > 0;
        };
        link.connect('changed', update);
        text.connect('changed', update);
        update();
        const send = async (uris, value) => {
            if (!active)
                return;
            form.sensitive = false;
            try {
                await client.sendOnce(link.text.trim(), uris, value);
                dialog.close();
                await this._refreshTransfers();
            } catch (err) {
                showError(err);
                form.sensitive = true;
            }
        };
        files.connect('clicked', () => this._chooseAndSend([], uris => send(uris, '')));
        sendText.connect('clicked', () => send([], text.text));
        show.connect('clicked', async () => {
            form.sensitive = false;
            message.visible = false;
            try {
                const code = await client.startReceiving();
                if (!active) {
                    await client.stopReceiving(code.id);
                    return;
                }
                this._receiver = {id: code.id, dialog};
                form.visible = false;
                const qr = new QrCodeWidget();
                qr.update_property([Gtk.AccessibleProperty.LABEL], [tr('One-time transfer code')]);
                qr.setCode(code.width, code.modules);
                body.append(qr);
                body.append(new Gtk.Label({
                    label: tr('Anyone with this code can send one transfer. Keep this window open. The code expires in 10 minutes.'),
                    wrap: true, justify: Gtk.Justification.CENTER,
                }));
                const copy = new Gtk.Button({label: tr('Copy link')});
                copy.add_css_class('suggested-action');
                copy.connect('clicked', () => {
                    this.get_clipboard().set(code.link);
                    copy.label = tr('Link copied');
                });
                body.append(copy);
                timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 600, () => {
                    timer = 0;
                    dialog.close();
                    this._toast(tr('Code expired. Show a new code to receive.'));
                    return GLib.SOURCE_REMOVE;
                });
            } catch (err) {
                showError(err);
                form.sensitive = true;
            }
        });
        dialog.connect('closed', () => {
            active = false;
            if (timer)
                GLib.source_remove(timer);
            if (this._receiver?.dialog === dialog) {
                client.stopReceiving(this._receiver.id).catch(err => this._toast(cleanBusError(err)));
                this._receiver = null;
            }
        });
        dialog.present(this);
    }

    // Dolphin passes host paths. Only the daemon needs to open them.
    selectFiles(paths) {
        this._selectedFiles = paths;
        this._selection.revealed = paths.length > 0;
        this._desktopNotice.visible = this._daemonAvailable && !this._selection.revealed;
        if (paths.length)
            this._selection.title = paths.length === 1
                ? tr('Choose a device for {0}', GLib.path_get_basename(paths[0]))
                : tr('Choose a device for {0} items', paths.length);
    }

    _chooseAndSend(devices, onSelected = null) {
        if (!onSelected && this._selectedFiles?.length) {
            const paths = this._selectedFiles;
            this.selectFiles([]);
            return this._sendFiles(devices, paths);
        }
        const dialog = new Gtk.FileDialog({
            title: onSelected ? tr('Send without pairing') : tr('Send to {0}', devicesLabel(devices)),
            accept_label: tr('Send'),
        });
        dialog.open_multiple(this, null, (dlg, res) => {
            let list;
            try {
                list = dlg.open_multiple_finish(res);
            } catch (err) {
                if (!err.matches(Gtk.DialogError, Gtk.DialogError.DISMISSED))
                    this._toast(err.message);
                return;
            }
            const uris = [];
            for (let i = 0; i < list.get_n_items(); i++) {
                const file = list.get_item(i);
                if (file && file.get_path() !== null)
                    uris.push(file.get_uri());
            }
            if (uris.length === 0)
                this._toast(tr('Only local files can be sent'));
            else if (onSelected)
                onSelected(uris);
            else
                this._sendFiles(devices, uris);
        });
    }

    async _sendFiles(devices, uris) {
        try {
            if (devices.length === 1)
                await this._client.send(devices[0].id, uris);
            else
                await this._client.sendMany(devices.map(d => d.id), uris);
            this._toast(tr('Sending to {0}', devicesLabel(devices)));
            await this._refreshTransfers();
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    _sendClipboard(device) {
        const formats = this.get_clipboard().get_formats();
        const image = ['image/png', 'image/jpeg'].find(type => formats.contain_mime_type(type));
        const textTaken = device.receives.includes('text') || device.receives.includes('clipboard');
        const imageTaken = device.receives.includes('clipboard_image');
        const textAvailable = formats.contain_gtype(GObject.TYPE_STRING);
        if (image && imageTaken && (!textTaken || !textAvailable)) {
            this._sendImage(device, image);
            return;
        }
        if (!textTaken || !textAvailable) {
            this._toast(!image && !textAvailable ? tr('Clipboard has no text or image')
                : tr('{0} doesn’t accept this right now', device.name));
            return;
        }
        this.get_clipboard().read_text_async(null, (clipboard, res) => {
            let text;
            try {
                text = clipboard.read_text_finish(res);
            } catch {
                text = null;
            }
            if (!text || !text.length) {
                this._toast(tr('Clipboard has no text or image'));
                return;
            }
            // Browsers add the address of a copied picture.
            if (image && imageTaken &&
                /^(https?|file|data):\S*$/.test(text.trim())) {
                this._sendImage(device, image);
                return;
            }
            // The desktop normally queues an explicit send in the peer's history.
            const send = device.receives.includes('text')
                ? this._client.sendText(device.id, text)
                : this._client.pushClipboardTo([device.id], text);
            send.then(() => {
                this._toast(tr('Sending text to {0}', device.name));
                return this._refreshTransfers();
            }).catch(err => this._toast(cleanBusError(err)));
        });
    }

    _sendImage(device, type) {
        this.get_clipboard().read_async([type], GLib.PRIORITY_DEFAULT, null, async (clipboard, res) => {
            try {
                const [input] = clipboard.read_finish(res);
                const output = Gio.MemoryOutputStream.new_resizable();
                await output.splice_async(
                    input,
                    Gio.OutputStreamSpliceFlags.CLOSE_SOURCE | Gio.OutputStreamSpliceFlags.CLOSE_TARGET,
                    GLib.PRIORITY_DEFAULT,
                    null
                );
                await this._client.pushClipboardImageTo([device.id], output.steal_as_bytes());
                this._toast(tr('Sending image to {0}', device.name));
            } catch (err) {
                this._toast(cleanBusError(err));
            }
        });
    }

    async _cancelTransfer(transferId) {
        try {
            await this._client.cancel(transferId);
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    async _clearFinished() {
        try {
            await this._client.clearFinished();
            await this._refreshTransfers();
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    _openSaved(paths) {
        if (!paths.length)
            return;
        const target = paths.length === 1
            ? Gio.File.new_for_path(paths[0])
            : Gio.File.new_for_path(GLib.path_get_dirname(paths[0]));
        const launcher = new Gtk.FileLauncher({file: target});
        launcher.launch(this, null, (l, res) => {
            try {
                l.launch_finish(res);
            } catch (err) {
                this._toast(err.message);
            }
        });
    }

    _openUri(uri) {
        const launcher = new Gtk.UriLauncher({uri});
        launcher.launch(this, null, (l, res) => {
            try {
                l.launch_finish(res);
            } catch (err) {
                this._toast(err.message);
            }
        });
    }

    _confirmRemoveDevice(device) {
        const dialog = new Adw.AlertDialog({
            heading: tr('Remove {0}?', device.name),
            body: tr('Removing {0} disconnects it from all of your devices.', device.name),
        });
        dialog.add_response('cancel', tr('Cancel'));
        dialog.add_response('remove', tr('Remove'));
        dialog.set_response_appearance('remove', Adw.ResponseAppearance.DESTRUCTIVE);
        dialog.set_default_response('cancel');
        dialog.set_close_response('cancel');

        dialog.connect('response', (_dlg, response) => {
            if (response === 'remove')
                this._removeDevice(device);
        });
        dialog.present(this);
    }

    async _removeDevice(device) {
        try {
            await this._client.unpair(device.id);
            this._toast(tr('Removed {0}', device.name));
            await this._refreshDevices();
        } catch (err) {
            this._toast(cleanBusError(err));
        }
    }

    _leaveRow(dialog) {
        const row = new Adw.ActionRow({
            title: tr('Leave network'),
            subtitle: tr('Remove this device from all your devices'),
        });
        const button = new Gtk.Button({label: tr('Leave'), valign: Gtk.Align.CENTER});
        button.add_css_class('destructive-action');
        button.connect('clicked', async () => {
            if (!await this._confirmLeave(dialog, tr('Leave network?'),
                tr('All your devices will disconnect from this one, and waiting transfers will be cancelled. Received files stay. You can pair again any time.'),
                tr('Leave')))
                return;
            button.sensitive = false;
            row.subtitle = tr('Telling your other devices…');
            try {
                const left = await this._client.leave(false) ||
                    await this._confirmLeave(dialog, tr('None of your devices could be reached'),
                        tr('They will keep listing this device until you remove it on one of them.'),
                        tr('Leave anyway')) && await this._client.leave(true);
                if (left) {
                    dialog.close();
                    await this._refreshDevices();
                    return;
                }
            } catch (err) {
                dialog.add_toast(new Adw.Toast({title: cleanBusError(err)}));
            }
            button.sensitive = true;
            row.subtitle = tr('Remove this device from all your devices');
        });
        row.add_suffix(button);
        return row;
    }

    _confirmLeave(parent, heading, body, action) {
        const dialog = new Adw.AlertDialog({heading, body});
        dialog.add_response('cancel', tr('Cancel'));
        dialog.add_response('leave', action);
        dialog.set_response_appearance('leave', Adw.ResponseAppearance.DESTRUCTIVE);
        dialog.set_default_response('cancel');
        dialog.set_close_response('cancel');
        return new Promise(resolve => {
            dialog.connect('response', (_dlg, response) => resolve(response === 'leave'));
            dialog.present(parent);
        });
    }

    async _startPairingSession() {
        this._pairingActive = true;
        this._pairingLink = '';
        this._copyLinkBtn.sensitive = false;
        this._linkEntry.set_text('');
        this._qrWidget.clear();
        this._qrStack.set_visible_child_name('loading');

        try {
            const {link, width, modules} = await this._client.startPairing();
            if (!this._pairingActive) {
                this._client?.stopPairing().catch(() => {});
                return;
            }
            this._pairingLink = link;
            this._qrWidget.setCode(width, modules);
            this._qrStack.set_visible_child_name('qr');
            this._copyLinkBtn.sensitive = true;
        } catch (err) {
            if (!this._pairingActive)
                return;
            this._qrErrorLabel.label = cleanBusError(err);
            this._qrStack.set_visible_child_name('error');
        }
    }

    _stopPairingSession() {
        if (!this._pairingActive)
            return;
        this._pairingActive = false;
        this._pairingLink = '';
        this._qrWidget.clear();
        this._client?.stopPairing().catch(() => {});
    }

    _submitPairLink() {
        const link = this._linkEntry.get_text().trim();
        if (!link || this._pairingInFlight)
            return;
        this._pairWithLink(link);
    }

    async _pairWithLink(link) {
        this._pairingInFlight = true;
        this._linkEntry.sensitive = false;
        this._pairSubmitBtn.sensitive = false;

        try {
            const name = await this._client.pair(link);
            this._linkEntry.set_text('');
            if (this._navView.visible_page === this._pairPage)
                this._navView.pop();
            this._toast(tr('Paired with {0}', name));
            await this._refreshDevices();
        } catch (err) {
            this._toast(cleanBusError(err));
        } finally {
            this._pairingInFlight = false;
            this._linkEntry.sensitive = true;
            this._pairSubmitBtn.sensitive = this._linkEntry.get_text().trim().length > 0;
        }
    }

    _openDeviceSharing(device) {
        const dialog = new Adw.PreferencesDialog({
            title: device.name,
        });
        const page = new Adw.PreferencesPage();
        const group = new Adw.PreferencesGroup({
            title: tr('Share with this device'),
        });
        const current = {clipboard: true, notifications: true, calls: true, media: true};
        const images = device.receives.includes('clipboard_image');
        const text = device.receives.includes('clipboard');
        const items = [
            {key: 'clipboard', content: text ? 'clipboard' : 'clipboard_image', title: tr('Shared clipboard'),
                subtitle: text && images ? tr('Send copied text and images to this device')
                    : images ? tr('Image') : tr('Send copied text to this device')},
            {key: 'notifications', content: 'notification', title: tr('Notifications'), subtitle: tr('Send notifications to this device')},
            {key: 'calls', content: 'call', title: tr('Call alerts'), subtitle: tr('Send incoming call alerts to this device')},
            {key: 'media', content: 'media', title: tr('Media controls'), subtitle: tr('Let this device see and control what plays here')},
        ];
        const rows = new Map();
        let syncing = true;
        for (const item of items) {
            const row = new Adw.SwitchRow({
                title: item.title,
                use_markup: false,
                subtitle: !device.receives.includes(item.content)
                    ? tr('{0} doesn’t accept this right now', device.name) : item.subtitle,
                active: current[item.key],
                sensitive: false,
            });
            row.connect('notify::active', () => {
                if (syncing)
                    return;
                const previous = current[item.key];
                current[item.key] = row.active;
                this._client.setDeviceFeatures(device.id, current).catch(err => {
                    syncing = true;
                    current[item.key] = previous;
                    row.active = previous;
                    syncing = false;
                    this._toast(cleanBusError(err));
                });
            });
            rows.set(item.key, row);
            group.add(row);
        }
        syncing = false;
        this._client.getDeviceFeatures(device.id)
            .then(features => {
                syncing = true;
                for (const {key} of items) {
                    current[key] = features[key];
                    const row = rows.get(key);
                    row.active = Boolean(current[key]);
                    row.sensitive = current[key] !== undefined;
                }
                syncing = false;
            })
            .catch(err => this._toast(cleanBusError(err)));
        page.add(group);
        this._addNotificationApps(page, device.id, dialog);
        dialog.add(page);
        dialog.present(this);
    }

    async _addNotificationApps(page, deviceId, dialog) {
        const group = new Adw.PreferencesGroup({title: tr('Receive notifications from')});
        page.add(group);
        let allowNew, apps;
        try {
            [allowNew, apps] = await this._client.getNotificationApps(deviceId);
        } catch (err) {
            group.description = cleanBusError(err);
            return;
        }

        const rows = new Map();
        const describe = () => {
            group.description = allowNew ? tr('New apps are allowed.') : tr('New apps are blocked.');
            if (!apps.length)
                group.description += ' ' + tr('Apps appear here when this device sends a notification.');
        };
        describe();
        const buttons = new Gtk.Box({spacing: 8, margin_bottom: 8});
        const search = new Gtk.SearchEntry({placeholder_text: tr('Search apps'), hexpand: true});
        search.connect('search-changed', () => {
            const query = search.text.trim().toLowerCase();
            for (const [id, row] of rows)
                row.visible = row.title.toLowerCase().includes(query) || id.toLowerCase().includes(query);
        });
        if (apps.length)
            buttons.append(search);
        let saving = false;
        const save = async (id, enabled) => {
            if (saving)
                return;
            saving = true;
            group.sensitive = false;
            try {
                await this._client.setNotificationApp(deviceId, id, enabled);
                if (!id) {
                    allowNew = enabled;
                    describe();
                    for (const row of rows.values())
                        row.active = enabled;
                }
            } catch (err) {
                if (id)
                    rows.get(id).active = !enabled;
                dialog.add_toast(new Adw.Toast({title: cleanBusError(err)}));
            } finally {
                group.sensitive = true;
                saving = false;
            }
        };
        for (const [label, enabled] of [[tr('Allow all'), true], [tr('Block all'), false]]) {
            const button = new Gtk.Button({label});
            button.connect('clicked', () => save('', enabled));
            buttons.append(button);
        }
        group.add(buttons);
        apps.sort((a, b) => a[1].localeCompare(b[1]));
        for (const [id, label, active] of apps) {
            const row = new Adw.SwitchRow({
                title: label || id,
                subtitle: label === id ? '' : id,
                use_markup: false,
                active,
            });
            row.connect('notify::active', () => save(id, row.active));
            rows.set(id, row);
            group.add(row);
        }
    }

    _openPreferences() {
        const dialog = new Adw.PreferencesDialog({
            title: tr('Preferences'),
        });
        const page = new Adw.PreferencesPage();
        const group = new Adw.PreferencesGroup({
            title: tr('This computer'),
        });

        const nameRow = new Adw.EntryRow({
            title: tr('Device name'),
            text: this._deviceName,
            show_apply_button: true,
            sensitive: this._daemonAvailable,
        });
        nameRow.connect('apply', () => {
            const next = nameRow.get_text().trim();
            this._client.setDeviceName(next)
                .then(async () => {
                    const props = await this._client.getProperties();
                    this._deviceName = props.deviceName;
                    nameRow.set_text(this._deviceName);
                    this._toast(tr('Device name updated'));
                })
                .catch(err => this._toast(cleanBusError(err)));
        });
        group.add(nameRow);

        const relay = new Adw.EntryRow({
            title: tr('Relay server'), show_apply_button: true, sensitive: false,
            tooltip_text: tr('Enter an HTTPS iroh relay address. Leave blank for public relays.'),
        });
        group.add(relay);
        const refreshRelay = async () => {
            relay.text = await this._client.getRelay();
            relay.title = relay.text ? tr('Relay server') : tr('Relay server (public by default)');
            relay.sensitive = true;
        };
        relay.connect('apply', async () => {
            try {
                relay.sensitive = false;
                await this._client.setRelay(relay.text.trim());
                await refreshRelay();
                dialog.add_toast(new Adw.Toast({title: relay.text ? tr('Relay updated') : tr('Using public relays')}));
            } catch (err) {
                relay.sensitive = true;
                dialog.add_toast(new Adw.Toast({title: cleanBusError(err)}));
            }
        });
        refreshRelay().catch(err => dialog.add_toast(new Adw.Toast({title: cleanBusError(err)})));

        const folderRow = new Adw.ActionRow({
            title: tr('Download folder'),
            subtitle: this._downloadFolder || tr('Downloads'),
            use_markup: false,
        });
        const openFolderBtn = new Gtk.Button({
            icon_name: 'folder-open-symbolic',
            tooltip_text: tr('Open download folder'),
            valign: Gtk.Align.CENTER,
        });
        openFolderBtn.add_css_class('flat');
        openFolderBtn.update_property(
            [Gtk.AccessibleProperty.LABEL],
            [tr('Open download folder')]
        );
        openFolderBtn.connect('clicked', () => {
            if (this._downloadFolder)
                this._openSaved([this._downloadFolder]);
        });
        folderRow.add_suffix(openFolderBtn);
        group.add(folderRow);

        const serviceRow = new Adw.SwitchRow({
            title: tr('Background service'),
            subtitle: tr('Keep Selo running to send and receive files'),
            active: this._daemonAvailable,
            sensitive: false,
        });
        this._serviceRow = serviceRow;
        serviceRow.connect('notify::active', () => {
            if (this._serviceSyncing)
                return;
            this._toggleService(serviceRow.active);
        });
        this._client.getServiceStatus()
            .then(status => {
                if (this._serviceRow === serviceRow) {
                    this._setServiceRowActive(!status.disabled && (status.enabled || status.active));
                    serviceRow.sensitive = status.installed;
                }
            })
            .catch(() => {
                serviceRow.subtitle = tr('Install or update the Selo service on this computer');
            });
        group.add(serviceRow);

        // Only offer the switch when the service supports crash reporting.
        this._client.getCrashReporting().then(enabled => {
            const row = new Adw.SwitchRow({
                title: tr('Share crash reports'),
                subtitle: tr('Send crash type, app version and code locations to Sentry. No file contents or names.'),
                active: enabled,
            });
            row.connect('notify::active', async () => {
                if (!row.sensitive)
                    return;
                row.sensitive = false;
                try {
                    await this._client.setCrashReporting(row.active);
                } catch (err) {
                    row.active = !row.active;
                    dialog.add_toast(new Adw.Toast({title: cleanBusError(err)}));
                } finally {
                    row.sensitive = true;
                }
            });
            group.add(row);
        }).catch(() => {});

        page.add(group);
        if (GLib.getenv('FLATPAK_ID') === 'io.github.fariszr.Selo') {
            const integrations = new Adw.PreferencesGroup({
                title: tr('Desktop integration'),
                description: tr('Selo enables the extensions for your desktop automatically. They run outside the app. You may need to log out and back in.'),
            });
            integrations.add(this._integrationRow(dialog, 'Gnome', tr('GNOME Quick Settings and Files'),
                tr('Show Selo in Quick Settings and the Files menu')));
            integrations.add(this._integrationRow(dialog, 'Kde', tr('KDE Plasma and Dolphin'),
                tr('Show Selo in the system tray and Dolphin menu on Plasma 6.4 or later')));
            page.add(integrations);
        }
        page.add(this._buildContinuityGroup());
        if (this._devices.length > 0) {
            const leaving = new Adw.PreferencesGroup();
            leaving.add(this._leaveRow(dialog));
            page.add(leaving);
        }
        dialog.connect('closed', () => {
            this._continuityRows.clear();
            this._serviceRow = null;
        });
        dialog.add(page);
        dialog.present(this);
    }

    _integrationRow(dialog, desktop, title, subtitle) {
        const row = new Adw.SwitchRow({title, subtitle, sensitive: false, use_markup: false});
        const updateSubtitle = () => {
            row.subtitle = subtitle;
            if (desktop === 'Gnome' && row.active) {
                this._client.missingFilesPackage().then(pkg => {
                    if (pkg && row.active)
                        row.subtitle = tr('To send from Files, install {0} and restart Files.', pkg);
                }).catch(() => {});
            }
        };
        this._client.integrationInstalled(desktop).then(installed => {
            row.active = installed;
            updateSubtitle();
            row.sensitive = true;
            row.connect('notify::active', async () => {
                if (!row.sensitive)
                    return;
                row.sensitive = false;
                try {
                    await this._client.setIntegrationInstalled(desktop, row.active);
                    updateSubtitle();
                    this._desktopNotice.revealed = false;
                    dialog.add_toast(new Adw.Toast({title: tr('If nothing changes, log out and back in')}));
                } catch (err) {
                    row.active = !row.active;
                    dialog.add_toast(new Adw.Toast({title: cleanBusError(err)}));
                } finally {
                    row.sensitive = true;
                }
            });
        }).catch(() => {
            row.subtitle = tr('Install or update the Selo service on this computer');
        });
        return row;
    }

    _buildContinuityGroup() {
        const group = new Adw.PreferencesGroup({title: tr('Continuity')});
        for (const {key, title, subtitle, save} of CONTINUITY) {
            const row = new Adw.SwitchRow({
                title,
                subtitle,
                active: this._continuity[key] ?? false,
                sensitive: key in this._continuity,
            });
            row.connect('notify::active', () => {
                const enabled = row.active;
                if (enabled === this._continuity[key])
                    return;
                this._continuity[key] = enabled;
                save(this._client, enabled).catch(err => {
                    this._setContinuity(key, !enabled);
                    this._toast(cleanBusError(err));
                });
            });
            this._continuityRows.set(key, row);
            group.add(row);
        }
        return group;
    }

    _openAbout() {
        const about = new Adw.AboutDialog({
            application_name: 'Selo',
            application_icon: 'io.github.fariszr.Selo',
            version: APP_VERSION || this._daemonVersion || '',
            developer_name: 'FarisZR',
            website: 'https://getselo.app/',
            issue_url: 'https://github.com/FarisZR/selo/issues',
            license_type: Gtk.License.MIT_X11,
        });
        if (APP_VERSION && this._daemonVersion && this._daemonVersion !== APP_VERSION)
            about.comments = tr('The running service is version {0}.', this._daemonVersion);
        else if (this._daemonAvailable && !this._daemonVersion)
            about.comments = tr('The running service uses an older version of Selo.');
        about.present(this);
    }

    _toast(title) {
        this._toastOverlay.add_toast(new Adw.Toast({
            title,
            timeout: 3,
        }));
    }
});
