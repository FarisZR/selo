import Adw from 'gi://Adw?version=1';
import Gdk from 'gi://Gdk?version=4.0';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango';

import {tr} from './i18n.js';
import {cleanBusError, SeloClient} from './bus.js';

// Answers a notification of another device on desktops whose notifications
// have no text field. The service sends the reply and says how it went.
export const ReplyWindow = GObject.registerClass(
class ReplyWindow extends Adw.ApplicationWindow {
    _init(app, id) {
        super._init({
            application: app,
            title: tr('Reply'),
            default_width: 420,
            default_height: 260,
        });
        this._id = id;
        this._client = new SeloClient({});

        this._title = new Adw.WindowTitle({title: tr('Reply')});
        this._send = new Gtk.Button({label: tr('Send'), sensitive: false});
        this._send.add_css_class('suggested-action');
        this._send.connect('clicked', () => this._submit());
        const header = new Adw.HeaderBar({title_widget: this._title});
        header.pack_end(this._send);

        this._message = new Gtk.Label({
            xalign: 0,
            wrap: true,
            wrap_mode: Pango.WrapMode.WORD_CHAR,
            lines: 6,
            ellipsize: Pango.EllipsizeMode.END,
        });
        this._message.add_css_class('dim-label');

        this._error = new Gtk.Label({xalign: 0, wrap: true, visible: false});
        this._error.add_css_class('error');

        this._text = new Gtk.TextView({
            wrap_mode: Gtk.WrapMode.WORD_CHAR,
            top_margin: 8,
            bottom_margin: 8,
            left_margin: 8,
            right_margin: 8,
        });
        this._text.update_property([Gtk.AccessibleProperty.LABEL], [tr('Reply')]);
        this._text.buffer.connect('changed', () => this._update());
        const keys = new Gtk.EventControllerKey();
        keys.connect('key-pressed', (_keys, key, _code, state) => {
            const enter = key === Gdk.KEY_Return || key === Gdk.KEY_KP_Enter;
            if (!enter || state & Gdk.ModifierType.SHIFT_MASK)
                return Gdk.EVENT_PROPAGATE;
            this._submit();
            return Gdk.EVENT_STOP;
        });
        this._text.add_controller(keys);
        const frame = new Gtk.Frame({
            child: new Gtk.ScrolledWindow({child: this._text}),
            vexpand: true,
        });

        const box = new Gtk.Box({
            orientation: Gtk.Orientation.VERTICAL,
            spacing: 12,
            margin_top: 12,
            margin_bottom: 12,
            margin_start: 12,
            margin_end: 12,
        });
        for (const child of [this._message, frame, this._error])
            box.append(child);

        const view = new Adw.ToolbarView({content: box});
        view.add_top_bar(header);
        this.content = view;

        const escape = new Gtk.ShortcutController();
        escape.add_shortcut(new Gtk.Shortcut({
            trigger: Gtk.ShortcutTrigger.parse_string('Escape'),
            action: Gtk.NamedAction.new('window.close'),
        }));
        this.add_controller(escape);
        this._text.grab_focus();
        this._load();
    }

    _reply() {
        return this._text.buffer.text.trim();
    }

    _update() {
        this._send.sensitive = Boolean(this._reply());
    }

    async _load() {
        try {
            const [title, message] = await this._client.getMessage(this._id);
            this._title.title = title;
            this._message.label = message;
        } catch (err) {
            this._fail(err);
            this._text.sensitive = false;
        }
    }

    async _submit() {
        const text = this._reply();
        if (!text || !this._send.sensitive)
            return;
        this._send.sensitive = false;
        try {
            await this._client.sendReply(this._id, text);
            this.close();
        } catch (err) {
            this._fail(err);
            this._update();
        }
    }

    _fail(err) {
        this._error.label = cleanBusError(err);
        this._error.visible = true;
    }
});
