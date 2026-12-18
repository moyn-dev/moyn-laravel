//! Sign-in by OpenID Connect and by GitHub, for Laravel for Rust applications.
//!
//! A provider is configured, not coded: an OpenID Connect provider is its issuer's address, found by discovery, so
//! Google and a Tailscale tsidp are two configurations of one flow. GitHub, which is not OpenID Connect, goes
//! through the framework's social login. Either way the application gets an [`Arrival`]: an [`Identity`], checked, and
//! the provider's [`Token`] when it gave one. Who may come in, and what is done with the token, is the application's
//! rule. [`refresh`] trades a token's refresh token for a new one; the crate keeps nothing.
//!
//! The application adds two routes and calls [`redirect`] and [`arrival`] from them; see the README.

#![warn(missing_docs)]

mod config;
#[cfg(feature = "testing")]
mod fake;
mod github;
mod oidc;
mod token;

use laravel::config::{Config, Env};
use laravel::container::Container;
#[cfg(feature = "testing")]
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::{Redirect, Request};
use laravel::session::Session;
use serde::{Deserialize, Serialize};

pub use config::{GOOGLE_ISSUER, Kind, ProviderConfig, SignInConfig, env_prefix};
#[cfg(feature = "testing")]
pub use fake::{SignInFake, fake};
/// The provider's token, as the framework's social login names it: access, refresh, expiry and scopes. It prints as
/// `[redacted]` and serializes in the clear, so seal it (`Encrypted<Token>`) before it is stored.
pub use laravel::auth::social::Token;

/// Someone a provider vouched for. Tie them to a user by `provider` and `subject`, never by email alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// The provider's name, as the install configures it, such as `google`.
    pub provider: String,
    /// Who they are at the provider, which never changes: OpenID Connect's `sub`, GitHub's user number.
    pub subject: String,
    /// Their email address, only when the provider verified it (or the install trusts the issuer's addresses).
    pub email: Option<String>,
    /// Their name, when the provider tells it.
    pub name: Option<String>,
    /// The name they go by there, such as a GitHub login or `preferred_username`: a hint for a handle, never a key.
    pub username: Option<String>,
    /// The address of their picture, when the provider tells it.
    pub picture: Option<String>,
}

impl Identity {
    /// An identity for tests and fakes.
    #[must_use]
    pub fn new(provider: impl Into<String>, subject: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            subject: subject.into(),
            email: None,
            name: None,
            username: None,
            picture: None,
        }
    }

    /// With a verified email address.
    #[must_use]
    pub fn email(mut self, email: impl Into<String>) -> Self {
        self.email = Some(email.into());
        self
    }

    /// With a name.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// With a picture's address.
    #[must_use]
    pub fn picture(mut self, picture: impl Into<String>) -> Self {
        self.picture = Some(picture.into());
        self
    }

    /// With a username.
    #[must_use]
    pub fn username(mut self, username: impl Into<String>) -> Self {
        self.username = Some(username.into());
        self
    }
}

/// Who came back from the provider, and the token it gave.
#[derive(Debug, Clone)]
pub struct Arrival {
    /// Who they are, checked.
    pub identity: Identity,
    /// The provider's token: GitHub's always; an OpenID Connect provider's access token, with its refresh token when
    /// it sent one. None when the provider's answer held no access token, or from a fake given no token.
    pub token: Option<Token>,
}

/// What a sign-in asks the provider for beyond who they are: scopes, and parameters of the authorization address such
/// as `access_type=offline` or `prompt=consent`. [`Ask::default`] asks for nothing more.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    scopes: Vec<String>,
    params: Vec<(String, String)>,
}

/// The parameters the sign-in sets itself, which an [`Ask`] may not name.
const RESERVED: [&str; 8] = [
    "client_id",
    "redirect_uri",
    "response_type",
    "scope",
    "state",
    "nonce",
    "code_challenge",
    "code_challenge_method",
];

impl Ask {
    /// Asks for `scopes` too, after the provider's own (`openid email profile` for OpenID Connect).
    #[must_use]
    pub fn scopes<S: Into<String>>(mut self, scopes: impl IntoIterator<Item = S>) -> Self {
        for scope in scopes.into_iter().map(Into::into) {
            if !self.scopes.contains(&scope) {
                self.scopes.push(scope);
            }
        }
        self
    }

