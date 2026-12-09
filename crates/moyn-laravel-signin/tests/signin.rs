//! Sign-in against a fake issuer: discovery, keys and the token endpoint answered by the framework's HTTP fake, its
//! ID tokens signed with keys each test makes.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize, PublicKeyComponents};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::foundation::ApplicationBuilder;
use laravel::http::client;
use laravel::session::Session;
use laravel::testing::prelude::*;
use moyn_laravel_signin::{Identity, SignInServiceProvider};
use serde_json::{Value, json};

const ISSUER: &str = "https://idp.example.test";
const CLIENT_ID: &str = "app-client";

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example.test"),
            ("SESSION_DRIVER", "memory"),
            ("SIGNIN_PROVIDERS", "idp,tailnet,google"),
            ("IDP_ISSUER", ISSUER),
            ("IDP_LABEL", "Example"),
            ("IDP_CLIENT_ID", CLIENT_ID),
            ("IDP_CLIENT_SECRET", "not-a-secret"),
            ("TAILNET_ISSUER", "https://idp.tailnet.example.test"),
            ("TAILNET_TRUST_EMAIL", "true"),
            ("TAILNET_CLIENT_ID", CLIENT_ID),
            ("TAILNET_CLIENT_SECRET", "not-a-secret"),
        ])
        .with_providers(|providers| {
            providers.add(SignInServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get(
                    "/auth/{provider}/redirect",
                    async |Params(provider): Params<String>, session: Session, request: Request| {
                        laravel::Result::<Redirect>::Ok(
                            moyn_laravel_signin::redirect(&provider, &session, &request).await?,
                        )
                    },
                );
                route.get(
                    "/auth/{provider}/callback",
                    async |Params(provider): Params<String>, session: Session, request: Request| {
                        Json(
                            match moyn_laravel_signin::identity(&provider, &session, &request).await {
                                Ok(identity) => json!({ "identity": identity }),
                                Err(error) => json!({ "error": format!("{error:?}") }),
                            },
                        )
                    },
                );
                route.get("/providers", async || Json(json!(moyn_laravel_signin::providers())));
            });
        })
}

fn create() -> Application {
    configure().create()
}

/// An issuer's signing key, as its keys endpoint shows it.
struct Key {
    id: &'static str,
    pair: KeyPair,
}

impl Key {
    fn new(id: &'static str) -> Self {
        Self {
            id,
            pair: KeyPair::generate(KeySize::Rsa2048).expect("an RSA key"),
        }
    }

    fn jwk(&self) -> Value {
        let public = PublicKeyComponents::<Vec<u8>>::from(self.pair.public_key());
        json!({
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": self.id,
            "n": URL_SAFE_NO_PAD.encode(&public.n),
            "e": URL_SAFE_NO_PAD.encode(&public.e),
        })
    }

    /// The claims signed as a JWT that names this key, or `kid` when given.
    fn sign(&self, kid: &str, claims: &Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "RS256", "typ": "JWT", "kid": kid }).to_string());
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let message = format!("{header}.{payload}");
        let mut signature = vec![0; self.pair.public_modulus_len()];
        self.pair
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signature,
            )
            .expect("a signature");

        format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}

fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after 1970")
            .as_secs(),
    )
    .expect("a time")
}

/// What the fake issuer's token endpoint hands out, set by the test once it knows the sign-in's nonce.
type Minted = Arc<Mutex<Option<String>>>;

/// Answers discovery, the keys and the token endpoint as `issuer` would, with the key `key` published.
fn fake_issuer(issuer: &'static str, key: &Key, minted: &Minted) -> client::HttpFake {
    let minted = Arc::clone(minted);
    client::fake()
        .prevent_stray_requests()
        .with(
            &format!("{issuer}/.well-known/openid-configuration"),
            json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "jwks_uri": format!("{issuer}/keys"),
            }),
        )
        .with(&format!("{issuer}/keys"), json!({ "keys": [key.jwk()] }))
        .with(&format!("{issuer}/token"), move |_: &client::Request| {
            let token = minted.lock().expect("the minted token").clone();
            json!({ "access_token": "an-access-token", "token_type": "Bearer", "id_token": token })
        })
}

fn claims(nonce: &str) -> Value {
    json!({
        "iss": ISSUER,
        "aud": CLIENT_ID,
        "sub": "user-42",
        "iat": now(),
        "exp": now() + 300,
        "nonce": nonce,
        "email": "ada@example.test",
        "email_verified": true,
        "name": "Ada Lovelace",
        "preferred_username": "ada",
        "picture": "https://idp.example.test/ada.png",
    })
}

