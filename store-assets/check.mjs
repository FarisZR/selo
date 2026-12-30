import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { basename } from 'node:path';

process.chdir(`${import.meta.dirname}/google-play/en-US`);
const read = file => readFileSync(file, 'utf8').trim();

for (const [file, limit] of [
    ['title.txt', 30],
    ['short_description.txt', 80],
    ['full_description.txt', 4000],
    ['changelogs/default.txt', 500],
]) {
    const text = read(file);
    assert(text.length && text.length <= limit, `${file} must have 1–${limit} characters`);
    if (limit <= 80) assert.doesNotMatch(text, /[\r\n]/);
}

const descriptions = new Map(read('alt-text.txt').split(/\r?\n/).map(line => line.split(' | ')));
function checkImage(file, width, height, alpha = false) {
    const png = readFileSync(`images/${file}`);
    assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', file);
    assert.equal(png.subarray(-8, -4).toString(), 'IEND', file);
    assert.equal(png.readUInt32BE(16), width, file);
    assert.equal(png.readUInt32BE(20), height, file);
    // The PNG header stores the bit depth followed by 2 for RGB or 6 for RGBA.
    assert.deepEqual([...png.subarray(24, 26)], [8, alpha ? 6 : 2], file);
    assert(png.length <= (alpha ? 1 : 8) * 1024 * 1024, `${file} is too large`);
    const alt = descriptions.get(basename(file));
    assert(alt?.trim() && alt.length <= 140, `Missing or long alt text for ${file}`);
}

checkImage('icon.png', 512, 512, true);
checkImage('featureGraphic.png', 1024, 500);
const shots = ['01-files.png', '02-clipboard.png', '03-status.png', '04-notifications.png', '05-clients.png'];
let screenshotCount = 0;
for (const [folder, width, height] of [
    ['phoneScreenshots', 1080, 1920],
    ['sevenInchScreenshots', 1920, 1080],
    ['tenInchScreenshots', 2560, 1440],
]) {
    const images = readdirSync(`images/${folder}`).filter(file => !file.startsWith('.')).sort();
    assert.deepEqual(images, shots, folder);
    for (const file of images) checkImage(`${folder}/${file}`, width, height);
    screenshotCount += images.length;
}
console.log(`Checked Play listing text, icon, feature graphic and ${screenshotCount} phone and tablet screenshots.`);
