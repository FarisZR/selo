import Adw from 'gi://Adw?version=1';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk?version=4.0';
import {SeloClient} from 'file:///app/share/selo-app/bus.js';
import {SeloWindow} from 'file:///app/share/selo-app/window.js';

const app = new Adw.Application({
    application_id: 'io.github.fariszr.Selo',
    flags: Gio.ApplicationFlags.NON_UNIQUE,
});
app.register(null);
const win = new SeloWindow(app);
win.present();
if (ARGV[0] !== 'KDE')
    win.openRequest('selo://receive/test');

async function waitUntil(ready, description) {
    for (let i = 0; i < 150; i++) {
        if (ready())
            return;
        await new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            resolve();
            return GLib.SOURCE_REMOVE;
        }));
    }
    throw new Error(`Timed out waiting for ${description}`);
}

function waitForPage(name) {
    return waitUntil(() => win._mainStack.visible_child_name === name, `the ${name} page`);
}

function findCopyButton(widget) {
    if (widget instanceof Gtk.Button && widget.label === 'Copy commands')
        return widget;
    for (let child = widget.get_first_child(); child; child = child.get_next_sibling()) {
        const found = findCopyButton(child);
        if (found)
            return found;
    }
}

async function checkSetup() {
    // The Flatpak can update before a package manager upgrades the host service.
    const older = new SeloClient({});
    older._daemonOwner = ':1.23';
    let attempts = 0;
    older._call = async (_iface, method, _args, type) => {
        if (method === 'ListDevices') {
            if (++attempts === 1)
                throw new GLib.Error(Gio.IOErrorEnum, Gio.IOErrorEnum.TIMED_OUT, 'Starting');
            return new GLib.Variant('(a(sssb))', [[['abc', 'Phone', 'phone', true]]]);
        }
        const values = method === 'DeviceReceives' ? {abc: ['text']} : {};
        return new GLib.Variant(type.dup_string(), [values]);
    };
    const [device] = await older.listDevices();
    if (device.receives.join() !== 'text')
        throw new Error('Expected the receive list from the v0.9 service');

    await waitForPage('setup');
    if (win.visible_dialog || win.lookup_action('pair').enabled)
        throw new Error('A transfer or pairing action bypassed setup');
    findCopyButton(win._mainStack.visible_child).emit('clicked');
    Gio._promisify(Gdk.Clipboard.prototype, 'read_text_async', 'read_text_finish');
    const commands = await win.get_clipboard().read_text_async(null);
    if (commands !== 'curl -fsSL https://raw.githubusercontent.com/FarisZR/selo/main/linux/setup.sh | bash -s -- --cli')
        throw new Error('Incorrect service installation command');

    // Signal the host test to start the real daemon. No manual refresh.
    Gio.bus_own_name(Gio.BusType.SESSION, app.application_id + '.SetupTest',
        Gio.BusNameOwnerFlags.NONE, null, null, null);
    await waitForPage('empty');
    if (win.visible_dialog?.title !== 'One-time transfer' || !win.lookup_action('pair').enabled)
        throw new Error('The app did not resume the original request');

    const paths = ['/home/user/report & draft.pdf', '/media/Photos'];
    win.selectFiles(paths);
    if (!win._selection.revealed)
        throw new Error('Missing Dolphin selection');
    let sent;
    win._client.sendMany = async (ids, files) => { sent = {ids, files}; };
    await win._chooseAndSend([{id: 'phone'}, {id: 'laptop'}]);
    if (sent?.ids.join() !== 'phone,laptop' || sent.files.join() !== paths.join() || win._selection.revealed)
        throw new Error('Dolphin selection was not sent exactly once');
    win.selectFiles(paths);
    win._selection.emit('button-clicked');
    if (win._selectedFiles.length || win._selection.revealed)
        throw new Error('Cancelling kept the Dolphin selection');
}

if (ARGV[0] === 'KDE') {
    await waitForPage('empty');
    const tip = win._desktopNotice;
    await waitUntil(() => tip.revealed, 'the KDE setup tip');
    if (!tip.visible || !tip.title.includes('Dolphin') || !tip.title.includes('log out and back in')
        || tip.title.includes('nautilus') || win.visible_dialog)
        throw new Error('Missing or incorrect KDE setup tip');
    tip.emit('button-clicked');
    if (tip.revealed || await win._client.ensureDesktop('KDE'))
        throw new Error('The setup tip was not dismissed');
} else if (ARGV[0]) {
    await waitForPage('offline');
    if (!win._enableServiceBtn.visible || win._enableServiceBtn.label !== ARGV[0] || win.visible_dialog)
        throw new Error(`Expected an option to ${ARGV[0]}`);
} else {
    await checkSetup();
}
win.close();
