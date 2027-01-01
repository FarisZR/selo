const $ = selector => document.querySelector(selector);

let worker, link, clock, notice, cancelTimer, phase, total;
let startedAt, initialBytes;
const urls = [];
const sharing = $('#share-errors');
let reported = false;

function report(kind) {
    if (reported || !sharing.checked) return;
    reported = true;
    import('./reports.js').then(({ sendReport }) => sendReport(kind, () => sharing.checked))
        .catch(() => {}); // Diagnostics must never interrupt reception or retry.
}

sharing.onchange = () => {
    try {
        if (sharing.checked) localStorage.removeItem('selo-no-reports');
        else localStorage.setItem('selo-no-reports', '1');
    } catch { /* The preference still applies to this tab. */ }
};
addEventListener('storage', event => {
    if (event.key === 'selo-no-reports' && event.newValue) sharing.checked = false;
});

// Keep the reader's place when files arrive while they're further down the page.
const back = $('#return');
new IntersectionObserver(([entry]) => {
    back.hidden = entry.isIntersecting;
}).observe($('#receiver'));

function bytes(size) {
    const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
    let i = 0;
    while (size >= 1000 && i < units.length - 1) {
        size /= 1000;
        i++;
    }
    return size.toLocaleString(undefined, { maximumFractionDigits: 1 }) + ' ' + units[i];
}

function showCode({ link: value, modules, expires }) {
    const canvas = $('canvas');
    const width = Math.sqrt(modules.length);
    const scale = 12;
    canvas.width = canvas.height = (width + 8) * scale;
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = '#102343';
    modules.forEach((dark, i) => {
        if (dark) ctx.fillRect((4 + i % width) * scale, (4 + Math.floor(i / width)) * scale, scale, scale);
    });
    link = value;
    canvas.hidden = false;
    $('#loading').hidden = true;
    $('#status').textContent = 'Waiting for files';
    $('#status').classList.add('ready');
    $('#copy').disabled = $('#refresh').disabled = false;
    const tick = () => {
        const left = Math.ceil((expires - Date.now()) / 1000);
        if (left <= 0) {
            showError('Code expired.');
            return;
        }
        $('#timer').textContent = 'Expires in ' + Math.floor(left / 60) + ':' + String(left % 60).padStart(2, '0');
    };
    clock = setInterval(tick, 1000);
    tick();
}

function hideCode() {
    clearInterval(clock);
    clearTimeout(notice);
    link = null;
    $('#manual input').value = '';
    $('#manual').hidden = true;
    $('canvas').hidden = true;
    $('#invite').hidden = true;
    $('#transfer').hidden = false;
    $('#retry').hidden = true;
    $('#clear').hidden = false;
}

function showError(message, partial = false) {
    worker?.terminate();
    hideCode();
    phase = 'error';
    const expired = message === 'Code expired.';
    back.textContent = partial ? 'Check transfer' : '';
    $('#title').textContent = expired ? 'Code expired' : 'Couldn’t receive files';
    $('#detail').textContent = expired ? 'Get a new code to receive a transfer.' : message;
    $('progress').hidden = true;
    $('#retry').textContent = expired ? 'Get a new code' : 'Try again';
    $('#retry').hidden = false;
    $('#clear').hidden = !partial;
    $('#clear').textContent = 'Discard transfer';
}

function duration(seconds) {
    const minutes = Math.floor(seconds / 60);
    const pad = n => String(n).padStart(2, '0');
    const prefix = minutes < 60 ? minutes : Math.floor(minutes / 60) + ':' + pad(minutes % 60);
    return prefix + ':' + pad(seconds % 60);
}

function progress(written) {
    $('progress').value = total ? written / total : 1;
    let detail = bytes(written) + ' of ' + bytes(total);
    if (phase === 'waiting') {
        detail += ' · Will resume automatically';
    } else if (phase === 'progress' && written > initialBytes && written < total) {
        const elapsed = (performance.now() - startedAt) / 1000;
        if (elapsed >= 1) {
            const rate = (written - initialBytes) / elapsed;
            detail += ' · ' + bytes(rate) + '/s · ' + duration(Math.ceil((total - written) / rate)) + ' remaining';
        }
    }
    $('#detail').textContent = detail + ' · Keep this tab open';
}

function filename(path) {
    return path.split(/[\\/]/).pop().replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, '').trim() || 'File';
}

function downloads(files, blob) {
    back.textContent = 'View received files';
    $('#title').textContent = files.length === 1 ? 'File received' : 'Files received';
    $('#detail').textContent = 'Download before clearing the browser copy.';
    $('progress').hidden = true;
    let start = 0;
    for (const file of files) {
        const row = document.createElement('div');
        const name = document.createElement('bdi');
        const size = document.createElement('small');
        const download = document.createElement('a');
        name.textContent = download.download = filename(file.path);
        size.textContent = bytes(file.size);
        download.className = 'button';
        download.textContent = 'Download';
        download.setAttribute('aria-label', 'Download ' + name.textContent);
        download.href = URL.createObjectURL(blob.slice(start, start + file.size, 'application/octet-stream'));
        urls.push(download.href);
        start += file.size;
        row.append(name, size, download);
        $('#downloads').append(row);
    }
    $('#clear').textContent = 'Clear files and receive again';
}

