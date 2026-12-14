//! Postgres `LISTEN`, once per process: the part `moyn-laravel-relay` and every other crate that listens share.
//!
//! A pooled connection goes back to the pool after each query, and its `LISTEN` with it, so hearing `NOTIFY` takes a
//! connection of its own. [`Listener`] holds one for the whole process and carries every channel a crate asks for on
//! it; [`Dialer`] makes it from `DATABASE_URL`, with TLS, as the framework's pool reads it.
//!
//! A crate's provider calls [`register`], and the crate takes the listener from the container:
//!
//! ```ignore
//! let listener = app.resolve::<moyn_laravel_listen::Listener>().await?;
//! let mut heard = listener.listen("live_events").await;
//! ```

mod dial;
mod listener;

use laravel::container::Registrar;

pub use dial::{Dialer, LISTENER_NAME};
pub use listener::{Heard, Listener};

/// Binds the process's [`Listener`], built on first use from the default database connection. Every crate that
/// listens calls it from its provider; the last binding wins, so the application holds one listener, and one
/// connection, however many crates call it.
pub fn register(app: &mut Registrar) {
    app.singleton(async |app| Listener::start(app.config()));
}
