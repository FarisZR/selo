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

const picker = byId('picker');
const toggle = byId('alternatives');
const list = byId('device-list');
const install = byId('install');
const navInstall = byId('nav-install');
let selected = device();

function suggest(label, href, note = '') {
    for (const button of [install, navInstall]) {
        if (!button) continue;
        button.href = href;
        button.querySelector('span').textContent = label;
    }
    byId('availability').hidden = !note;
    byId('availability').textContent = note;
}

function showSelection() {
    for (const button of list.children) {
        button.setAttribute('aria-pressed', button.value === selected);
    }
    switch (selected) {
        case 'windows':
            suggest('Download for Windows', byId('exe').href);
            break;
        case 'linux':
            suggest('Install on Linux', '#linux');
            break;
        case 'android':
            if (byId('play-ready').hidden) suggest('Get Android APK', byId('apk').href);
            else suggest('Get it on Google Play', byId('play').href);
            break;
        case 'mac':
            if (!byId('zip').hidden) suggest('Download Mac beta', byId('zip').href, 'ZIP · See the Mac guide below for first launch.');
            else if (byId('dmg').hidden) suggest('Mac installation guide', '#mac');
            else suggest('Download Mac beta', byId('dmg').href, 'Open the DMG and drag Selo into Applications.');
            break;
        case 'iphone':
            suggest('iOS sideloading guide', '#iphone', 'iOS beta · Sideload only.');
            break;
    }
}

function setOpen(open) {
    list.hidden = !open;
    toggle.setAttribute('aria-expanded', open);
    if (open) {
        const { top, bottom } = toggle.getBoundingClientRect();
        const below = innerHeight - bottom;
        const above = below < list.scrollHeight + 18 && top > below;
        list.classList.toggle('above', above);
        list.style.maxHeight = (above ? top : below) - 16 + 'px';
    }
}

// Use the same order, marks and beta labels as the installation guides.
for (const platform of document.querySelectorAll('.platforms details')) {
    const button = document.createElement('button');
    button.value = platform.id;
    button.append(platform.querySelector('strong').cloneNode(true));
    button.onclick = () => {
        selected = button.value;
        showSelection();
        setOpen(false);
        install.focus({ preventScroll: true });
    };
    list.append(button);
}
picker.hidden = false;
toggle.onclick = () => setOpen(list.hidden);
picker.onkeydown = event => {
    if (event.key === 'Escape' && !list.hidden) {
        setOpen(false);
        toggle.focus();
    }
    if (!['ArrowDown', 'ArrowUp'].includes(event.key)) return;
    event.preventDefault();
    const down = event.key === 'ArrowDown';
    if (list.hidden) setOpen(true);
    const edge = down ? list.firstElementChild : list.lastElementChild;
    const next = down ? event.target.nextElementSibling : event.target.previousElementSibling;
    (event.target === toggle ? edge : next || edge).focus();
};
function dismiss(event) {
    if (!list.hidden && !picker.contains(event.target)) setOpen(false);
}
document.addEventListener('click', dismiss);
document.addEventListener('focusin', dismiss);
addEventListener('resize', () => { if (!list.hidden) setOpen(true); });

function showDownloads(files) {
    if (files.tag && !files.zip && !files.dmg)
        byId('mac-fallback').textContent = 'The Mac beta is coming soon.';
    if (files.tag && !files.ipa)
        byId('ipa-status').textContent = 'The iPhone and iPad beta is coming soon.';
    // Prefer a notarized disk image if one has been published for this release.
    const mac = files.dmg ? 'dmg' : 'zip';
    for (const id of ['apk', mac, 'ipa', 'exe']) {
        if (!files[id] || !files.tag) continue;
        const base = 'https://github.com/FarisZR/selo/releases/download/';
        byId(id).href = base + encodeURIComponent(files.tag) + '/' + encodeURIComponent(files[id]);
        byId(id).hidden = false;
        if (id === 'apk') byId(id).querySelector('span').textContent = 'Download APK';
        if (id === 'ipa') byId('ipa-status').hidden = true;
        if (id === mac) {
            byId('mac-status').hidden = byId('mac-fallback').hidden = true;
            byId(mac + '-ready').hidden = false;
            byId('zip-guide').hidden = mac === 'dmg';
        }
    }
    if (files.play) {
        byId('play').textContent = 'Get it on Google Play';
        byId('play-ready').hidden = false;
        byId('apk-label').hidden = true;
    }
    showSelection();
}

function showGuide(hash) {
    const guide = byId(hash.slice(1));
    if (guide?.matches('.platforms details')) guide.open = true;
}

for (const button of [install, navInstall]) {
    button?.addEventListener('click', () => showGuide(button.hash));
}
addEventListener('hashchange', () => showGuide(location.hash));
showGuide(location.hash);
showSelection();
const copy = byId('copy-install');
if (navigator.clipboard?.writeText) {
    copy.hidden = false;
    copy.onclick = async () => {
        try {
            await navigator.clipboard.writeText(byId('linux-command').textContent);
            copy.textContent = 'Command copied';
        } catch {
            copy.textContent = 'Select the command to copy it';
        }
        setTimeout(() => { copy.textContent = 'Copy command'; }, 2200);
    };
}

// Static hosts and failed lookups keep the release links and guides.
fetch('./downloads.json')
    .then(response => response.ok ? response.json() : null)
    .catch(() => null)
    .then(files => { if (files) showDownloads(files); });
