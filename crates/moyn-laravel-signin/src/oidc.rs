//! OpenID Connect: discovery at the issuer, the authorization code flow with PKCE, state and nonce, and the ID token
//! checked against the issuer's keys.
//!
//! The framework's social login does state, PKCE and the code exchange, but it hands a driver the ID token's claims
//! without the token itself, so its signature can't be checked, and it has no nonce or discovery. So this flow is
//! our own, on the framework's session, URLs and HTTP client.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use laravel::config::social::Credentials;
use laravel::http::{Request, client};
use laravel::session::Session;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use laravel::auth::social::Token;

use crate::{Arrival, Ask, Error, Identity, Rejection};

/// The algorithms an ID token may be signed with: the issuer's public keys only, never a shared secret or `none`.
const ALGORITHMS: [Algorithm; 8] = [
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
];

/// How far apart our clock and the issuer's may be, in seconds.
const LEEWAY: u64 = 60;

/// What discovery tells of an issuer.
#[derive(Debug, Deserialize)]
struct Metadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
}

/// A sign-in waiting for its callback, in the session.
#[derive(Serialize, Deserialize)]
struct Pending {
    state: String,
    nonce: String,
    verifier: String,
    callback_url: String,
}

/// The claims we read from an ID token; `iss`, `aud` and `exp` are checked by the decoder.
#[derive(Deserialize)]
struct Claims {
    sub: String,
    nonce: Option<String>,
    azp: Option<String>,
    email: Option<String>,
    email_verified: Option<Value>,
    name: Option<String>,
    preferred_username: Option<String>,
    picture: Option<String>,
}

pub(crate) async fn redirect(name: &str, issuer: &str, ask: &Ask, session: &Session) -> Result<String, Error> {
    let credentials = credentials(name)?;
    let metadata = discover(issuer).await?;
    let pending = Pending {
        state: laravel::str::random(40),
        nonce: laravel::str::random(40),
        verifier: laravel::str::random(64),
        callback_url: callback_url(name, &credentials),
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pending.verifier.as_bytes()));
    let mut url = url::Url::parse(&metadata.authorization_endpoint)
        .map_err(|error| Error::Provider(format!("{name}'s authorization endpoint is invalid: {error}")))?;
    let mut scopes = vec!["openid", "email", "profile"];
    for scope in ask.asked_scopes() {
        if !scopes.contains(&scope.as_str()) {
            scopes.push(scope);
        }
    }
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("client_id", &credentials.client_id)
            .append_pair("redirect_uri", &pending.callback_url)
            .append_pair("response_type", "code")
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &pending.state)
            .append_pair("nonce", &pending.nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        for (key, value) in ask.asked_params() {
            query.append_pair(key, value);
        }
    }
    session.put(&session_key(name), &pending);

    Ok(url.into())
}

pub(crate) async fn arrival(
    name: &str,
    issuer: &str,
    trust_email: bool,
    session: &Session,
    request: &Request,
) -> Result<Arrival, Error> {
    let credentials = credentials(name)?;
    let query: Vec<(String, String)> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .into_owned()
            .collect();
    let param = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());

    // The state first: a callback this session did not start neither ends the one in flight nor says anything.
    let started = session.get::<Pending>(&session_key(name)).is_some_and(|pending| {
        param("state").is_some_and(|state| bool::from(state.as_bytes().ct_eq(pending.state.as_bytes())))
    });
    if !started {
        return Err(Error::InvalidState);
    }
    let pending: Pending = session.pull(&session_key(name)).ok_or(Error::InvalidState)?;
    if let Some(error) = param("error") {
        if error == "access_denied" {
            return Err(Error::Denied);
        }
        return Err(provider_error(format!("{name} returned `{error}` to the callback")));
    }
    let code = param("code").ok_or(Error::InvalidState)?;

    let metadata = discover(issuer).await?;
    let answer = exchange(name, &metadata, &credentials, &pending, code).await?;
    let id_token = answer
        .get("id_token")
        .and_then(Value::as_str)
        .ok_or_else(|| provider_error(format!("{name}'s token response has no ID token")))?;
    let keys = keys(name, &metadata).await?;
    let claims = verify(
        name,
        id_token,
        &keys,
        &metadata.issuer,
        &credentials.client_id,
        &pending.nonce,
    )?;

    let verified = trust_email
        || match &claims.email_verified {
            Some(Value::Bool(verified)) => *verified,
            Some(Value::String(verified)) => verified == "true",
            _ => false,
        };

    Ok(Arrival {
        identity: Identity {
            provider: name.to_owned(),
            subject: claims.sub,
            email: claims.email.filter(|_| verified),
            name: claims.name,
            username: claims.preferred_username,
            picture: claims.picture,
        },
        token: crate::token::read(&answer),
    })
}

/// A new token for `refresh`, at the token endpoint discovery names.
pub(crate) async fn refresh(name: &str, issuer: &str, refresh: &str) -> Result<Token, Error> {
    let credentials = credentials(name)?;
    let metadata = discover(issuer).await?;

    crate::token::refresh(name, &metadata.token_endpoint, &credentials, refresh).await
}

