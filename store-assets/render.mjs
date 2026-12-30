import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { chromium } from 'playwright';

process.chdir(import.meta.dirname);
const out = 'google-play/en-US/images';
mkdirSync(out, { recursive: true });

const web = '../web/static';
const drawable = '../android/app/src/main/res/drawable';
const read = path => readFileSync(path, 'utf8');
const data = (mime, path) => `data:${mime};base64,${readFileSync(path).toString('base64')}`;
const shots = [
    ['files', 'Send files between', 'your devices'],
    ['clipboard', 'Copy here,', 'paste there'],
    ['status', 'Check battery', 'and charging status'],
    ['notifications', 'Reply to messages', 'on your computer'],
];

const style = `<style>
    @font-face { font-family: Figtree; font-weight: 300 900; src: url(${data('font/woff2', web + '/figtree.woff2')}); }
    body {
        margin: 0; height: 100vh; display: grid; place-items: center; overflow: hidden;
        font: 780 100px/1.02 Figtree; text-align: center; letter-spacing: -.033em;
        background: linear-gradient(155deg, #123ba7, #2053cf 39%, #518ff3);
        color: #fff; --accent: #c4e0ff; --line: #b6d9ff;
    }
    body.light {
        background: linear-gradient(155deg, #f1f7ff, #d6e8ff 55%, #a9cdff);
        color: #102343; --accent: #1856cd; --line: #508ff1;
    }
    .orbits { position: absolute; top: 0; fill: none; stroke: var(--line); stroke-width: 2; opacity: .56; }
    header { position: absolute; top: 62px; }
    strong { display: block; font-weight: 800; color: var(--accent); }
    .android {
        position: absolute; top: 342px; width: 720px; height: 1488px;
        object-fit: cover; object-position: 50% 65%; border-radius: 68px;
        border: 13px solid #121620; outline: 3px solid #6f7b91;
        box-shadow: 0 0 0 5px #172542, 0 34px 70px -12px #112c706b;
    }
    aside {
        position: absolute; right: 68px; bottom: 96px; width: 816px; height: 330px;
        overflow: hidden; border-radius: 30px;
        box-shadow: 0 0 0 3px #ffffffa6, 0 28px 68px -20px #102343a6;
    }
    .reply img { width: 155%; position: absolute; left: -2%; bottom: 0; }
    body.clipboard .android { width: 760px; object-position: 50% 33.333%; }
    .quote {
        right: auto; bottom: 462px; height: 362px; width: 880px; border-radius: 44px;
        background: #edf5ff; display: flex; align-items: center; justify-content: center; gap: 30px;
        text-align: left; color: #102343; font-size: 66px; letter-spacing: -.03em;
        font-weight: 720; line-height: 1.12;
    }
    .quote .parcel { position: static; flex: none; transform: rotate(-10deg); }
    .zoom {
        position: absolute; top: 1190px; width: 996px; height: 210px;
        object-fit: none; object-position: -42px -866px; border-radius: 50px;
        box-shadow: 0 0 0 5px #c4e0ff, 0 20px 55px #04184280;
    }
    .lead { position: absolute; height: 185px; top: 1005px; border-left: 4px dashed #c4e0ff; }
    .lead::before { content: ''; position: absolute; left: -12px; top: -10px; height: 20px; width: 20px; background: #c4e0ff; border-radius: 50%; }
    .tablet header { top: 38px; font-size: 80px; }
    .tablet strong { display: inline; margin-left: .065em; }
    body.tablet .android { top: 168px; width: 1496px; height: 850px; object-position: center; border-radius: 42px; }
    .tablet.notifications .android { left: 122px; }
    .tablet .reply { right: 38px; bottom: 130px; width: 632px; height: 256px; }
    .tablet .quote { bottom: 398px; height: 194px; font-size: 56px; border-radius: 34px; }
    .tablet .quote .parcel { width: 116px; }
    .tablet .zoom {
        top: 682px; width: 1120px; height: 160px; object-position: -136px -492px;
        transform: scale(1.22); transform-origin: top; border-radius: 44px;
    }
    .tablet .lead { top: 520px; left: 613px; height: 162px; }
    b { font-size: 180px; font-weight: 810; letter-spacing: -.039em; }
    .parcel { position: absolute; width: 138px; letter-spacing: normal; filter: drop-shadow(0 10px 14px #0e2f854d); }
    .document { left: 140px; top: 228px; transform: rotate(-13deg); }
    .parcel.clipboard { right: 140px; top: 108px; transform: rotate(13deg); }
    .clients figure {
        position: absolute; margin: 0; font-size: 64px; font-weight: 750; letter-spacing: -.03em;
    }
    .clients figure img {
        display: block; width: 100%; border-radius: 20px;
        box-shadow: 0 24px 60px -14px #04184280;
    }
    .clients figcaption { position: absolute; width: 100%; bottom: calc(100% + 28px); }
    .clients .mac, .clients .windows { width: 462px; top: 455px; }
    .clients .mac, .clients .linux { left: 60px; }
    .clients .windows, .clients .iphone { right: 60px; }
    .clients .linux, .clients .iphone { bottom: 226px; }
    .clients .linux figcaption, .clients .iphone figcaption { top: calc(100% + 28px); bottom: auto; }
    .clients .linux { width: 414px; }
    .clients .iphone { width: 340px; }
    .clients .iphone img {
        border: 10px solid #121620; box-sizing: border-box; border-radius: 52px; outline: 2px solid #6f7b91;
    }
    .clients small {
        display: inline-block; vertical-align: middle; margin: 0 0 .16em .28em; padding: 7px 17px;
        font-size: .66em; letter-spacing: -.02em; background: var(--accent); color: #123ba7; border-radius: 20px;
    }
    .clients .android { top: 694px; width: 404px; height: 844px; border-width: 10px; border-radius: 48px; }
    .clients .document { left: 90px; top: 954px; width: 112px; }
    .clients.tablet figure { font-size: 52px; }
    .clients.tablet .mac, .clients.tablet .windows { width: 520px; top: 242px; }
    .clients.tablet .linux { width: 364px; left: 82px; bottom: 128px; }
    .clients.tablet .iphone { width: 254px; right: 192px; bottom: 128px; }
    .clients.tablet .iphone img { border-radius: 40px; }
    .clients.tablet .android { top: 324px; width: 924px; height: 526px; }
    .clients.tablet .document { left: 920px; top: 187px; width: 90px; }
</style>`;

