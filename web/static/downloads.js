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
    for (const button of list.querySelectorAll('button')) {
        button.setAttribute('aria-pressed', button.value === selected);
    }
    byId('linux-quick').hidden = selected !== 'linux';
    switch (selected) {
        case 'windows':
            suggest('Download for Windows', byId('exe').href);
            break;
        case 'linux':
            suggest('Linux install options', '#linux');
            break;
        case 'android':
            suggest('Get Selo for Android', '#android');
            break;
        case 'mac':
            suggest('Download for Mac', byId('dmg').hidden ? '#mac' : byId('dmg').href);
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

// Use the same order, marks and beta labels as the download list.
for (const platform of document.querySelectorAll('.platforms > [id]')) {
    const button = document.createElement('button');
    button.value = platform.id;
    button.append(platform.querySelector('strong').cloneNode(true));
    button.onclick = () => {
        selected = button.value;
        showSelection();
        install.focus({ preventScroll: true });
    };
    list.append(button);
}
picker.hidden = false;
list.onclick = () => setOpen(false);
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
    if (files.tag && !files.dmg) {
        byId('dmg').hidden = true;
        byId('mac-fallback').hidden = false;
    }
    if (files.tag && !files.ipa)
        byId('ipa-status').textContent = 'The iPhone and iPad beta is coming soon.';
    for (const id of ['apk', 'dmg', 'ipa', 'exe']) {
        if (!files[id] || !files.tag) continue;
        const base = 'https://github.com/FarisZR/selo/releases/download/';
        byId(id).href = base + encodeURIComponent(files.tag) + '/' + encodeURIComponent(files[id]);
        byId(id).hidden = false;
        if (id === 'apk') byId(id).querySelector('span').textContent = 'Download APK';
        if (id === 'ipa') byId('ipa-status').hidden = true;
    }
    showSelection();
}

function showGuide(hash) {
    const guide = byId(hash.slice(1));
    if (guide?.matches('.platforms details')) guide.open = true;
    if (guide?.matches('input[name="desktop"]')) guide.checked = true;
}

for (const link of document.querySelectorAll('#install, #nav-install, a[href="#cli"]')) {
    link.addEventListener('click', () => showGuide(link.hash));
}
addEventListener('hashchange', () => showGuide(location.hash));
showGuide(location.hash);
showSelection();

if (navigator.clipboard?.writeText) {
    const status = byId('command-status');
    for (const block of document.querySelectorAll('.install-command')) {
        const copy = block.querySelector('button');
        const icon = copy.querySelector('use');
        const command = block.querySelector('code');
        copy.hidden = false;
        copy.title = copy.getAttribute('aria-label');
        copy.onclick = async () => {
            status.textContent = '';
            try {
                await navigator.clipboard.writeText(command.textContent);
                status.textContent = 'Copied to clipboard';
                icon.setAttribute('href', '#copied');
                setTimeout(() => icon.setAttribute('href', '#copy-command'), 2000);
            } catch {
                getSelection().selectAllChildren(command);
                status.textContent = 'Text selected. Copy it manually.';
            }
        };
    }
}

// Static hosts and failed lookups keep the release links and guides.
fetch('./downloads.json')
    .then(response => response.ok ? response.json() : null)
    .catch(() => null)
    .then(files => { if (files) showDownloads(files); });