    /// Adds the parameter `name` with `value` to the authorization address.
    ///
    /// # Panics
    ///
    /// For a parameter the sign-in sets itself: `client_id`, `redirect_uri`, `response_type`, `scope`, `state`,
    /// `nonce`, `code_challenge` or `code_challenge_method`.
    #[must_use]
    #[track_caller]
    pub fn param(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        let name = name.into();
        assert!(
            !RESERVED.contains(&name.as_str()),
            "the sign-in sets the `{name}` parameter itself"
        );
        self.params.push((name, value.into()));
        self
    }

    /// The scopes asked for, in order.
    #[must_use]
    pub fn asked_scopes(&self) -> &[String] {
        &self.scopes
    }

    /// The parameters asked for, in order.
    #[must_use]
    pub fn asked_params(&self) -> &[(String, String)] {
        &self.params
    }
}

/// Why a sign-in failed. Returned with `?`, each answers with its own status; the details go to the log, not the
/// visitor.
#[derive(Debug, thiserror::Error, laravel::errors::Status)]
pub enum Error {
    /// The install offers no provider by that name, or offers it without its client.
    #[error("Not Found")]
    #[status(404)]
    UnknownProvider(String),
    /// They cancelled at the provider.
    #[error("The sign-in was cancelled.")]
    #[status(403)]
    Denied,
    /// The callback belongs to no sign-in this session started: its state differs, it was used, or it has no code.
    #[error("The sign-in has expired. Please try again.")]
    #[status(403)]
    InvalidState,
    /// The ID token failed a check.
    #[error("The sign-in could not be verified.")]
    #[status(403)]
    Rejected(Rejection),
    /// The provider could not be reached, refused, or answered something unusable. What happened goes to the log;
    /// the visitor sees only that it failed.
    #[error("The provider could not finish the sign-in. Try again later.")]
    #[status(502)]
    Provider(String),
    /// The provider refused a refresh for good: the refresh token ran out, was used already, or was revoked; or the
    /// token holds none. Only a new sign-in brings a new one. A refresh that may pass fails as [`Error::Provider`].
    #[error("The provider's access has ended. Please sign in again.")]
    #[status(401)]
    RefreshRefused(String),
}

/// Which check an ID token failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// Not signed by one of the issuer's keys, or by an algorithm we do not take.
    Signature,
    /// Expired, or not valid yet.
    Expired,
    /// Issued by another issuer.
    Issuer,
    /// Issued to another client.
    Audience,
    /// Its nonce is not this sign-in's.
    Nonce,
    /// Not a token we can read, or without a subject.
    Malformed,
}

/// A provider the sign-in page offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Offered {
    /// Its name in addresses: `/auth/{name}/redirect`.
    pub name: String,
    /// What the page calls it.
    pub label: String,
}

/// The providers the install offers, in order: those configured with their client.
#[must_use]
pub fn providers() -> Vec<Offered> {
    let config = laravel::config();
    config
        .section::<SignInConfig>()
        .providers
        .iter()
        .filter(|provider| config.social.client(&provider.name).is_some())
        .map(|provider| Offered {
            name: provider.name.clone(),
            label: provider.label.clone(),
        })
        .collect()
}

/// Sends them to the provider, asking for what `ask` names beyond who they are. For an Inertia visit it answers `409`
/// with `X-Inertia-Location`, so the browser leaves with a full page load.
///
/// # Errors
///
/// [`Error::UnknownProvider`] for a name the install does not offer; [`Error::Provider`] when discovery fails.
pub async fn redirect(name: &str, ask: &Ask, session: &Session, request: &Request) -> Result<Redirect, Error> {
    let provider = offered(name)?;
    #[cfg(feature = "testing")]
    if let Some(fake) = fake::active().await {
        return Ok(leave_for(request, fake.redirect(name, ask)));
    }
    let url = match &provider.kind {
        Kind::GitHub => github::redirect_url(ask)?,
        Kind::OpenIdConnect { issuer, .. } => oidc::redirect(name, issuer, ask, session).await?,
    };

    Ok(leave_for(request, url))
}