function orbits(width, height, rx, ry) {
    return `<svg class="orbits" width="${width}" height="${height}">
        <g transform="translate(${width / 2} ${height / 2}) rotate(-12)">
            <ellipse rx="${rx}" ry="${ry}" stroke-dasharray="4 14" stroke-width="4" stroke-linecap="round"/>
            <ellipse rx="${rx * 1.24}" ry="${ry * 1.24}" opacity=".6"/>
            <ellipse rx="${rx * 1.5}" ry="${ry * 1.5}" opacity=".4"/>
            <circle cx="${rx * .744}" cy="${ry * .992}" r="11" fill="var(--line)"/>
            <circle cx="-${rx * .744}" cy="-${ry * .992}" r="11" fill="var(--line)"/>
        </g>
    </svg>`;
}

function clients(tablet, pdf) {
    const client = (name, label) => `<figure class="${name}">
        <img src="${data('image/webp', `${web}/${name}-devices.webp`)}">
        <figcaption>${label}</figcaption></figure>`;
    const android = data('image/png', `sources/${tablet ? 'tablet' : 'phone'}-files.png`);
    return `<!doctype html>${style}<body class="clients ${tablet ? 'tablet' : ''}">
        ${tablet ? orbits(1920, 1410, 852, 430) : orbits(1080, 2220, 409, 419)}
        <header>Share beyond <strong>Android</strong></header>
        ${client('mac', 'Mac')}${client('windows', 'Windows')}${pdf}
        ${client('linux', 'Linux')}<img class="android" src="${android}">
        ${client('iphone', 'iOS<small>Beta</small>')}`;
}

