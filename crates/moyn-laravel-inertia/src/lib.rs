//! Inertia pages from typed structs, the same in every app of ours.
//!
//! - A page is one props struct that derives `Serialize` and `TS`, tied to its component by [`page!`] and rendered
//!   by [`render`]. The props every page receives are one struct marked [`shared!`], turned into props by [`share`].
//! - A field may be worked out only when the response includes it: [`Lazy`] (from [`lazy`] or [`once`]) and
//!   [`Later`] (from [`defer`] or [`optional`]). Each is typed as the value it gives.
//! - `pages:ts` writes every registered struct's TypeScript type; [`check::types`] fails a test when the committed
//!   types are not what it writes.
//! - `routes:ts` writes a route helper per handler from the router ([`routes`]); [`check::routes`] fails a test when
//!   the committed helpers are not what it writes. The helpers call the client's `route.ts`, which ships with this
//!   crate in `client/`.
//!
//! [`InertiaServiceProvider`] brings the two commands. [`registered`] lists what `page!`, `shared!` and [`page_type!`]
//! registered, for an app's own tools.

pub mod check;
mod pages;
mod props;
pub mod routes;
mod types;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use pages::{Kind, Page, Registered, Shared, flash, registered, render, share};
pub use props::{Later, Lazy, defer, lazy, once, optional, scroll};

/// What the macros expand to; not part of the API.
#[doc(hidden)]
pub mod __private {
    pub use inventory;
    pub use ts_rs;
}

/// Brings `pages:ts` and `routes:ts`.
#[derive(Debug, Clone, Copy, Default)]
pub struct InertiaServiceProvider;

impl ServiceProvider for InertiaServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
    }
}
