// Only the receiver can report a failure. Never hand Sentry an exception,
// browser event or worker message: any of them can contain transfer data.
const failures = {
    start: ['ReceiverStartupError', 'app.js', 'start'],
    update: ['ReceiverDisplayError', 'app.js', 'update'],
    worker: ['ReceiverWorkerError', 'worker.js', 'onmessage'],
    wasm: ['ReceiverRuntimeError', 'worker.js', 'run'],
};

export function errorEvent(kind, origin) {
    if (!Object.hasOwn(failures, kind)) return;
    const [type, filename, name] = failures[kind];
    return {
        event_id: crypto.randomUUID().replaceAll('-', ''),
        timestamp: Date.now() / 1000,
        level: 'error',
        environment: origin === 'https://getselo.app' ? 'production' : 'development',
        release: '__RELEASE__',
        exception: { values: [{
            type, value: 'Browser receiver failed in ' + name,
            stacktrace: { frames: [{ filename, function: name, in_app: true }] },
        }] },
    };
}

export async function sendReport(kind, enabled) {
    if (!enabled()) return;
    const event = errorEvent(kind, location.origin);
    if (!event) return;
    const { default: sdk } = await import('./sentry.js');
    if (!enabled()) return;
    const client = new sdk.BrowserClient({
        dsn: 'https://42acacdb9998da021f3847018762ed89@o4511192693014528.ingest.de.sentry.io/4512687544205393',
        integrations: [],
        stackParser: sdk.defaultStackParser,
        transport: sdk.makeFetchTransport,
        transportOptions: { fetchOptions: { credentials: 'omit', referrerPolicy: 'no-referrer' } },
        dataCollection: { userInfo: false, cookies: false, httpHeaders: false, httpBodies: false, urlQueryParams: false },
        sendClientReports: false,
    });
    client.init();
    client.sendEvent(event);
    await client.close(2000);
}