/// The redirect's query parameters.
fn query_of(location: &str) -> Vec<(String, String)> {
    url::Url::parse(location)
        .expect("an address")
        .query_pairs()
        .into_owned()
        .collect()
}

fn param<'a>(query: &'a [(String, String)], name: &str) -> &'a str {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or_else(|| panic!("no `{name}` in the redirect"))
}

/// Starts a sign-in with `provider`, lets `mint` make the ID token from the sign-in's nonce, and comes back to the
/// callback with `state` (the sign-in's own when `None`). Answers what the callback answered.
async fn sign_in(
    app: &Application,
    provider: &str,
    minted: &Minted,
    state: Option<&str>,
    mint: impl FnOnce(&str) -> String,
) -> Value {
    let redirect = app.get(format!("/auth/{provider}/redirect")).await;
    redirect.assert_redirect();
    let location = redirect.header("location").expect("a location").to_owned();
    let query = query_of(&location);
    *minted.lock().expect("the minted token") = Some(mint(param(&query, "nonce")));
    let state = state.unwrap_or_else(|| param(&query, "state"));

    let callback = app
        .get(format!("/auth/{provider}/callback?code=a-code&state={state}"))
        .with_cookies_from(&redirect)
        .await;
    callback.assert_ok();
    callback.json()
}

#[laravel::test(app = create)]
async fn a_good_sign_in_hands_over_the_identity(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let http = fake_issuer(ISSUER, &key, &minted);

    let redirect = app.get("/auth/idp/redirect").await;
    let location = redirect.header("location").expect("a location").to_owned();
    assert!(location.starts_with(&format!("{ISSUER}/authorize?")), "{location}");
    let query = query_of(&location);
    assert_eq!(param(&query, "client_id"), CLIENT_ID);
    assert_eq!(
        param(&query, "redirect_uri"),
        "https://app.example.test/auth/idp/callback"
    );
    assert_eq!(param(&query, "response_type"), "code");
    assert_eq!(param(&query, "scope"), "openid email profile");
    assert_eq!(param(&query, "code_challenge_method"), "S256");
    assert!(!param(&query, "code_challenge").is_empty());
    *minted.lock().expect("the minted token") = Some(key.sign("k1", &claims(param(&query, "nonce"))));

    let answer: Value = app
        .get(format!(
            "/auth/idp/callback?code=a-code&state={}",
            param(&query, "state")
        ))
        .with_cookies_from(&redirect)
        .await
        .json();

    assert_eq!(
        answer["identity"],
        json!(
            Identity::new("idp", "user-42")
                .email("ada@example.test")
                .name("Ada Lovelace")
                .username("ada")
                .picture("https://idp.example.test/ada.png")
        )
    );
    http.assert_sent(|request| {
        request.url() == format!("{ISSUER}/token")
            && request.data()["code"] == "a-code"
            && request.data()["client_id"] == CLIENT_ID
            && request.data()["code_verifier"]
                .as_str()
                .is_some_and(|verifier| verifier.len() == 64)
    });
}

#[laravel::test(app = create)]
async fn a_callback_works_once(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);
    let redirect = app.get("/auth/idp/redirect").await;
    let query = query_of(redirect.header("location").expect("a location"));
    *minted.lock().expect("the minted token") = Some(key.sign("k1", &claims(param(&query, "nonce"))));
    let callback = format!("/auth/idp/callback?code=a-code&state={}", param(&query, "state"));

    let first = app.get(&callback).with_cookies_from(&redirect).await;
    assert!(first.json()["identity"].is_object());
    let again: Value = app.get(&callback).with_cookies_from(&first).await.json();

    assert_eq!(again["error"], "InvalidState");
}

#[laravel::test(app = create)]
async fn a_wrong_state_is_refused(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let answer = sign_in(&app, "idp", &minted, Some("another-state"), |nonce| {
        key.sign("k1", &claims(nonce))
    })
    .await;

    assert_eq!(answer["error"], "InvalidState");
}

#[laravel::test(app = create)]
async fn a_wrong_nonce_is_refused(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let answer = sign_in(&app, "idp", &minted, None, |_| key.sign("k1", &claims("another-nonce"))).await;

    assert_eq!(answer["error"], "Rejected(Nonce)");
}

#[laravel::test(app = create)]
async fn a_token_signed_by_another_key_is_refused(app: Application) {
    let key = Key::new("k1");
    let other = Key::new("k2");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let unpublished = sign_in(&app, "idp", &minted, None, |nonce| other.sign("k2", &claims(nonce))).await;
    let posing = sign_in(&app, "idp", &minted, None, |nonce| other.sign("k1", &claims(nonce))).await;

    assert_eq!(unpublished["error"], "Rejected(Signature)");
    assert_eq!(posing["error"], "Rejected(Signature)");
}

