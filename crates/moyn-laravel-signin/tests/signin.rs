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
use moyn_laravel_signin::{Ask, Error, Identity, SignInServiceProvider, Token};
use serde_json::{Value, json};

const ISSUER: &str = "https://idp.example.test";
const CLIENT_ID: &str = "app-client";

fn configure() -> ApplicationBuilder {
    configure_with("idp,tailnet,google")
}

fn configure_with(providers: &'static str) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "https://app.example.test"),
            ("SESSION_DRIVER", "memory"),
            ("SIGNIN_PROVIDERS", providers),
            ("GITHUB_CLIENT_ID", "gh-client"),
            ("GITHUB_CLIENT_SECRET", "not-a-secret"),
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
                            moyn_laravel_signin::redirect(&provider, &Ask::default(), &session, &request).await?,
                        )
                    },
                );
                route.get(
                    "/auth/{provider}/ask",
                    async |Params(provider): Params<String>, session: Session, request: Request| {
                        let ask = Ask::default()
                            .scopes(["drive.file", "openid"])
                            .param("access_type", "offline");
                        laravel::Result::<Redirect>::Ok(
                            moyn_laravel_signin::redirect(&provider, &ask, &session, &request).await?,
                        )
                    },
                );
                route.get(
                    "/auth/{provider}/callback",
                    async |Params(provider): Params<String>, session: Session, request: Request| {
                        Json(
                            match moyn_laravel_signin::arrival(&provider, &session, &request).await {
                                Ok(arrival) => json!({ "identity": arrival.identity, "token": arrival.token }),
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

fn on_github() -> Application {
    configure_with("github,idp").create()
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
        .with(&format!("{issuer}/token"), move |request: &client::Request| {
            if request.data()["grant_type"] == "refresh_token" {
                return match request.data()["refresh_token"].as_str() {
                    Some("a-refresh-token") => client::response().status(200).json(json!({
                        "access_token": "a-new-access-token", "token_type": "Bearer", "expires_in": 3600,
                    })),
                    Some("a-down-token") => client::response().status(503).json(json!({})),
                    _ => client::response().status(400).json(json!({ "error": "invalid_grant" })),
                };
            }
            let token = minted.lock().expect("the minted token").clone();
            client::response().status(200).json(json!({
                "access_token": "an-access-token", "token_type": "Bearer", "id_token": token,
                "refresh_token": "a-refresh-token", "expires_in": 3600, "scope": "openid email profile",
            }))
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

#[laravel::test(app = create)]
async fn an_openid_connect_callback_carries_the_access_and_refresh_tokens(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let answer = sign_in(&app, "idp", &minted, None, |nonce| key.sign("k1", &claims(nonce))).await;

    assert_eq!(answer["token"]["access"], "an-access-token");
    assert_eq!(answer["token"]["refresh"], "a-refresh-token");
    assert_eq!(answer["token"]["scopes"], json!(["openid", "email", "profile"]));
    assert!(answer["token"]["expires_at"].is_string(), "{answer}");
}

#[laravel::test(app = create)]
async fn a_redirect_asks_for_the_scopes_and_parameters_named(app: Application) {
    let key = Key::new("k1");
    let minted = Minted::default();
    let _http = fake_issuer(ISSUER, &key, &minted);

    let redirect = app.get("/auth/idp/ask").await;
    let query = query_of(redirect.header("location").expect("a location"));

    assert_eq!(param(&query, "scope"), "openid email profile drive.file");
    assert_eq!(param(&query, "access_type"), "offline");
}

#[test]
#[should_panic(expected = "sets the `nonce` parameter itself")]
fn an_ask_may_not_name_a_parameter_the_sign_in_sets() {
    let _ = Ask::default().param("nonce", "mine");
}

#[laravel::test(app = on_github)]
async fn a_github_callback_carries_its_token(app: Application) {
    let _social = laravel::auth::social::fake().with(
        laravel::auth::social::Provider::GITHUB,
        laravel::auth::social::User::fake("4711").name("Ada"),
    );

    let answer: Value = app.get("/auth/github/callback").await.json();

    assert_eq!(answer["identity"]["subject"], "4711");
    assert_eq!(answer["token"]["access"], "fake-token");
}

#[laravel::test(app = on_github)]
async fn github_asks_for_the_parameters_named(app: Application) {
    let redirect = app.get("/auth/github/ask").await;
    let location = redirect.header("location").expect("a location").to_owned();
    let query = query_of(&location);

    assert!(
        location.starts_with("https://github.com/login/oauth/authorize?"),
        "{location}"
    );
    assert_eq!(param(&query, "access_type"), "offline");
    assert!(param(&query, "scope").contains("drive.file"), "{location}");
}

fn held(refresh: Option<&str>) -> Token {
    Token {
        access: "an-old-access-token".to_owned(),
        refresh: refresh.map(str::to_owned),
        expires_at: None,
        scopes: vec!["openid".to_owned(), "email".to_owned()],
    }
}

#[laravel::test(app = create)]
async fn a_refresh_keeps_the_refresh_token_and_scopes_the_answer_left_out(_app: Application) {
    let key = Key::new("k1");
    let _http = fake_issuer(ISSUER, &key, &Minted::default());

    let new = moyn_laravel_signin::refresh("idp", &held(Some("a-refresh-token")))
        .await
        .expect("a refresh");

    assert_eq!(new.access, "a-new-access-token");
    assert_eq!(new.refresh.as_deref(), Some("a-refresh-token"));
    assert_eq!(new.scopes, ["openid", "email"]);
    assert!(new.expires_at.is_some());
}

#[laravel::test(app = create)]
async fn a_refresh_refused_for_good_is_told_apart_from_one_that_may_pass(_app: Application) {
    let key = Key::new("k1");
    let _http = fake_issuer(ISSUER, &key, &Minted::default());

    let refused = moyn_laravel_signin::refresh("idp", &held(Some("a-used-token"))).await;
    assert!(matches!(refused, Err(Error::RefreshRefused(_))), "{refused:?}");

    let down = moyn_laravel_signin::refresh("idp", &held(Some("a-down-token"))).await;
    assert!(matches!(down, Err(Error::Provider(_))), "{down:?}");

    let none = moyn_laravel_signin::refresh("idp", &held(None)).await;
    assert!(matches!(none, Err(Error::RefreshRefused(_))), "{none:?}");
}

#[laravel::test(app = on_github)]
async fn github_refreshes_at_its_token_endpoint_and_its_refusal_is_for_good(_app: Application) {
    let http = client::fake()
        .prevent_stray_requests()
        .with("https://github.com/login/oauth/access_token", |request: &client::Request| {
            if request.data()["refresh_token"] == "ghr_good" {
                json!({
                    "access_token": "ghu_new", "expires_in": 28800, "refresh_token": "ghr_next",
                    "refresh_token_expires_in": 15_897_600, "scope": "", "token_type": "bearer",
                })
            } else {
                // GitHub answers a dead refresh token with 200 and an error.
                json!({ "error": "bad_refresh_token", "error_description": "The refresh token passed is incorrect or expired." })
            }
        });

    let new = moyn_laravel_signin::refresh("github", &held(Some("ghr_good")))
        .await
        .expect("a refresh");
    assert_eq!(new.access, "ghu_new");
    assert_eq!(new.refresh.as_deref(), Some("ghr_next"));
    http.assert_sent(|request| {
        request.data()["grant_type"] == "refresh_token"
            && request.data()["client_id"] == "gh-client"
            && request.data()["client_secret"] == "not-a-secret"
    });

    let refused = moyn_laravel_signin::refresh("github", &held(Some("ghr_used"))).await;
    assert!(matches!(refused, Err(Error::RefreshRefused(_))), "{refused:?}");
}

#[laravel::test(app = create)]
async fn the_fake_gives_a_token_and_answers_refreshes(app: Application) {
    let fake = moyn_laravel_signin::fake()
        .await
        .with("idp", Identity::new("idp", "user-7"))
        .token("idp", held(Some("r1")))
        .refreshes(
            "idp",
            Token {
                access: "fresh".to_owned(),
                refresh: None,
                expires_at: None,
                scopes: Vec::new(),
            },
        );

    let answer: Value = app.get("/auth/idp/callback").await.json();
    assert_eq!(answer["token"]["access"], "an-old-access-token");
    let redirect = app.get("/auth/idp/ask").await;
    redirect.assert_redirect_to("https://signin.fake/idp/authorize?scope=drive.file+openid&access_type=offline");

    let new = moyn_laravel_signin::refresh("idp", &held(Some("r1")))
        .await
        .expect("a refresh");
    assert_eq!((new.access.as_str(), new.refresh.as_deref()), ("fresh", Some("r1")));
    assert_eq!(fake.refreshes_asked("idp"), 1);

    let fake = fake.refuses_refresh("idp");
    let refused = moyn_laravel_signin::refresh("idp", &held(Some("r1"))).await;
    assert!(matches!(refused, Err(Error::RefreshRefused(_))), "{refused:?}");
    assert_eq!(fake.refreshes_asked("idp"), 2);
}
