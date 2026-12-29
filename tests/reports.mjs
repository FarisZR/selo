import assert from 'node:assert/strict';
import { test } from 'node:test';
import { errorEvent, sendReport } from '../web/static/reports.js';

test('receiver failures include only fixed code locations and report metadata', () => {
    for (const kind of ['start', 'update', 'worker', 'wasm']) {
        const event = errorEvent(kind, 'https://getselo.app');
        assert.deepEqual(Object.keys(event).sort(),
            ['environment', 'event_id', 'exception', 'level', 'release', 'timestamp']);
        assert.equal(event.environment, 'production');
        assert.match(event.event_id, /^[a-f0-9]{32}$/);
        const [error] = event.exception.values;
        const [frame] = error.stacktrace.frames;
        assert.match(frame.filename, /^(app|worker)\.js$/);
        assert.match(frame.function, /^(start|update|onmessage|run)$/);
        assert.equal(error.value, 'Browser receiver failed in ' + frame.function);
    }
    const secret = 'selo://pair/private';
    assert.equal(errorEvent(secret, secret), undefined);
    assert.equal(errorEvent('__proto__', secret), undefined);
    assert.doesNotMatch(JSON.stringify(errorEvent('worker', secret)), /private/);
});

test('an opt-out returns before accessing browser data or loading the SDK', async () => {
    await sendReport('start', () => false);
});
