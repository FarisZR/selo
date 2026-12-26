import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const UNIT = 'selo.service';

export function disabledMarkerPath() {
    return GLib.build_filenamev([GLib.get_user_config_dir(), 'selo', 'service-disabled']);
}

export function unitFilePath() {
    return GLib.build_filenamev([GLib.get_user_config_dir(), 'systemd', 'user', UNIT]);
}

export function isServiceDisabled() {
    return GLib.file_test(disabledMarkerPath(), GLib.FileTest.EXISTS);
}

export function setDisabledMarker(disabled) {
    const path = disabledMarkerPath();
    if (disabled) {
        GLib.mkdir_with_parents(GLib.path_get_dirname(path), 0o700);
        GLib.file_set_contents(path, '');
        return;
    }
    try {
        Gio.File.new_for_path(path).delete(null);
    } catch (err) {
        if (!err.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.NOT_FOUND))
            throw err;
    }
}

export function runSystemctl(args) {
    return new Promise(resolve => {
        let proc;
        try {
            proc = Gio.Subprocess.new(
                ['systemctl', '--user', ...args],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE
            );
        } catch (err) {
            resolve({ok: false, stdout: '', stderr: err.message || 'systemctl unavailable'});
            return;
        }
        proc.communicate_utf8_async(null, null, (p, res) => {
            try {
                const [, stdout, stderr] = p.communicate_utf8_finish(res);
                resolve({
                    ok: p.get_successful(),
                    stdout: (stdout ?? '').trim(),
                    stderr: (stderr ?? '').trim(),
                });
            } catch (err) {
                resolve({ok: false, stdout: '', stderr: err.message || ''});
            }
        });
    });
}

function isMissingUnitError(msg) {
    const lower = (msg || '').toLowerCase();
    return lower.includes('not loaded')
        || lower.includes('does not exist')
        || lower.includes('no such file or directory')
        || lower.includes('not found');
}

function isNoUserSystemd(msg) {
    const lower = (msg || '').toLowerCase();
    return lower.includes('failed to connect to bus')
        || lower.includes('no medium found')
        || lower.includes('system has not been booted with systemd')
        || lower.includes('unable to contact systemd');
}

export async function getServiceStatus() {
    const disabled = isServiceDisabled();
    let installed = GLib.file_test(unitFilePath(), GLib.FileTest.EXISTS);
    if (!installed) {
        const cat = await runSystemctl(['cat', UNIT]);
        installed = cat.ok;
    }
    const [enRes, actRes] = await Promise.all([
        runSystemctl(['is-enabled', UNIT]),
        runSystemctl(['is-active', UNIT]),
    ]);
    return {
        disabled,
        installed,
        enabled: enRes.ok && enRes.stdout === 'enabled',
        active: actRes.ok && actRes.stdout === 'active',
    };
}

export async function setServiceEnabled(enabled) {
    if (enabled) {
        setDisabledMarker(false);
        const reload = await runSystemctl(['daemon-reload']);
        if (!reload.ok)
            throw new Error(reload.stderr || 'Could not reload systemd user units');
        const res = await runSystemctl(['enable', '--now', UNIT]);
        if (!res.ok)
            throw new Error(res.stderr || 'Could not start the Selo background service');
        return;
    }

    setDisabledMarker(true);
    for (const args of [['stop', UNIT], ['disable', UNIT]]) {
        const res = await runSystemctl(args);
        if (!res.ok) {
            const msg = res.stderr || res.stdout;
            if (!isMissingUnitError(msg) && !isNoUserSystemd(msg))
                throw new Error(msg || 'Could not stop the Selo background service');
        }
    }
}
