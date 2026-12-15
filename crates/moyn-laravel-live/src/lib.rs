//! A live stream: numbered events stored in Postgres, read over a WebSocket from the last number a reader holds.
//!
//! The application adds an event with [`append`], inside the transaction of the action whose change it tells, so the
//! event is stored with the change or not at all. A reader opens `GET /live?ticket=…` with a [`ticket`] the
//! application made for it, says the last number it holds, and gets every event after it, then each new one, in
//! order, each once. Every server listens on Postgres for `NOTIFY live_events`, on the one connection it shares with
//! `moyn-laravel-relay` (`moyn-laravel-listen`), so a reader on one server hears what an action on another added;
//! the table is the truth, and a lost notify costs a moment, never an event.
//!
//! `moyn-laravel-relay` sits beside this crate and does the other job: it tells an Inertia page "something changed,
//! ask again", with no table and no order. The two share only the listening connection; see the relay's docs for
//! how they would merge.
//!
//! A socket only reads. Each one is told who reads the stream with it ([`present`]), by the holder its ticket names;
//! that is kept only while the socket lives, never numbered nor replayed. [`clear`] removes a stream and its events.

mod feed;
mod frames;
mod hub;
mod model;
mod socket;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::prelude::*;

pub use feed::{TICKET_LIFE, append, clear, present, ticket};
pub use frames::VERSION;
pub use model::{LiveEvent, LiveStream};
pub use socket::read;

use crate::hub::Hub;

laravel::db::migrations!(fn migrations = "database/migrations");

/// The reading socket, `GET /live?ticket=…`. Its ticket signs it in, so mount it outside a guard:
///
/// ```ignore
/// route.group(moyn_laravel_live::routes);
/// ```
pub fn routes(route: &mut Router) {
    route.get("/live", read);
}

/// Registers the tables and the hub that listens for new events.
#[derive(Debug, Default)]
pub struct LiveServiceProvider;

impl ServiceProvider for LiveServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        moyn_laravel_listen::register(app);
        app.singleton(async |app| {
            let listener = app.resolve::<moyn_laravel_listen::Listener>().await?;
            Ok(Hub::start(&listener).await)
        });
    }
}
