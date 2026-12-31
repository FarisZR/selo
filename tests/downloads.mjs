import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import worker from '../web/static/_worker.js';

const releases = 'https://github.com/FarisZR/selo/releases';
const play = 'https://play.google.com/store/apps/details?id=com.fariszr.selo';
const page = readFileSync('web/static/index.html', 'utf8');

test('the Linux command and the script link use the same public installer', () => {
    const linux = page.match(/<details id="linux">([\s\S]+?)<\/details>/)[1];
    for (const name of ['APT', 'DNF', 'Homebrew', 'Flatpak']) assert.ok(linux.includes(name));
    assert.ok(linux.includes('curl -fsSL https://getselo.app/install.sh | bash'));
    assert.ok(page.includes('href="/install.sh"'));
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