async function screenshots(browser, type, pdf, clipboard, scale = 1) {
    const tablet = type !== 'phone';
    const viewport = tablet ? { width: 1920, height: 1080 } : { width: 1080, height: 1920 };
    const page = await browser.newPage({ viewport, deviceScaleFactor: scale });
    const folder = `${out}/${type}Screenshots`;
    mkdirSync(folder, { recursive: true });
    async function save(filename, html) {
        await page.setContent(html);
        await page.evaluate(() => Promise.all(Array.from(document.images, img => img.decode())));
        await page.screenshot({ path: `${folder}/${filename}.png` });
    }

    const background = tablet ? orbits(1920, 1450, 935, 326) : orbits(1080, 2220, 554, 474);
    for (const [i, [name, first, second]] of shots.entries()) {
        const image = data('image/png', `sources/${tablet ? 'tablet' : 'phone'}-${name}.png`);
        const detail = {
            clipboard: `<aside class="quote">${clipboard}<span>“Meet at the<br>trailhead at 9 AM”</span></aside>`,
            status: `<div class="lead"></div><img class="zoom" src="${image}">`,
            notifications: `<aside class="reply"><img src="${data('image/webp', web + '/call.webp')}"></aside>`,
        };
        // Keep the entire app area in view and leave Android's system bars outside the frame.
        await save(`0${i + 1}-${name}`, `<!doctype html>${style}
            <body class="${name} ${i % 2 ? 'light' : ''} ${tablet ? 'tablet' : ''}">
                ${background}<header>${first} <strong>${second}</strong></header>
                <img class="android" src="${image}">${detail[name] ?? ''}`);
    }
    await save('05-clients', clients(tablet, pdf));
    await page.close();
}

const browser = await chromium.launch();
try {
    const page = await browser.newPage();
    // Use the Android adaptive icon's visible 72 dp square, leaving masking to Play.
    const icon = await page.evaluate(([background, foreground]) => {
        const xml = text => new DOMParser().parseFromString(text, 'application/xml');
        const canvas = document.createElement('canvas');
        canvas.width = canvas.height = 512;
        const ctx = canvas.getContext('2d');
        ctx.fillStyle = xml(background).querySelector('solid').getAttribute('android:color');
        ctx.fillRect(0, 0, 512, 512);
        ctx.scale(512 / 72, 512 / 72);
        ctx.translate(-18, -18);
        for (const path of xml(foreground).querySelectorAll('path')) {
            ctx.fillStyle = path.getAttribute('android:fillColor');
            ctx.fill(new Path2D(path.getAttribute('android:pathData')));
        }
        return canvas.toDataURL();
    }, ['background', 'foreground'].map(layer => read(`${drawable}/ic_launcher_${layer}.xml`)));
    writeFileSync(`${out}/icon.png`, Buffer.from(icon.split(',')[1], 'base64'));

    const [pdf, clipboard] = await page.evaluate(html => {
        const site = new DOMParser().parseFromString(html, 'text/html');
        return ['document', 'clipboard'].map(name => site.querySelector(`.parcel.${name}`).outerHTML);
    }, read(`${web}/index.html`));
    await page.setViewportSize({ width: 1024, height: 500 });
    await page.setContent(`<!doctype html>${style}<body>${orbits(1024, 500, 324, 127)}<b>Selo</b>${pdf}${clipboard}`);
    await page.screenshot({ path: `${out}/featureGraphic.png` });

    await screenshots(browser, 'phone', pdf, clipboard);
    await screenshots(browser, 'sevenInch', pdf, clipboard);
    await screenshots(browser, 'tenInch', pdf, clipboard, 4 / 3);
} finally {
    await browser.close();
}