#[laravel::test(app = create)]
async fn an_expired_token_is_refused(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let answer = sign_in(&app, "idp", &minted, None, |nonce| {
        let mut claims = claims(nonce);
        claims["iat"] = json!(now() - 3600);
        claims["exp"] = json!(now() - 600);
        key.sign("k1", &claims)
    })
    .await;

    assert_eq!(answer["error"], "Rejected(Expired)");
}

#[laravel::test(app = create)]
async fn a_token_for_another_client_or_from_another_issuer_is_refused(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let audience = sign_in(&app, "idp", &minted, None, |nonce| {
        let mut claims = claims(nonce);
        claims["aud"] = json!("another-client");
        key.sign("k1", &claims)
    })
    .await;
    let issuer = sign_in(&app, "idp", &minted, None, |nonce| {
        let mut claims = claims(nonce);
        claims["iss"] = json!("https://elsewhere.example.test");
        key.sign("k1", &claims)
    })
    .await;

    assert_eq!(audience["error"], "Rejected(Audience)");
    assert_eq!(issuer["error"], "Rejected(Issuer)");
}

#[laravel::test(app = create)]
async fn an_unverified_email_is_not_handed_over(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let answer = sign_in(&app, "idp", &minted, None, |nonce| {
        let mut claims = claims(nonce);
        claims["email_verified"] = json!(false);
        key.sign("k1", &claims)
    })
    .await;

    assert_eq!(answer["identity"]["subject"], "user-42");
    assert_eq!(answer["identity"]["email"], Value::Null);
}

#[laravel::test(app = create)]
async fn an_issuer_the_install_trusts_vouches_for_its_addresses(app: Application) {
    const TAILNET: &str = "https://idp.tailnet.example.test";
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(TAILNET, &key, &minted);

    let answer = sign_in(&app, "tailnet", &minted, None, |nonce| {
        let mut claims = claims(nonce);
        claims["iss"] = json!(TAILNET);
        claims.as_object_mut().expect("claims").remove("email_verified");
        key.sign("k1", &claims)
    })
    .await;

    assert_eq!(answer["identity"]["provider"], "tailnet");
    assert_eq!(answer["identity"]["email"], "ada@example.test");
}

#[laravel::test(app = create)]
async fn a_cancelled_sign_in_says_so(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);
    let redirect = app.get("/auth/idp/redirect").await;
    let query = query_of(redirect.header("location").expect("a location"));

    let answer: Value = app
        .get(format!(
            "/auth/idp/callback?error=access_denied&state={}",
            param(&query, "state")
        ))
        .with_cookies_from(&redirect)
        .await
        .json();

    assert_eq!(answer["error"], "Denied");
}

#[laravel::test(app = create)]
async fn a_forged_callback_says_nothing_and_leaves_the_sign_in_in_flight(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);
    let redirect = app.get("/auth/idp/redirect").await;
    let query = query_of(redirect.header("location").expect("a location"));
    *minted.lock().expect("the minted token") = Some(key.sign("k1", &claims(param(&query, "nonce"))));

    let forged = app
        .get("/auth/idp/callback?error=something_said&state=forged")
        .with_cookies_from(&redirect)
        .await;
    assert_eq!(forged.json()["error"], "InvalidState");
    let answer: Value = app
        .get(format!(
            "/auth/idp/callback?code=a-code&state={}",
            param(&query, "state")
        ))
        .with_cookies_from(&forged)
        .await
        .json();

    assert!(answer["identity"].is_object(), "{answer}");
}

#[laravel::test(app = create)]
async fn only_providers_with_their_client_are_offered(app: Application) {
    let offered: Value = app.get("/providers").await.json();

    assert_eq!(
        offered,
        json!([{ "name": "idp", "label": "Example" }, { "name": "tailnet", "label": "tailnet" }])
    );
    app.get("/auth/google/redirect").await.assert_not_found();
    app.get("/auth/nobody/redirect").await.assert_not_found();
}

#[laravel::test(app = create)]
async fn the_fake_answers_for_a_provider(app: Application) {
    let _signin = moyn_laravel_signin::fake()
        .await
        .with("idp", Identity::new("ignored", "user-7").email("lin@example.test"));

    let redirect = app.get("/auth/idp/redirect").await;
    redirect.assert_redirect_to("https://signin.fake/idp/authorize");
    let answer: Value = app.get("/auth/idp/callback").await.json();

    assert_eq!(
        answer["identity"],
        json!(Identity::new("idp", "user-7").email("lin@example.test"))
    );
}
