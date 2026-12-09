//! Which providers an install offers, read from its environment.

use laravel::config::{Env, Section};

/// The issuer of Google's sign-in.
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";

/// The providers an install offers, in the order its sign-in page shows them.
///
/// | Variable | What it holds |
/// | --- | --- |
/// | `SIGNIN_PROVIDERS` | The providers' names, comma separated, such as `github,google,tailnet` |
/// | `{NAME}_ISSUER` | An OpenID Connect provider's issuer address; `google` defaults to Google's |
/// | `{NAME}_LABEL` | What the sign-in page calls it; `github` and `google` have their own |
/// | `{NAME}_TRUST_EMAIL` | `true` when the issuer's administrator vouches for every address it sends |
/// | `{NAME}_CLIENT_ID`, `{NAME}_CLIENT_SECRET`, `{NAME}_REDIRECT_URI` | The OAuth client, read by the framework's `social` section |
///
/// `github` is GitHub's OAuth, through the framework's social login; every other name is an OpenID Connect provider.
#[derive(Debug, Clone, Section)]
pub struct SignInConfig {
    /// The providers, in order.
    #[env(with = providers_from_env)]
    pub providers: Vec<ProviderConfig>,
}

impl SignInConfig {
    /// The provider named `name`, when the install offers it.
    #[must_use]
    pub fn provider(&self, name: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|provider| provider.name == name)
    }
}

/// One provider an install offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderConfig {
    /// Its name in addresses, such as `google`: `/auth/google/redirect`.
    pub name: String,
    /// What the sign-in page calls it, such as `Google`.
    pub label: String,
    /// How it signs people in.
    pub kind: Kind,
}

/// How a provider signs people in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// GitHub's OAuth, which is not OpenID Connect: the framework's social login.
    GitHub,
    /// OpenID Connect, found by discovery at the issuer's address.
    OpenIdConnect {
        /// The issuer, exactly as its ID tokens name it in `iss`.
        issuer: String,
        /// Whether to take every email address the issuer sends as verified, although it sends no `email_verified`.
        /// Only for an issuer whose administrator the application trusts, such as a customer's own.
        trust_email: bool,
    },
}

/// The prefix of a provider's variables: `tail-net` reads `TAIL_NET_…`, as the framework's `social` section does.
#[must_use]
pub fn env_prefix(name: &str) -> String {
    name.to_ascii_uppercase().replace('-', "_")
}

fn providers_from_env(env: &Env) -> Option<Vec<ProviderConfig>> {
    let names: String = env.get("SIGNIN_PROVIDERS")?;
    let mut providers: Vec<ProviderConfig> = Vec::new();
    for name in names.split(',').map(|name| name.trim().to_ascii_lowercase()) {
        if name.is_empty() || providers.iter().any(|provider| provider.name == name) {
            continue;
        }
        let prefix = env_prefix(&name);
        let label: Option<String> = env.get(&format!("{prefix}_LABEL"));
        let provider = if name == "github" {
            ProviderConfig {
                label: label.unwrap_or_else(|| "GitHub".to_owned()),
                kind: Kind::GitHub,
                name,
            }
        } else {
            let issuer = env
                .get::<String>(&format!("{prefix}_ISSUER"))
                .or_else(|| (name == "google").then(|| GOOGLE_ISSUER.to_owned()))
                .unwrap_or_default();
            let trust_email = env
                .get::<String>(&format!("{prefix}_TRUST_EMAIL"))
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"));
            ProviderConfig {
                label: label.unwrap_or_else(|| {
                    if name == "google" {
                        "Google".to_owned()
                    } else {
                        name.clone()
                    }
                }),
                kind: Kind::OpenIdConnect { issuer, trust_email },
                name,
            }
        };
        providers.push(provider);
    }

    Some(providers)
}
