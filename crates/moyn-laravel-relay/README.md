# moyn-laravel-relay

Hints to a user's devices, without a WebSocket server and without a queue. A write tells the users it concerns, with
`pg_notify` in its own transaction; every process hears the note on one `LISTEN` connection; each device reads every
hint of its user over one server-sent event stream.

```text
write, in its transaction ─▶ tell(users, "chat.changed", ids) ─▶ pg_notify('live_relay') at commit
    ─▶ every process's LISTEN (moyn-laravel-listen) ─▶ GET /relay, one per device ─▶ the page fetches what changed
```

A hint is a name and some numbers, never text. The device fetches what changed, and the app checks its rights at that
fetch. So a hint can leak nothing but "something changed", and a lost one costs a moment, never data.

## Use

```rust
use moyn_laravel_relay::RelayServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(RelayServiceProvider::new());
    })
    .with_routing(|routing, _| {
        routing.web(moyn_laravel_relay::streams::<User>); // GET /relay, with the session
    })
```

In a write, inside its transaction:

```rust
laravel::db::transaction(async |_| {
    // … save the message, take the conversation's next number …
    moyn_laravel_relay::tell([sender_user, reader_user], "chat.changed", &[("conversation", 12), ("seq", 41)]).await
})
.await?;
```

- Told if and only if saved: Postgres sends a note at commit and drops it on rollback. Outside a transaction it goes
  at once.
- `ids` are numbers by type, so no text can ride a hint.
- One hint goes out as one note for all its users; when they do not fit in one (Postgres caps a note at 8000 bytes),
  as several.

## The stream

`GET /relay`

- The session's user's stream; a guest is refused as the framework refuses one.
- Sends `relay:open` with `{"renew_in": 300}` first, then each hint told to its user, named as told, with its ids as
  data: `event: chat.changed`, `data: {"conversation":12,"seq":41}`.
- Ends after `renew_in` (five minutes; `RelayServiceProvider::renew_after`), so the session is asked again for an
  open device. Keep it under the request timeout of every proxy on the way.
- Ends early when the process lost notes (a lost database connection, a stream too slow to take them): the device
  comes back and fetches.
- Answers `503` while the process is not listening, since a stream opened then could miss a hint without ending.
- Sends a comment every 15 seconds on a quiet stream, under the 60 seconds at which proxies drop an idle one.

## The client

`client/hints.ts` is the device's half. Copy it into the app; it is not published to npm.

```ts
import { hints } from './hints';

const live = hints();
const stop = live.on('chat.changed', ({ conversation, seq }) => {
    if (seq > held(conversation)) fetchWhatChanged(conversation, seq);
});
live.onStatusChange((connected) => connected && fetchEverythingLive()); // a hint may have been missed
```

It opens the next stream before the old one ends, so renewing leaves no gap, and tries again with a growing pause
while streams fail.
