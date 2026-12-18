//! A provider's token answer read as the framework's [`Token`], and a refresh at a token endpoint, the same for every
//! provider.

use std::time::Duration;

use laravel::auth::social::Token;
use laravel::config::social::Credentials;
use laravel::http::client;
use serde_json::Value;

use crate::Error;

/// How long a refresh may wait for the provider, discovery and token call together. A caller may hold a lock while it
/// waits, so it gives up early and says the provider failed, which may pass: a timeout is never a refusal.
pub(crate) const REFRESH_WAIT: Duration = Duration::from_secs(8);

/// The answers that say a refresh token is dead for good: OAuth's `invalid_grant`, and GitHub's own words for a
/// refresh token that ran out, was used, or was revoked. Not `unauthorized_client`: that is the client's setup, which
/// a new sign-in does not mend.
const DEAD: [&str; 2] = ["invalid_grant", "bad_refresh_token"];

/// The token in a token endpoint's answer; none without an access token. An empty refresh token is none.
pub(crate) fn read(body: &Value) -> Option<Token> {
    let access = body
        .get("access_token")?
        .as_str()
        .filter(|access| !access.is_empty())?
        .to_owned();
    let expires_at = body.get("expires_in").and_then(seconds).and_then(|seconds| {
        laravel::now()
            .timestamp()
            .checked_add(laravel::time::SignedDuration::from_secs(seconds))
            .ok()
    });

    Some(Token {
        access,
        refresh: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|refresh| !refresh.is_empty())
            .map(str::to_owned),
        expires_at,
        scopes: body
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split([' ', ','])
            .filter(|scope| !scope.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// `expires_in` as a number or, as some providers send it, a string of digits.
fn seconds(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

/// Trades `refresh` for a new token at `url`, as the client `credentials`.
pub(crate) async fn refresh(name: &str, url: &str, credentials: &Credentials, refresh: &str) -> Result<Token, Error> {
    let response = client::post(url)
        .header("accept", "application/json")
        .timeout(REFRESH_WAIT)
        .form([
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", &credentials.client_id),
            ("client_secret", &credentials.client_secret),
        ])
        .await
        .map_err(|error| failed(format!("couldn't reach {name}'s token endpoint to refresh: {error}")))?;
    let status = response.status().as_u16();
    let body: Value = response.json().unwrap_or_default();
    // GitHub answers a refused refresh with 200 and an `error`; others with 400 or 401.
    if let Some(error) = body.get("error").and_then(Value::as_str) {
        if DEAD.contains(&error) {
            tracing::info!("sign-in: {name} refused a refresh for good: `{error}`");
            return Err(Error::RefreshRefused(format!("{name} answered `{error}`")));
        }
        return Err(failed(format!(
            "{name} refused a refresh with HTTP {status} and `{error}`"
        )));
    }
    if !(200..300).contains(&status) {
        return Err(failed(format!("{name} answered a refresh with HTTP {status}")));
    }

    read(&body).ok_or_else(|| failed(format!("{name}'s refresh answer holds no access token")))
}

/// The token a refresh gave, with what the old one had where the answer left it out: a provider may send no new
/// refresh token (Google never does), and no scopes when they did not change.
pub(crate) fn kept(old: &Token, mut new: Token) -> Token {
    if new.refresh.is_none() {
        new.refresh.clone_from(&old.refresh);
    }
    if new.scopes.is_empty() {
        new.scopes.clone_from(&old.scopes);
    }

    new
}

fn failed(message: String) -> Error {
    tracing::warn!("sign-in: {message}");
    Error::Provider(message)
}
