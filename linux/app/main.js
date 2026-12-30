import Adw from 'gi://Adw?version=1';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk?version=4.0';
import System from 'system';

import {SeloClient} from './bus.js';
import {tr} from './i18n.js';
import {ReplyWindow} from './reply.js';
import {SeloWindow} from './window.js';

const APP_ID = 'io.github.fariszr.Selo';

const APP_CSS = `
.selo-qr-frame {
    background-color: #ffffff;
    border-radius: 12px;
    padding: 12px;
    border: 1px solid rgba(0, 0, 0, 0.12);
}

.selo-drop-hover {
    outline: 2px solid var(--accent-bg-color, #3584e4);
    outline-offset: -2px;
    border-radius: 12px;
}

.selo-transfer-progress trough,
.selo-transfer-progress progress {
    min-height: 4px;
}

.selo-install-commands {
    padding: 12px 16px;
}
`;

function loadCssAndIcons() {
    const display = Gdk.Display.get_default();
    if (!display)
        return;

    const provider = new Gtk.CssProvider();
    provider.load_from_string(APP_CSS);
    Gtk.StyleContext.add_provider_for_display(
        display,
        provider,
        Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
    );

    // When run directly from the source tree, make our icons discoverable.
    const selfDir = Gio.File.new_for_uri(import.meta.url).get_parent();
    const repoIcons = selfDir?.get_parent()?.get_child('data')?.get_child('icons');
    if (repoIcons?.query_exists(null)) {
        Gtk.IconTheme.get_for_display(display).add_search_path(repoIcons.get_path());
    }
}

// The daemon owns io.github.fariszr.Selo on the session bus, so the UI app
// runs NON_UNIQUE to keep the same application_id for desktop/Wayland matching
// without colliding with the daemon's bus name.
const app = new Adw.Application({
    application_id: APP_ID,
    flags: Gio.ApplicationFlags.NON_UNIQUE | Gio.ApplicationFlags.HANDLES_COMMAND_LINE,
});

app.add_main_option(
    'pair',
    0,
    GLib.OptionFlags.NONE,
    GLib.OptionArg.NONE,
    tr('Open on the pairing page'),
    null
);

app.add_main_option('send', 0, GLib.OptionFlags.NONE, GLib.OptionArg.NONE,
    tr('Choose a device for the selected files'), null);

app.connect('startup', () => {
    loadCssAndIcons();
    app.set_accels_for_action('win.pair', ['<Control>n']);
    app.set_accels_for_action('win.preferences', ['<Control>comma']);
    app.set_accels_for_action('win.close', ['<Control>w', '<Control>q']);
});

app.connect('command-line', (_app, cmdline) => {
    const options = cmdline.get_options_dict();
    const openPair = options.contains('pair');

    const argv = cmdline.get_arguments().slice(1);
    const pairLink = argv.find(arg => arg.startsWith('selo://')) ?? null;
    const replyTo = pairLink?.match(/^selo:\/\/reply\/(\d+)$/);
    if (replyTo) {
        new ReplyWindow(app, Number(replyTo[1])).present();
        return 0;
    }

    let win = app.active_window;
    if (!win)
        win = new SeloWindow(app);
    win.present();

    if (options.contains('send') && argv.length && argv.every(path => GLib.path_is_absolute(path)))
        win.selectFiles(argv);
    else if (openPair || pairLink)
        win.openRequest(pairLink);

    return 0;
});

app.connect('activate', () => {
    let win = app.active_window;
    if (!win)
        win = new SeloWindow(app);
    win.present();
});

// GJS puts the exception text and stack in one field. Only retain a known
// module from this installation and its line number.
function errorLocation(message) {
    const directory = import.meta.url.slice(0, -'main.js'.length);
    for (const frame of message.split('\n').slice(1)) {
        const source = frame.split(`@${directory}`)[1];
        const match = source?.match(/^((?:main|window|reply|bus|qr|i18n)\.js):(\d{1,5}):\d+$/);
        if (match)
            return [match[1], Number(match[2])];
    }
    return ['gtk', 0];
}

async function reportError(component, line) {
    // A failed command-line handler may have left us without a window.
    app.hold();
    try {
        await new SeloClient({}).reportGuiError(component, line);
    } catch {
        // Reporting is optional, including on an older or stopped service.
    } finally {
        app.release();
    }
}

GLib.log_set_writer_func((level, fields) => {
    if (level & GLib.LogLevelFlags.LEVEL_CRITICAL) {
        const decoder = new TextDecoder();
        if (decoder.decode(fields.GLIB_DOMAIN) === 'Gjs') {
            const message = decoder.decode(fields.MESSAGE);
            if (message.startsWith('JS ERROR:'))
                reportError(...errorLocation(message));
        }
    }
    return GLib.LogWriterOutput.UNHANDLED;
});

let status;
try {
    status = app.run([System.programInvocationName, ...ARGV]);
} finally {
    GLib.log_set_writer_default();
}
System.exit(status);
