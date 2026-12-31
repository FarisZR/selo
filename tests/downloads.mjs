import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import worker from '../web/static/_worker.js';

const releases = 'https://github.com/FarisZR/selo/releases';
const play = 'https://play.google.com/store/apps/details?id=com.fariszr.selo';
const page = readFileSync('web/static/index.html', 'utf8');

const linux = page.slice(page.indexOf('<details id="linux">'), page.indexOf('<details id="android">'));

test('the download controls and receiver have unique IDs', () => {
    const ids = Array.from(page.matchAll(/ id="([^"]+)"/g), match => match[1]);
    assert.equal(new Set(ids).size, ids.length);
});

test('Linux shows the script in the hero and offers manual installation in the guide', () => {
    const quick = page.match(/<div id="linux-quick"[^>]*>([\s\S]+?)<\/div>/)[1];
    assert.ok(quick.includes('curl -fsSL https://getselo.app/install.sh | bash'));
    assert.ok(linux.includes('href="/install.sh"'));
    const migration = linux.indexOf('linux/README.md#manual-migration');
    assert.ok(migration >= 0 && migration < linux.indexOf('name="linux-method"'));
    assert.ok(linux.includes('href="https://flatpak.fariszr.com/selo.flatpakref"'));
    assert.ok(linux.includes('brew trust --cask fariszr/tap/selo'));
    assert.ok(linux.includes('brew install --cask fariszr/tap/selo'));
    assert.ok(!linux.includes('| bash'));
});

test('both manual repositories verify the published key before using sudo', () => {
    const key = readFileSync('linux/packages/selo.asc');
    const digest = createHash('sha256').update(key).digest('hex');
    const commands = Array.from(linux.matchAll(/<code>([\s\S]*?)<\/code>/g), match => match[1]);
    for (const manager of ['apt-get', 'dnf']) {
        const block = commands.find(code => code.includes('sudo ' + manager + ' install'));
        assert.ok(block.includes('https://packages.getselo.app/selo.asc'));
        assert.ok(block.includes(digest + '  $key" | sha256sum -c - &amp;&amp;'));
        assert.ok(block.indexOf('sha256sum') < block.indexOf('sudo '));
        assert.ok(block.endsWith('/usr/bin/selo service setup'));
    }
    assert.ok(linux.includes('deb [signed-by=/etc/apt/keyrings/selo.asc] https://packages.getselo.app/apt ./'));
    assert.ok(linux.includes('baseurl=https://packages.getselo.app/rpm'));
    assert.ok(linux.includes('gpgcheck=1\nrepo_gpgcheck=1'));
});

async function downloads(t, files) {
    const tag = 'v1.2.3';
    const html = files.map(file => `<a href="/FarisZR/selo/releases/download/${tag}/${file}">`).join('');
    const request = t.mock.method(globalThis, 'fetch', async url => {
        if (url === releases + '/latest') {
            if (!files.length) throw Error('GitHub unavailable');
            return Response.redirect(releases + '/tag/' + tag);
        }
        assert.equal(url, releases + '/expanded_assets/' + tag);
        return new Response(html + '<a href="/FarisZR/selo/releases/download/v1.1.0/Selo-macOS.dmg">');
    });
    globalThis.caches = { default: { match() {}, put() {} } };
    t.after(() => { delete globalThis.caches; });
    const response = await worker.fetch(new Request('https://getselo.app/downloads.json'), {}, { waitUntil() {} });
    assert.ok(request.mock.calls.every(call => call.arguments[0].startsWith(releases + '/')));
    return response.json();
}

test('recognizes the public installers for the latest tag only', async t => {
    const files = {
        dmg: 'Selo-macOS.dmg', ipa: 'Selo-iOS.ipa',
        exe: 'selo-windows-x86_64-setup.exe', apk: 'selo-android-v1.2.3.apk',
    };
    const other = ['selo-windows-x86_64.zip', 'selo-android-v1.0.0.apk', 'app-play.aab', 'Selo-test.ipa'];
    assert.deepEqual(await downloads(t, [...Object.values(files), ...other]), { tag: 'v1.2.3', ...files });
    for (const id of Object.keys(files)) assert.ok(page.includes(`id="${id}"`));
    assert.ok(page.includes(`href="${releases}/latest/download/${files.exe}"`));
});

test('only the universal DMG is a Mac download', async t => {
    assert.deepEqual(await downloads(t, ['Selo-macOS.zip', 'Selo-macOS-arm64.dmg']), { tag: 'v1.2.3' });
    const mac = page.match(/<div class="platform" id="mac">([\s\S]+?)<\/div>/)[1];
    assert.doesNotMatch(mac, /beta|zip|install guide/i);
    assert.ok(mac.includes('macos/README.md#command-line'));
    assert.ok(mac.includes(`id="dmg" href="${releases}/latest/download/Selo-macOS.dmg"`));
    assert.match(mac, /id="mac-fallback" hidden/);
});

test('both Android links work without a release lookup', async t => {
    assert.deepEqual(await downloads(t, []), {});
    assert.ok(page.includes(`href="${play}">Google Play</a>`));
    assert.ok(page.includes(`id="apk" href="${releases}/latest"`));
});
