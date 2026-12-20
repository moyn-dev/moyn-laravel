# moyn-laravel-listen

Postgres `LISTEN`, once per process, for Laravel for Rust applications (`laravel-rust` 0.4).

A pooled connection goes back to the pool after each query, and its `LISTEN` goes with it. Hearing `NOTIFY` therefore
takes a connection of its own. This crate holds one for the whole process and carries every channel on it, however
many crates listen. `moyn-laravel-live` and `moyn-laravel-relay` are built on it.

## Using it

The crate has no `ServiceProvider`: it is a part other crates build on. A crate that listens calls `register` from
its own provider, and takes the listener from the container:

```rust
use moyn_laravel_listen::{Heard, Listener};
use tokio::sync::broadcast::error::RecvError;

// In the crate's provider:
moyn_laravel_listen::register(app);

// Where it listens:
let listener = app.resolve::<Listener>().await?;
let mut heard = listener.listen("orders").await;
loop {
    match heard.recv().await {
        Ok(Heard::Note(payload)) => { /* a NOTIFY's payload */ }
        // The connection was lost, or this receiver fell behind: notes are gone either way.
        Ok(Heard::Lost) | Err(RecvError::Lagged(_)) => { /* read again what must not be missed */ }
        Err(RecvError::Closed) => break,
    }
}
```

Several crates may call `register`: the last binding of a type wins and each builds the same thing, so the
application holds one listener and one connection.

## What it promises

- **One connection.** Every channel rides it. `listen` waits up to two seconds for its `LISTEN` to stand, then
  returns.
- **It comes back.** A quiet connection is asked every 30 seconds whether it is still there. After a loss the
  listener dials again a second later and listens on every channel again.
- **A loss is told.** Postgres keeps no note for a listener that is away. Each receiver hears `Heard::Lost`, so a
  reader that must not miss a note reads what it needs again.
- **A slow receiver lags.** 1,024 notes wait for it; past that its `recv` answers `RecvError::Lagged`, as `tokio`'s
  broadcast does, and it goes on from the oldest note still held.

## The connection

`Dialer` reads `DATABASE_URL` as the framework's pool reads it, so a URL the pool takes, this takes: the same keys,
and `sslmode` as libpq means it. `prefer` and `require` encrypt without checking the server's certificate;
`verify-ca` and `verify-full` check it against `sslrootcert`, or else the web's roots and the system's, and both
check the host name. The connection names itself `moyn-laravel-listen` unless the URL names another
`application_name`.

An application that wants a `LISTEN` connection without the shared listener can use `Dialer::listen` directly.

## Tests

The tests need a PostgreSQL server at `DATABASE_URL`.
