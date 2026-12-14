// The client half of moyn-laravel-relay: one server-sent event stream per device, `GET /relay`, for every hint of
// the signed-in user. Copy it into the app (README.md, "The client").
//
// - A hint is a name and some ids, never text: `chat.changed` with `{ conversation: 12, seq: 41 }`. A page asks for
//   the names it cares for with `on`, compares the ids with what it holds, and fetches what it lacks.
// - A stream says `relay:open` with `renew_in` seconds, and ends then. Before it does, the device opens the next one,
//   and lets the old one go once the new one is open: no gap.
// - A stream that ends early (a lost connection, a restart, a process that missed notes) reports "not connected",
//   and the next one "connected". A page that holds anything live fetches it again then: a hint may have been missed.

export type Ids = Record<string, number>;
export type HintHandler = (ids: Ids) => void;

export type Hints = {
    /** Hears hints of this name; gives back the function that stops it. */
    on(event: string, handler: HintHandler): () => void;
    /** Hears the stream come and go; gives back the function that stops it. */
    onStatusChange(watch: (connected: boolean) => void): () => void;
    /** Whether a stream is open now. */
    connected(): boolean;
};

export type HintsOptions = {
    /** Where the stream is mounted. */
    url?: string;
};

/** How long before a stream's end the next one opens. */
const OVERLAP = 15;
/** Waits between tries while streams fail, in milliseconds. */
const BACKOFF = [1000, 2000, 5000, 10000, 30000];

type Stream = { controller: AbortController; renew: number | null };

export function hints(options: HintsOptions = {}): Hints {
    // The crate's route, which `routes:ts` does not list: it writes helpers for the app's own handlers only.
    // ast-grep-ignore: no-hand-built-path
    const url = options.url ?? '/relay';
    const handlers = new Map<string, Set<HintHandler>>();
    const watchers = new Set<(connected: boolean) => void>();
    let current: Stream | null = null;
    let next: Stream | null = null;
    let isConnected = false;
    let failures = 0;
    let retry: number | null = null;
    let started = false;

    const report = (now: boolean) => {
        if (now === isConnected) return;
        isConnected = now;
        watchers.forEach((watch) => watch(now));
    };

    const close = (stream: Stream | null) => {
        if (!stream) return;
        if (stream.renew !== null) window.clearTimeout(stream.renew);
        stream.controller.abort();
    };

    const dispatch = (event: string, data: string) => {
        let ids: Ids;
        try {
            ids = JSON.parse(data) as Ids;
        } catch {
            return;
        }
        handlers.get(event)?.forEach((handler) => handler(ids));
    };

    const later = () => {
        if (retry !== null) return;
        const wait = BACKOFF[Math.min(failures, BACKOFF.length - 1)];
        failures += 1;
        retry = window.setTimeout(() => {
            retry = null;
            open();
        }, wait);
    };

    const promote = (stream: Stream) => {
        if (current !== stream) {
            close(current);
            current = stream;
        }
        if (next === stream) next = null;
        failures = 0;
        report(true);
    };

    const lost = (stream: Stream) => {
        if (current === stream) {
            current = null;
            if (!next) {
                report(false);
                later();
            }
        } else if (next === stream) {
            next = null;
            if (!current) {
                report(false);
                later();
            }
        }
    };

    const read = async (stream: Stream, body: ReadableStream<Uint8Array>) => {
        const reader = body.getReader();
        const decoder = new TextDecoder();
        let buffer = '';
        for (;;) {
            const { value, done } = await reader.read();
            if (done) return;
            buffer += decoder.decode(value, { stream: true }).replace(/\r\n?/g, '\n');
            let end: number;
            while ((end = buffer.indexOf('\n\n')) >= 0) {
                const frame = buffer.slice(0, end);
                buffer = buffer.slice(end + 2);
                let event = 'message';
                const data: string[] = [];
                for (const line of frame.split('\n')) {
                    if (line.startsWith('event:')) event = line.slice(6).trim();
                    else if (line.startsWith('data:')) data.push(line.slice(5).trimStart());
                }
                if (data.length === 0) continue;
                if (event === 'relay:open') {
                    const renewIn = Number((JSON.parse(data.join('\n')) as { renew_in?: unknown }).renew_in);
                    promote(stream);
                    if (Number.isFinite(renewIn) && renewIn > 0) {
                        stream.renew = window.setTimeout(open, Math.max(renewIn - OVERLAP, renewIn / 2) * 1000);
                    }
                } else {
                    dispatch(event, data.join('\n'));
                }
            }
        }
    };

    const open = () => {
        if (retry !== null) {
            window.clearTimeout(retry);
            retry = null;
        }
        close(next);
        const stream: Stream = { controller: new AbortController(), renew: null };
        next = stream;
        void (async () => {
            try {
                const response = await fetch(url, {
                    credentials: 'same-origin',
                    headers: { Accept: 'text/event-stream' },
                    signal: stream.controller.signal,
                });
                if (!response.ok || !response.body) throw new Error(`relay: ${response.status}`);
                await read(stream, response.body);
            } catch {
                // An abort is a stream let go on purpose; anything else is lost below.
            }
            if (!stream.controller.signal.aborted) lost(stream);
        })();
    };

    const start = () => {
        if (started) return;
        started = true;
        open();
    };

    return {
        on(event, handler) {
            start();
            let held = handlers.get(event);
            if (!held) {
                held = new Set();
                handlers.set(event, held);
            }
            held.add(handler);
            return () => {
                held?.delete(handler);
                if (held?.size === 0) handlers.delete(event);
            };
        },
        onStatusChange(watch) {
            start();
            watchers.add(watch);
            return () => watchers.delete(watch);
        },
        connected: () => isConnected,
    };
}
