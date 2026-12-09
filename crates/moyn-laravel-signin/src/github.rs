//! GitHub, which is OAuth and not OpenID Connect: the framework's social login runs it, and its profile becomes an
//! [`Identity`].

use laravel::auth::social::{self, Provider};
use laravel::http::IntoResponse;

use crate::{Error, Identity};

/// Where the framework sends them for GitHub, so the crate answers an Inertia visit as for every provider.
pub(crate) fn redirect_url() -> Result<String, Error> {
    let response = social::redirect(Provider::GITHUB)
        .map_err(|error| failed(error.to_string()))?
        .into_response();
    response
        .headers()
        .get("location")
        .and_then(|location| location.to_str().ok())
        .map(str::to_owned)
        .ok_or_else(|| failed("the framework gave no address for GitHub".to_owned()))
}

fn failed(message: String) -> Error {
    tracing::warn!("sign-in: github: {message}");
    Error::Provider(message)
}

pub(crate) async fn identity(name: &str) -> Result<Identity, Error> {
    let profile = social::user(Provider::GITHUB).await.map_err(|error| match error {
        social::Error::Denied => Error::Denied,
        social::Error::InvalidState => Error::InvalidState,
        social::Error::NotConfigured(_) | social::Error::UnknownProvider(_) => Error::UnknownProvider(name.to_owned()),
        social::Error::Provider(message) => failed(message),
    })?;
    let email = profile.verified_email().map(str::to_owned);
    let username = profile
        .nickname
        .clone()
        .or_else(|| profile.raw["login"].as_str().map(str::to_owned));

    Ok(Identity {
        provider: name.to_owned(),
        subject: profile.id,
        email,
        name: profile.name,
        username,
        picture: profile.avatar,
    })
}
