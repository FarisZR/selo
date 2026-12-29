import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import worker from '../web/static/_worker.js';

const releases = 'https://github.com/FarisZR/selo/releases';
const play = 'https://play.google.com/store/apps/details?id=io.github.fariszr.selo';
const page = readFileSync('web/static/index.html', 'utf8');

test('the Linux command and the script link use the same public installer', () => {
    assert.ok(page.includes('curl -fsSL https://getselo.app/install.sh | bash'));
    assert.ok(page.includes('href="/install.sh"'));
});

async function downloads(t, files, listed) {
    const tag = 'v1.2.3';
    const html = files.map(file => `<a href="/FarisZR/selo/releases/download/${tag}/${file}">`).join('');
    t.mock.method(globalThis, 'fetch', async url => {
        if (url === play) return new Response(null, { status: listed ? 200 : 404 });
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
    return response.json();
}

test('recognizes the public installers for the latest tag only', async t => {
    const files = {
        zip: 'Selo-macOS.zip', ipa: 'Selo-iOS.ipa',
        exe: 'selo-windows-x86_64-setup.exe', apk: 'selo-android-v1.2.3.apk',
    };
    const other = ['selo-windows-x86_64.zip', 'selo-android-v1.0.0.apk', 'app-play.aab', 'Selo-test.ipa'];
    assert.deepEqual(await downloads(t, [...Object.values(files), ...other], false),
        { tag: 'v1.2.3', ...files, play: false });
    for (const id of Object.keys(files)) assert.ok(page.includes(`id="${id}"`));
    assert.ok(page.includes(`href="${play}"`));
    assert.ok(page.includes(`href="${releases}/latest/download/${files.exe}"`));
});

test('keeps the optional signed Mac image and Google Play listing', async t => {
    const dmg = 'Selo-macOS.dmg', zip = 'Selo-macOS.zip';
    assert.deepEqual(await downloads(t, [dmg, zip], true), { tag: 'v1.2.3', dmg, zip, play: true });
});

test('the Play listing is independent of GitHub availability', async t => {
    assert.deepEqual(await downloads(t, [], true), { play: true });
});
