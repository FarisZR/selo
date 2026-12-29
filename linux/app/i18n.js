import Gettext from 'gettext';
import Gio from 'gi://Gio';

const directory = Gio.File.new_for_uri(import.meta.url).get_parent();
Gettext.bindtextdomain('selo', directory.get_child('locale').get_path());

export function tr(key, ...args) {
    return Gettext.dgettext('selo', key).replace(/\{(\d+)\}/g, (_, i) => args[i]);
}
