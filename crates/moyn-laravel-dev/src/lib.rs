//! A local install from a fresh checkout, the same in every app of ours.
//!
//! - `dev:setup` makes a checkout run: `.env`, its key, Postgres, the database, migrations, the seed, a way in.
//! - `dev:front` puts the checkout behind one Caddy at `https://<checkout>.<app>.localhost`.
//! - [`check`] holds the rules the compiler does not, as helpers an app calls from a test, one line each.
//!
//! The app gives what is its own in one [`Dev`], to [`DevServiceProvider`]. Each checkout of an app is told apart by
//! its folder's name ([`Local`]), so two run at once.

pub mod check;
mod env;
mod front;
mod local;
mod setup;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use env::{env_value, with_env_value};
pub use front::caddy_trusted;
pub use local::Local;

/// What an app is called on a laptop, and how it is entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dev {
    /// The main clone's name and host, `<name>.localhost`; a worktree is `<checkout>.<name>.localhost`.
    pub name: &'static str,
    /// The main clone's database; a worktree's is `<database>_<checkout>`.
    pub database: &'static str,
    /// The main clone's port; a worktree's is offset by 1 to 899, from its name. Give each app its own thousand.
    pub port: u16,
    /// The main clone's Vite port, offset the same way.
    pub vite_port: u16,
    /// The port of the Postgres container `dev:setup` starts when nothing answers.
    pub postgres_port: u16,
    /// The app's command `dev:setup` runs last, which prints how to sign in.
    pub way_in: &'static str,
}

/// Brings `dev:setup` and `dev:front`, and on a local install trusts loopback's `X-Forwarded-*`: Caddy in front then
/// makes links and OAuth callbacks say `https`.
#[derive(Debug, Clone, Copy)]
pub struct DevServiceProvider {
    dev: Dev,
}

impl DevServiceProvider {
    #[must_use]
    pub const fn new(dev: Dev) -> Self {
        Self { dev }
    }
}

impl ServiceProvider for DevServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.instance(self.dev);
        app.discover(env!("CARGO_CRATE_NAME"));
        if app.config().app.env.is_local() {
            app.middleware().trust_proxies(["127.0.0.1/32", "::1/128"]);
        }
    }
}
