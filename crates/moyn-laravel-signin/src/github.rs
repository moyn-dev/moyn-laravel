//! GitHub, which is OAuth and not OpenID Connect: the framework's social login runs it, and its profile and token
//! become an [`Arrival`]. A refresh goes to GitHub's token endpoint, on github.com or the server `GITHUB_URL` names.

use laravel::auth::social::{self, Provider, Token};
use laravel::http::IntoResponse;

use crate::{Arrival, Ask, Error, Identity};

/// Where the framework sends them for GitHub, with what `ask` names, so the crate answers an Inertia visit as for
/// every provider.
pub(crate) fn redirect_url(ask: &Ask) -> Result<String, Error> {
    let response = social::provider(Provider::GITHUB)
        .scopes(ask.asked_scopes().iter().cloned())
        .with(ask.asked_params().iter().cloned())
        .redirect()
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

pub(crate) async fn arrival(name: &str) -> Result<Arrival, Error> {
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

    Ok(Arrival {
        identity: Identity {
            provider: name.to_owned(),
            subject: profile.id,
            email,
            name: profile.name,
            username,
            picture: profile.avatar,
        },
        token: Some(profile.token),
    })
}

/// A new token for GitHub's refresh token `refresh`: GitHub ends the old refresh token as it answers.
pub(crate) async fn refresh(name: &str, refresh: &str) -> Result<Token, Error> {
    let config = laravel::config();
    let credentials = config
        .social
        .client(name)
        .cloned()
        .ok_or_else(|| Error::UnknownProvider(name.to_owned()))?;
    let url = format!(
        "{}/login/oauth/access_token",
        config.social.github_url.trim_end_matches('/')
    );

    crate::token::refresh(name, &url, &credentials, refresh).await
}