/// Who came back from the provider, and its token, on the callback route. Each sign-in's callback works once.
///
/// # Errors
///
/// [`Error::Denied`] when they cancelled, [`Error::InvalidState`] for a callback this session did not start,
/// [`Error::Rejected`] when the ID token fails a check, [`Error::Provider`] when the provider fails.
pub async fn arrival(name: &str, session: &Session, request: &Request) -> Result<Arrival, Error> {
    let provider = offered(name)?;
    #[cfg(feature = "testing")]
    if let Some(fake) = fake::active().await {
        return fake.arrival(name);
    }
    match &provider.kind {
        Kind::GitHub => github::arrival(name).await,
        Kind::OpenIdConnect { issuer, trust_email } => {
            oidc::arrival(name, issuer, *trust_email, session, request).await
        }
    }
}

/// A new token for `token`, from the provider `name`, by its refresh token. Where the answer holds no new refresh
/// token, or no scopes, the old ones are kept. It keeps nothing itself: the caller stores what it gets back, and must,
/// since a provider such as GitHub ends the old refresh token as it hands out the new one. It waits 8 seconds at most.
///
/// # Errors
///
/// [`Error::RefreshRefused`] when the provider refused for good, or `token` holds no refresh token: only a new
/// sign-in helps. [`Error::Provider`] when it could not be reached, timed out or answered otherwise, which may pass.
/// [`Error::UnknownProvider`] for a name the install does not offer.
pub async fn refresh(name: &str, token: &Token) -> Result<Token, Error> {
    let provider = offered(name)?;
    let Some(refresh_token) = token.refresh.as_deref() else {
        return Err(Error::RefreshRefused(format!("{name}'s token holds no refresh token")));
    };
    #[cfg(feature = "testing")]
    if let Some(fake) = fake::active().await {
        return fake.refresh(name).map(|new| token::kept(token, new));
    }
    let asked = async {
        match &provider.kind {
            Kind::GitHub => github::refresh(name, refresh_token).await,
            Kind::OpenIdConnect { issuer, .. } => oidc::refresh(name, issuer, refresh_token).await,
        }
    };
    let new = tokio::time::timeout(token::REFRESH_WAIT, asked).await.map_err(|_| {
        tracing::warn!("sign-in: {name} did not answer a refresh in time");
        Error::Provider(format!("{name} did not answer a refresh in time"))
    })??;

    Ok(token::kept(token, new))
}

fn offered(name: &str) -> Result<ProviderConfig, Error> {
    let config = laravel::config();
    config
        .section::<SignInConfig>()
        .provider(name)
        .filter(|provider| config.social.client(&provider.name).is_some())
        .cloned()
        .ok_or_else(|| Error::UnknownProvider(name.to_owned()))
}

fn leave_for(request: &Request, url: String) -> Redirect {
    if request.header("x-inertia").is_some() {
        return Redirect::to(url.clone())
            .status(409)
            .with_header("x-inertia-location", url);
    }

    Redirect::to(url)
}

/// Reads the providers from the environment. It refuses to boot for a misshapen name or an OpenID Connect provider
/// without an https issuer, and warns for a provider without its client, which is then not offered.
#[derive(Debug, Default)]
pub struct SignInServiceProvider;

impl ServiceProvider for SignInServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    #[cfg(feature = "testing")]
    fn register(&self, app: &mut Registrar) {
        app.instance(fake::Fakes::default());
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let config = app.config();
        for provider in &config.section::<SignInConfig>().providers {
            let prefix = env_prefix(&provider.name);
            if !provider
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                return Err(laravel::Error::msg(format!(
                    "SIGNIN_PROVIDERS names `{}`: use lower case letters, digits and dashes.",
                    provider.name
                )));
            }
            if config.social.client(&provider.name).is_none() {
                tracing::warn!(
                    "SIGNIN_PROVIDERS names `{}`, offered once {prefix}_CLIENT_ID and {prefix}_CLIENT_SECRET are set",
                    provider.name
                );
            }
            if let Kind::OpenIdConnect { issuer, .. } = &provider.kind
                && url::Url::parse(issuer).map_or(true, |url| {
                    url.scheme() != "https" && !(url.scheme() == "http" && is_loopback(&url))
                })
            {
                return Err(laravel::Error::msg(format!(
                    "SIGNIN_PROVIDERS names `{}`: set {prefix}_ISSUER to its issuer's https address.",
                    provider.name
                )));
            }
        }

        Ok(())
    }
}

fn is_loopback(url: &url::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}
