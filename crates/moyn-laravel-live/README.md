# moyn-laravel-live

A live stream for Laravel for Rust applications (`laravel-rust` 0.4): numbered events stored in Postgres, read over a
WebSocket from the last number a reader holds.

The application adds an event inside the transaction of the action whose change it tells, so the event is stored
with the change or not at all. A reader opens a socket, says the last number it holds, and gets every event after
it, then each new one, in order, each once. Every server listens on Postgres for `NOTIFY`, so a reader on one server
hears what an action on another added. The table is the truth: a lost notify costs a moment, never an event.

## Adding it to an application

```rust
use laravel::Application;
use moyn_laravel_live::LiveServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(LiveServiceProvider);
    })
```

and in the application's routes, outside a guard, since the ticket signs the socket in:

```rust
route.group(moyn_laravel_live::routes);
```

The provider brings the crate's tables as a migration and the hub that listens for new events.

## Writing and reading

```rust
use serde_json::json;

// In the action's transaction: stored with the change, or not at all. Gives the event's number.
let seq = moyn_laravel_live::append(account_id, "walkthrough:12", json!({"step": 3})).await?;

// For a caller the application lets read the stream. Hand it to the browser.
let ticket = moyn_laravel_live::ticket(account_id, "walkthrough:12", "member:ada").await?;

// Who reads the stream now, one entry a socket.
let holders = moyn_laravel_live::present(account_id, "walkthrough:12").await?;

// Remove the stream and its events. A later append starts it again from 1.
moyn_laravel_live::clear(account_id, "walkthrough:12").await?;
```

A stream belongs to an account and has a name; it is made by its first event or its first ticket. A ticket opens
sockets for 30 seconds (`TICKET_LIFE`) and is kept nowhere, so it cannot be taken back early. A socket opened in time
reads on for as long as it stays open. Whoever holds a ticket may read the stream: make one only for a caller the
application lets read it.

## The socket

`GET /live?ticket=…`. A socket only reads. Each frame is a text frame of one JSON object, at protocol version 2
(`VERSION`).

| From | Frame | Meaning |
| --- | --- | --- |
| reader | `{"type": "hello", "v": 2, "after": 41}` | the first frame: the last number the reader holds, 0 or absent for none |
| reader | `{"type": "ping"}` | answered with `pong` |
| server | `{"type": "welcome", "v": 2, "stream": "…"}` | the hello was taken |
| server | `{"type": "event", "seq": 42, "body": {…}}` | one event |
| server | `{"type": "replayed", "seq": 57}` | every event after the reader's number is sent; what follows comes as it is added |
| server | `{"type": "here", "holders": ["member:ada", "recorder"]}` | who reads the stream now, this socket among them |
| server | `{"type": "pong"}` | |

The server closes a socket with `4400` for a bad first frame, `4426` for a version it does not speak, and `4410`
when the stream was cleared while the socket read it.

Who is here is kept only while a socket lives. It is never numbered nor replayed.

## Beside `moyn-laravel-relay`

`moyn-laravel-relay` does the other job: it tells a page "something changed, ask again", with no table and no order.
The two share the one listening connection of the process, through `moyn-laravel-listen`. Take all three from this
repository at one commit: cargo builds a crate taken at two commits twice, and the process then holds two listeners.
The `versions` check of `moyn-laravel-dev` fails a lock file that holds one of them twice.

## Tests

The tests need a PostgreSQL server at `DATABASE_URL`.
