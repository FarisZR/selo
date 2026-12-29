// Pages only runs this for the public installer list. File transfers never pass through it.
const releases = 'https://github.com/FarisZR/selo/releases';

// Avoid the GitHub API's anonymous rate limit on shared Cloudflare addresses.
async function installers() {
    const latest = await fetch(releases + '/latest', { method: 'HEAD', redirect: 'manual' });
    const tag = latest.headers.get('Location')?.match(/\/tag\/(v[\d.]+)$/)?.[1];
    if (!tag) return {};
    const assets = await fetch(releases + '/expanded_assets/' + tag);
    if (!assets.ok) return {};
    const files = { tag };
    const links = (await assets.text()).matchAll(/href="\/FarisZR\/selo\/releases\/download\/([^"/]+)\/([^"/]+)"/g);
    for (const [, version, name] of links) {
        if (version !== tag) continue;
        if (name === 'selo-android-' + tag + '.apk') files.apk = name;
        if (name === 'Selo-macOS.dmg') files.dmg = name;
        if (name === 'Selo-iOS.ipa') files.ipa = name;
        if (name === 'selo-windows-x86_64-setup.exe') files.exe = name;
    }
    return files;
}

export default {
    async fetch(request, env, ctx) {
        const url = new URL(request.url);
        if (url.pathname !== '/downloads.json') return env.ASSETS.fetch(request);
        const key = url.origin + url.pathname;
        const cached = await caches.default.match(key);
        if (cached) return cached;

        const files = await installers().catch(() => ({}));
        const response = Response.json(files, {
            headers: { 'Cache-Control': 'public, max-age=' + (files.tag ? 900 : 60) },
        });
        ctx.waitUntil(caches.default.put(key, response.clone()));
        return response;
    },
};
