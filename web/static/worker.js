import init, { receive } from './selo_web.js';

// Network and disk I/O stay off the UI thread. Never use sender-supplied
// names as paths. Byte ranges in "data" become individual downloads.
let data, metadata, state, written, cancelled = false, lastUpdate = 0;
let stored = false;

function writeState(json) {
    const bytes = new TextEncoder().encode(json);
    if (metadata.write(bytes, { at: 0 }) !== bytes.length) throw new Error('Short write');
    metadata.truncate(bytes.length);
    metadata.flush();
}

self.ready = (link, modules, expires) => {
    postMessage({ kind: 'ready', link, modules, expires });
};

self.begin = json => {
    if (!state) {
        stored = true;
        writeState(json);
        state = JSON.parse(json);
    }
    written = data.getSize();
    postMessage({ kind: 'receiving', files: state.offer.files, written });
    return written;
};

self.append = bytes => {
    if (cancelled) return false;
    const n = data.write(bytes, { at: written });
    if (n !== bytes.length) throw new Error('Short write');
    written += n;
    if (performance.now() - lastUpdate > 150) {
        postMessage({ kind: 'progress', written });
        lastUpdate = performance.now();
    }
    return true;
};

self.waiting = () => {
    data.flush();
    postMessage({ kind: 'waiting', files: state.offer.files, written: data.getSize() });
};

self.discard = () => {
    metadata.truncate(0);
    data.truncate(0);
    state = null;
    stored = false;
};

self.commit = () => {
    data.flush();
    // Discard the receiver key and secret as soon as the transfer is complete.
    state = { files: state.offer.files, expires: state.expires };
    writeState(JSON.stringify(state));
};

async function run(clear) {
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle('selo', { create: true });
    const file = await dir.getFileHandle('data', { create: true });
    const record = await dir.getFileHandle('state', { create: true });
    try {
        metadata = await record.createSyncAccessHandle();
        data = await file.createSyncAccessHandle();
        if (!clear && metadata.getSize()) {
            stored = true;
            const bytes = new Uint8Array(metadata.getSize());
            metadata.read(bytes, { at: 0 });
            try {
                state = JSON.parse(new TextDecoder().decode(bytes));
            } catch {
                throw new Error('Could not reopen the saved transfer.');
            }
            if (state.expires <= Date.now()) state = null;
        }
        if (!state) self.discard();
        if (!state?.files) {
            if (state) self.waiting();
            await init();
            await receive(state ? JSON.stringify(state) : undefined);
        }
    } finally {
        data?.close();
        metadata?.close();
    }
    const blob = await file.getFile();
    if (blob.size !== state.files.reduce((sum, f) => sum + f.size, 0))
        throw new Error('The file is incomplete. Please send it again.');
    postMessage({ kind: 'done', files: state.files, blob });
}

self.onmessage = ({ data: action }) => {
    if (action === 'cancel') {
        cancelled = true;
        return;
    }
    run(action === 'clear').catch(error => {
        const message = error instanceof DOMException
            ? 'Allow site storage in this browser and try again.'
            : error.message;
        // Expiration, cancelled sends, storage and network errors are expected.
        const crashed = error instanceof WebAssembly.RuntimeError;
        postMessage({ kind: 'error', message, partial: stored, crashed });
    });
};
