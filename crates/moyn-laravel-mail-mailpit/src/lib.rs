//! A mail transport that hands each email to [Mailpit](https://mailpit.axllent.org), for Laravel for Rust
//! applications.
//!
//! Register [`MailpitServiceProvider`], set `MAIL_MAILER=mailpit`, and give Mailpit's address with `MAILPIT_URL`
//! (`http://127.0.0.1:8025` when unset). When the default mailer sends through Mailpit, an address that is not an
//! `http` or `https` URL stops the application at start, naming the variable. The crate's `README.md` says the rest.

#![warn(missing_docs)]

mod error;
mod settings;
mod transport;

use std::collections::BTreeSet;

use laravel::config::mail::{CustomMailer, Mail, MailerConfig};
use laravel::config::{Config, DriverSettings, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

pub use error::Rejection;
pub use settings::{DRIVER, Mailpit};
pub use transport::MailpitTransport;

/// Registers the `mailpit` driver and adds a `mailpit` mailer read from the environment.
///
/// The application's own configuration runs after it, so it may replace that mailer or add more with
/// [`Mailpit::new`].
#[derive(Debug, Default)]
pub struct MailpitServiceProvider;

impl ServiceProvider for MailpitServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.mail.add_mailer(DRIVER, Mailpit::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.mail().extend(DRIVER, async |_app, definition| {
            MailpitTransport::new(definition.name(), definition.settings::<Mailpit>()?.clone())
        });
    }

    fn boot(&self, app: &Container) -> impl Future<Output = laravel::Result<()>> + Send {
        std::future::ready(check(&app.config().mail))
    }
}

/// Checks every Mailpit mailer the default mailer sends through, itself or by failing over, so a bad address stops
/// the start rather than the first email. A Mailpit mailer that is only named in a send is checked then. Whether
/// Mailpit answers is not checked here: it may start after the application.
fn check(mail: &Mail) -> laravel::Result<()> {
    let mut seen = BTreeSet::new();
    let mut next = vec![mail.default.as_str()];
    while let Some(name) = next.pop() {
        if !seen.insert(name) {
            continue;
        }
        match mail.mailers.get(name) {
            Some(MailerConfig::Failover(failover)) => next.extend(failover.mailers.iter().map(String::as_str)),
            Some(MailerConfig::Custom(CustomMailer { driver, settings })) if driver.eq_ignore_ascii_case(DRIVER) => {
                DriverSettings::downcast::<Mailpit>(settings.as_ref(), format_args!("mailer `{name}`"))?.check(name)?;
            }
            _ => {}
        }
    }

    Ok(())
}
