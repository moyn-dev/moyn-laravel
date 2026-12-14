//! Hints to a user's devices, without a WebSocket server and without a queue.
//!
//! A hint says "something of yours changed: this kind of thing, with these ids". It never carries text: the device
//! fetches what changed, and the app checks its rights at that fetch. So a hint can leak nothing but "something
//! changed", and losing one costs a moment, never data: the device finds out at its next fetch.
//!
//! 1. [`tell`] runs `pg_notify` on the caller's own connection. Inside `db::transaction` Postgres sends it when the
//!    transaction commits and not at all when it rolls back: told if and only if saved.
//! 2. Each process hears every note on the one `LISTEN` connection it shares with other crates
//!    (`moyn-laravel-listen`), and hands it to the streams of this process that belong to the users it names.
//! 3. [`streams`] mounts `GET /relay`: one server-sent event stream per device, for every hint of the session's user.
//!    It needs no channel and no callback: a stream is its user's, and a hint is told to users.
//! 4. The device's client, `client/hints.ts`, hands each hint to the page that asked for its kind.
//!
//! ```ignore
//! .with_providers(|providers| {
//!     providers.add(RelayServiceProvider::new());
//! })
//! .with_routing(|routing, _| {
//!     routing.web(moyn_laravel_relay::streams::<User>);
//! })
//!
//! // In a write, inside its transaction:
//! moyn_laravel_relay::tell([user_id], "chat.changed", &[("conversation", 12), ("seq", 41)]).await?;
//! ```
//!
//! # Beside `moyn-laravel-live`
//!
//! `moyn-laravel-live`, a crate of ours that is not public yet, hands out numbered events, in order, each once, from a table, over a WebSocket. This crate
//! keeps no table: the app keeps its own numbers (a counter per conversation, say) and a hint names the new one. The
//! two share only the listening connection.

mod hub;
mod stream;
mod tell;

use std::time::Duration;

use laravel::auth::Authenticatable;
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::prelude::*;

pub use crate::tell::{HEAVIEST_NOTE, tell};

use crate::hub::Hub;
use crate::stream::Relay;

/// The device's stream, `GET /relay`, for the session's user of type `U`. Mount it in the `web` group, so the
/// session is there.
pub fn streams<U: Authenticatable>(route: &mut Router) {
    route.get("/relay", stream::stream::<U>);
}

/// Registers the relay: this process's hub on the shared listening connection.
#[derive(Clone, Debug)]
pub struct RelayServiceProvider {
    renew_after: Duration,
}

impl Default for RelayServiceProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayServiceProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            renew_after: Duration::from_secs(300),
        }
    }

    /// How long a stream stays open before its device opens a new one, and the session is asked again. Five minutes
    /// unless set; keep it under the request timeout of every proxy on the way.
    #[must_use]
    pub const fn renew_after(mut self, renew_after: Duration) -> Self {
        self.renew_after = renew_after;
        self
    }
}

impl ServiceProvider for RelayServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.instance(Relay {
            renew_after: self.renew_after,
        });
        moyn_laravel_listen::register(app);
        app.singleton(async |app| {
            let listener = app.resolve::<moyn_laravel_listen::Listener>().await?;
            Ok(Hub::start(&listener).await)
        });
    }
}