fn credentials(name: &str) -> Result<Credentials, Error> {
    laravel::config()
        .social
        .client(name)
        .cloned()
        .ok_or_else(|| Error::UnknownProvider(name.to_owned()))
}

fn callback_url(name: &str, credentials: &Credentials) -> String {
    match &credentials.redirect {
        Some(redirect) => laravel::url::to(redirect),
        None => laravel::url::to(&format!("/auth/{name}/callback")),
    }
}

fn session_key(name: &str) -> String {
    format!("signin.{name}")
}

async fn discover(issuer: &str) -> Result<Metadata, Error> {
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let metadata: Metadata = get_json(&url).await?;
    if metadata.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(provider_error(format!(
            "discovery at {url} names the issuer `{}`, not `{issuer}`",
            metadata.issuer
        )));
    }

    Ok(metadata)
}

async fn keys(name: &str, metadata: &Metadata) -> Result<JwkSet, Error> {
    get_json(&metadata.jwks_uri)
        .await
        .map_err(|error| provider_error(format!("{name}'s keys: {error}")))
}

async fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, Error> {
    let response = client::get(url)
        .header("accept", "application/json")
        .await
        .map_err(|error| provider_error(format!("couldn't reach {url}: {error}")))?;
    if !response.successful() {
        return Err(provider_error(format!("{url} answered {}", response.status())));
    }

    response
        .json()
        .map_err(|error| provider_error(format!("{url} answered something unreadable: {error}")))
}

async fn exchange(
    name: &str,
    metadata: &Metadata,
    credentials: &Credentials,
    pending: &Pending,
    code: &str,
) -> Result<Value, Error> {
    let response = client::post(&metadata.token_endpoint)
        .header("accept", "application/json")
        .form([
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &pending.callback_url),
            ("client_id", &credentials.client_id),
            ("client_secret", &credentials.client_secret),
            ("code_verifier", &pending.verifier),
        ])
        .await
        .map_err(|error| provider_error(format!("couldn't reach {name}'s token endpoint: {error}")))?;
    let body: Value = response.json().unwrap_or_default();
    if !response.successful() || body.get("error").is_some() {
        return Err(provider_error(format!(
            "{name} refused the token exchange with HTTP {}: {}",
            response.status(),
            body.get("error").and_then(Value::as_str).unwrap_or("no error named")
        )));
    }

    Ok(body)
}

fn verify(name: &str, token: &str, keys: &JwkSet, issuer: &str, client_id: &str, nonce: &str) -> Result<Claims, Error> {
    let reject = |rejection: Rejection, why: String| {
        tracing::warn!("{name}'s ID token rejected: {why}");
        Error::Rejected(rejection)
    };
    let header = jsonwebtoken::decode_header(token).map_err(|error| reject(Rejection::Malformed, error.to_string()))?;
    if !ALGORITHMS.contains(&header.alg) {
        return Err(reject(Rejection::Signature, format!("signed with {:?}", header.alg)));
    }
    let jwk = match &header.kid {
        Some(kid) => keys.find(kid),
        None if keys.keys.len() == 1 => keys.keys.first(),
        None => None,
    }
    .ok_or_else(|| {
        reject(
            Rejection::Signature,
            format!("no key of the issuer's has the id {:?}", header.kid),
        )
    })?;
    if jwk
        .common
        .key_algorithm
        .is_some_and(|algorithm| algorithm.to_string() != format!("{:?}", header.alg))
    {
        return Err(reject(
            Rejection::Signature,
            "the key is for another algorithm".to_owned(),
        ));
    }
    let key = DecodingKey::from_jwk(jwk).map_err(|error| reject(Rejection::Signature, error.to_string()))?;

    let mut validation = Validation::new(header.alg);
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    validation.leeway = LEEWAY;
    validation.validate_nbf = true;
    let claims = jsonwebtoken::decode::<Claims>(token, &key, &validation)
        .map_err(|error| {
            let rejection = match error.kind() {
                ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature => Rejection::Expired,
                ErrorKind::InvalidIssuer => Rejection::Issuer,
                ErrorKind::InvalidAudience => Rejection::Audience,
                ErrorKind::InvalidSignature
                | ErrorKind::InvalidAlgorithm
                | ErrorKind::InvalidRsaKey(_)
                | ErrorKind::InvalidEcdsaKey
                | ErrorKind::InvalidKeyFormat => Rejection::Signature,
                _ => Rejection::Malformed,
            };
            reject(rejection, error.to_string())
        })?
        .claims;

    if !claims
        .nonce
        .as_deref()
        .is_some_and(|sent| bool::from(sent.as_bytes().ct_eq(nonce.as_bytes())))
    {
        return Err(reject(Rejection::Nonce, "its nonce is not this sign-in's".to_owned()));
    }
    if claims.azp.as_deref().is_some_and(|azp| azp != client_id) {
        return Err(reject(Rejection::Audience, "authorized for another party".to_owned()));
    }
    if claims.sub.is_empty() {
        return Err(reject(Rejection::Malformed, "no subject".to_owned()));
    }

    Ok(claims)
}

fn provider_error(message: String) -> Error {
    tracing::warn!("sign-in: {message}");
    Error::Provider(message)
}