function update({ data }) {
    if (phase === 'cancelling') {
        if (data.kind === 'error') start(true);
        return;
    }
    phase = data.kind;
    switch (phase) {
        case 'ready':
            showCode(data);
            break;
        case 'receiving':
        case 'waiting':
            hideCode();
            if (phase === 'receiving') {
                startedAt = performance.now();
                initialBytes = data.written;
            }
            back.textContent = 'View transfer';
            total = data.files.reduce((n, f) => n + f.size, 0);
            $('#title').textContent = phase === 'waiting' ? 'Waiting for sender' :
                data.files.length === 1 ? 'Receiving ' + filename(data.files[0].path) : 'Receiving ' + data.files.length + ' files';
            $('#clear').textContent = 'Cancel transfer';
            $('progress').hidden = false;
            progress(data.written);
            break;
        case 'progress':
            progress(data.written);
            break;
        case 'done':
            worker.terminate();
            hideCode();
            downloads(data.files, data.blob);
            break;
        case 'error':
            if (data.crashed) report('wasm');
            showError(data.message, data.partial);
            break;
    }
}

function start(clear = false) {
    clearTimeout(cancelTimer);
    back.textContent = '';
    worker?.terminate();
    for (const url of urls.splice(0)) URL.revokeObjectURL(url);
    $('#downloads').replaceChildren();
    hideCode();
    $('#invite').hidden = false;
    $('#transfer').hidden = true;
    $('#loading').hidden = false;
    $('#copy').disabled = $('#refresh').disabled = true;
    $('#copy span').textContent = 'Copy one-time link';
    $('#status').classList.remove('ready');
    $('#status').textContent = 'Connecting…';
    $('#timer').textContent = 'Creating code…';
    phase = 'starting';
    const fail = kind => {
        report(kind);
        showError('Could not start Selo. Check your connection and reload the page.');
    };
    try {
        worker = new Worker('./worker.js', { type: 'module' });
        worker.onmessage = event => {
            try { update(event); } catch { fail('update'); }
        };
        worker.onerror = () => fail('worker');
        worker.postMessage(clear ? 'clear' : 'start');
    } catch {
        fail('start');
    }
}

$('#copy').onclick = async () => {
    const current = link;
    try {
        await navigator.clipboard.writeText(current);
        if (current !== link) return;
        $('#copy span').textContent = 'Link copied';
        clearTimeout(notice);
        notice = setTimeout(() => $('#copy span').textContent = 'Copy one-time link', 2200);
    } catch {
        if (current !== link) return;
        $('#manual').hidden = false;
        $('#manual input').value = current;
        $('#manual input').select();
    }
};
$('#refresh').onclick = () => start();
$('#retry').onclick = () => {
    history.replaceState(null, '', '#receive');
    location.reload();
};
$('#clear').onclick = () => {
    if (phase !== 'receiving' && phase !== 'progress') return start(true);
    phase = 'cancelling';
    worker.postMessage('cancel');
    $('#clear').hidden = true;
    cancelTimer = setTimeout(() => start(true), 1500);
};

// Only a visitor who asks for a code should take the tab lock or contact a relay.
let release;
function openReceiver() {
    if (release) return;
    // Read only the user's opt-out. No tracking identifier or session cookie.
    if (!sharing.dataset.ready) {
        sharing.dataset.ready = 'true';
        try {
            sharing.checked = location.origin === 'https://getselo.app' && !localStorage.getItem('selo-no-reports');
        } catch { sharing.checked = false; }
    }
    if (!isSecureContext || !navigator.storage?.getDirectory || !navigator.locks) {
        showError('Open this page over HTTPS in a browser with site storage enabled.');
        return;
    }
    navigator.locks.request('selo-receiver', { ifAvailable: true }, lock => {
        if ($('#receiver').hidden) return;
        if (!lock) return showError('Selo is open in another tab. Close it and try again.');
        start();
        return new Promise(resolve => { release = resolve; });
    }).catch(() => showError('Allow site storage in this browser and try again.'));
}

function closeReceiver() {
    worker?.terminate();
    clearInterval(clock);
    release?.();
    release = null;
}

const homeTitle = document.title;

function navigate() {
    const receive = location.hash === '#receive';
    if (!receive && location.hash && location.hash !== '#home') return;
    if (receive !== $('#receiver').hidden) return;
    $('#welcome').hidden = $('#nav-install').hidden = $('#open-receiver').hidden = receive;
    $('#receiver').hidden = $('#back-home').hidden = $('#how').hidden = !receive;
    document.title = receive ? 'Selo · Receive files' : homeTitle;
    $('#main').focus({ preventScroll: true });
    if (receive) openReceiver();
    // Keep an accepted transfer running and its return link visible while browsing.
    else if (!back.textContent) closeReceiver();
}

addEventListener('hashchange', navigate);
addEventListener('pagehide', closeReceiver);
addEventListener('pageshow', event => { if (event.persisted && !$('#receiver').hidden) location.reload(); });
navigate();
