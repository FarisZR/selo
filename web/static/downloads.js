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
let selected = device();

function suggest(label, href, note = '') {
    install.href = href;
    install.querySelector('span').textContent = label;
    byId('availability').hidden = !note;
    byId('availability').textContent = note;
}

function showSelection() {
    for (const button of list.children) {
        button.setAttribute('aria-pressed', button.value === selected);
    }
    const apple = selected === 'mac' || selected === 'iphone';
    byId('sender').textContent = apple ? 'Selo for iOS' : 'Selo for Android';
    byId('recipient').textContent = apple ? 'Selo for macOS' :
        selected === 'linux' ? 'Selo for Linux' : 'Selo for Windows';
    switch (selected) {
        case 'windows':
            if (byId('exe').hidden) suggest('Windows install guide', '#windows', 'Windows installer coming soon.');
            else suggest('Download for Windows', byId('exe').href);
            break;
        case 'linux':
            suggest('Install on Linux', '#linux');
            break;
        case 'android':
            if (byId('play').hidden) suggest('Download Android APK', byId('apk').href, 'Google Play is coming soon.');
            else suggest('Get it on Google Play', byId('play').href);
            break;
        case 'mac':
            if (byId('dmg').hidden) suggest('Mac installation guide', '#mac', 'macOS beta · DMG coming soon.');
            else suggest('Download Mac beta', byId('dmg').href, 'Open the DMG and drag Selo into Applications.');
            break;
        case 'iphone':
            suggest('iOS sideloading guide', '#iphone', byId('ipa').hidden ?
                'iPhone beta · IPA coming soon.' : 'iPhone beta · Sideload only.');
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
    for (const id of ['apk', 'dmg', 'ipa', 'exe']) {
        if (!files[id] || !files.tag) continue;
        const base = 'https://github.com/FarisZR/selo/releases/download/';
        byId(id).href = base + encodeURIComponent(files.tag) + '/' + encodeURIComponent(files[id]);
        byId(id).hidden = false;
        const status = byId(id + '-status');
        if (status) status.hidden = true;
        const ready = byId(id + '-ready');
        if (ready) ready.hidden = false;
    }
    if (files.play) {
        byId('play').hidden = byId('play-ready').hidden = false;
        byId('play-status').hidden = byId('apk-label').hidden = true;
    }
    if (!byId('exe').hidden) byId('windows-copy').textContent = 'Run the installer on your Windows PC.';
    showSelection();
}

function showGuide(hash) {
    const guide = byId(hash.slice(1));
    if (guide?.matches('.platforms details')) guide.open = true;
}

install.addEventListener('click', () => showGuide(install.hash));
addEventListener('hashchange', () => showGuide(location.hash));
showGuide(location.hash);
showSelection();
// Static previews and offline visits retain the published APK and installation guides.
fetch('./downloads.json')
    .then(response => response.ok ? response.json() : null)
    .catch(() => null)
    .then(files => { if (files) showDownloads(files); });
