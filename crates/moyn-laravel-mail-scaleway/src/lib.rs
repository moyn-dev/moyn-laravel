//! A mail transport for Scaleway's Transactional Email, for Laravel for Rust applications.
//!
//! Register [`ScalewayServiceProvider`], set `MAIL_MAILER=scaleway`, and give the mailer its key and Project with
//! `SCALEWAY_SECRET_KEY` and `SCALEWAY_PROJECT_ID`. When the default mailer sends through Scaleway, a missing value
//! stops the application at start, naming the variable. The crate's `README.md` says the rest.

#![warn(missing_docs)]

mod error;
mod settings;
mod transport;

use std::collections::BTreeSet;

use laravel::config::mail::{CustomMailer, Mail, MailerConfig};
use laravel::config::{Config, DriverSettings, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;

pub use error::{Failure, Rejection};
pub use settings::{DRIVER, Scaleway};
pub use transport::ScalewayTransport;

/// Registers the `scaleway` driver and adds a `scaleway` mailer read from the environment.
///
/// The application's own configuration runs after it, so it may replace that mailer or add more with
/// [`Scaleway::new`].
#[derive(Debug, Default)]
pub struct ScalewayServiceProvider;

impl ServiceProvider for ScalewayServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.mail.add_mailer(DRIVER, Scaleway::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.mail().extend(DRIVER, async |_app, definition| {
            ScalewayTransport::new(definition.name(), definition.settings::<Scaleway>()?.clone())
        });
    }

    fn boot(&self, app: &Container) -> impl Future<Output = laravel::Result<()>> + Send {
        std::future::ready(check(&app.config().mail))
    }
}

/// Checks every Scaleway mailer the default mailer sends through, itself or by failing over, so a missing value
/// stops the start rather than the first email. A Scaleway mailer that is only named in a send is checked then.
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
                DriverSettings::downcast::<Scaleway>(settings.as_ref(), format_args!("mailer `{name}`"))?
                    .check(name)?;
            }
            _ => {}
        }
    }

    Ok(())
}
