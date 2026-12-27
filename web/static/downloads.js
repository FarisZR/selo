const byId = id => document.getElementById(id);

// iPads can request the desktop version of a site and identify as a Mac.
function device() {
    const ua = navigator.userAgent;
    if (/Android/.test(ua)) return 'android';
    if (/iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 0)) return 'iphone';
    if (/Macintosh/.test(ua)) return 'mac';
    if (/Windows/.test(ua)) return 'windows';
    if (/Linux/.test(ua)) return 'linux';
}

function suggest(label, href, note = '') {
    byId('install').href = href;
    byId('install').querySelector('span').textContent = label;
    byId('alternatives').hidden = href === '#get';
    byId('availability').hidden = !note;
    byId('availability').textContent = note;
}

function showDownloads(files) {
    for (const id of ['apk', 'dmg', 'ipa', 'exe']) {
        if (!files[id] || !files.tag) continue;
        const base = 'https://github.com/FarisZR/selo/releases/download/';
        byId(id).href = base + encodeURIComponent(files.tag) + '/' + encodeURIComponent(files[id]);
        byId(id).hidden = false;
        const status = byId(id + '-status');
        if (status) status.hidden = true;
    }
    if (files.play) {
        byId('play').hidden = false;
        byId('play-status').hidden = true;
    }
    if (files.exe) byId('windows-copy').textContent = 'Run the installer on your Windows PC.';

    switch (device()) {
        case 'android':
            if (files.play) suggest('Get it on Google Play', byId('play').href);
            else suggest('Download Android APK', byId('apk').href, 'Google Play is coming soon.');
            break;
        case 'iphone':
            suggest('Sideloading guide', '#iphone', files.ipa ? '' : 'The iPhone IPA isn’t available yet.');
            break;
        case 'mac':
            if (files.dmg) suggest('Download for Mac', byId('dmg').href, 'Open the DMG and drag Selo into Applications.');
            else suggest('Mac installation guide', '#mac', 'The DMG is coming soon.');
            break;
        case 'linux':
            suggest('Install on Linux', '#linux');
            break;
        case 'windows':
            if (files.exe) suggest('Download for Windows', byId('exe').href);
            else suggest('See available apps', '#get', 'Selo for Windows is coming soon.');
            break;
    }
}

function showGuide(hash) {
    const guide = byId(hash.slice(1));
    if (guide?.matches('.platforms details')) guide.open = true;
}

byId('install').addEventListener('click', event => showGuide(event.currentTarget.hash));
addEventListener('hashchange', () => showGuide(location.hash));
showGuide(location.hash);
showDownloads({});
// Static previews and offline visits retain the published APK and installation guides.
fetch('./downloads.json')
    .then(response => response.ok ? response.json() : null)
    .catch(() => null)
    .then(files => { if (files) showDownloads(files); });
