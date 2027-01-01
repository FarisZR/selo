import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

function receiver(size) {
    let now = 0;
    const elements = {};
    const context = {
        document: { querySelector: key => elements[key] ??= {} },
        location: { hash: '#home' },
        performance: { now: () => now },
        IntersectionObserver: class { observe() {} },
        addEventListener() {}, clearInterval, clearTimeout,
    };
    runInNewContext(readFileSync('web/static/app.js', 'utf8'), context);
    return (time, kind, written) => {
        now = time;
        context.update({ data: { kind, written, files: [{ path: 'example', size }] } });
        return elements['#detail'].textContent;
    };
}

test('receiver measures only new bytes and active time after a pause', () => {
    const send = receiver(100_000);
    send(0, 'receiving', 0);
    assert.doesNotMatch(send(150, 'progress', 500), /\/s|remaining/);
    assert.match(send(1000, 'progress', 2000), /2 KB\/s · 0:49 remaining/);
    assert.equal(send(1500, 'waiting', 3000), '3 KB of 100 KB · Will resume automatically · Keep this tab open');
    assert.equal(send(60_000, 'receiving', 3000), '3 KB of 100 KB · Keep this tab open');
    assert.match(send(62_000, 'progress', 5000), /1 KB\/s · 1:35 remaining/);
    assert.doesNotMatch(send(63_000, 'progress', 100_000), /\/s|remaining/);
});

test('reopened transfers round remaining seconds up and show hours', () => {
    const send = receiver(8_205_001);
    send(0, 'waiting', 1_000_000);
    send(5000, 'receiving', 1_000_000);
    assert.doesNotMatch(send(6000, 'progress', 1_000_000), /\/s|remaining/);
    assert.match(send(7000, 'progress', 1_004_000), /2 KB\/s · 1:00:01 remaining/);
});
