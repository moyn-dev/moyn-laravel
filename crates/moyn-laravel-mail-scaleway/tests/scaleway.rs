//! The transport against a fake Scaleway on a local port: what it sends, and how it reads each refusal. Nothing
//! here reaches Scaleway or sends mail.

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::Application;
use laravel::axum::Router;
use laravel::axum::body::Bytes;
use laravel::axum::extract::State;
use laravel::axum::http::{HeaderMap, StatusCode, Uri};
use laravel::axum::response::IntoResponse;
use laravel::axum::routing::post;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::http::client;
use laravel::mail::{self, Attachment, Message};
use moyn_laravel_mail_scaleway::{Failure, Rejection, Scaleway, ScalewayServiceProvider};
use serde_json::{Value, json};

const PROJECT: &str = "11111111-2222-3333-4444-555555555555";

/// What the fake received.
#[derive(Debug, Clone)]
struct Received {
    path: String,
    headers: HeaderMap,
    body: Value,
}

#[derive(Clone)]
struct Fake {
    answer: (u16, Value),
    received: Arc<Mutex<Vec<Received>>>,
}

impl Fake {
    /// A fake Scaleway that gives every request the same answer. Returns its origin.
    async fn start(status: u16, answer: Value) -> (String, Self) {
        let fake = Self {
            answer: (status, answer),
            received: Arc::default(),
        };
        let router = Router::new()
            .route("/{*path}", post(Self::handle))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { laravel::axum::serve(listener, router).await.unwrap() });

        (origin, fake)
    }

    async fn handle(State(fake): State<Self>, uri: Uri, headers: HeaderMap, body: Bytes) -> impl IntoResponse {
        fake.received.lock().unwrap().push(Received {
            path: uri.path().to_owned(),
            headers,
            body: serde_json::from_slice(&body).unwrap(),
        });
        let (status, answer) = fake.answer.clone();

        (StatusCode::from_u16(status).unwrap(), laravel::axum::Json(answer))
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

fn accepted() -> Value {
    json!({
        "emails": [{
            "id": "655c27f2-b2a3-4a9f-8e1f-3e6dc268b1c4",
            "message_id": "3d928e21-187a-4539-b303-403156e37911",
            "project_id": PROJECT,
            "mail_from": "orders@acme.test",
            "mail_rcpt": "taylor@example.com",
            "rcpt_type": "to",
            "status": "new",
            "status_details": "not yet processed",
            "try_count": 0,
            "last_tries": [],
        }]
    })
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("MAIL_MAILER", "scaleway"),
            ("MAIL_FROM_ADDRESS", "orders@acme.test"),
            ("MAIL_FROM_NAME", "Acme"),
            ("SCALEWAY_SECRET_KEY", "test-secret"),
            ("SCALEWAY_PROJECT_ID", PROJECT),
        ])
        .with_providers(|providers| {
            providers.add(ScalewayServiceProvider);
        })
}

/// An application whose `scaleway` mailer sends to the fake.
fn app(origin: &str) -> Application {
    let origin = origin.to_owned();
    configure()
        .with_config(move |config, env| {
            config
                .mail
                .add_mailer("scaleway", Scaleway::from_env(env).endpoint(origin.clone()));
        })
        .create()
}

#[tokio::test]
async fn a_plain_email_reaches_the_regions_endpoint_with_the_key_and_the_project() {
    let (origin, fake) = Fake::start(200, accepted()).await;
    let app = app(&origin);
    app.boot().await.unwrap();

    let sent = app
        .scope(async || {
            mail::to(("taylor@example.com", "Taylor"))
                .send(
                    Message::new()
                        .subject("Your order has shipped")
                        .text("It is on its way."),
                )
                .await
        })
        .await
        .unwrap();

    assert_eq!(sent.id(), Some("3d928e21-187a-4539-b303-403156e37911"));
    let received = fake.received();
    assert_eq!(received.len(), 1);
    let request = &received[0];
    assert_eq!(request.path, "/transactional-email/v1alpha1/regions/fr-par/emails");
    assert_eq!(request.headers["x-auth-token"], "test-secret");
    assert!(request.headers.get("authorization").is_none());
    assert_eq!(
        request.body,
        json!({
            "project_id": PROJECT,
            "from": { "email": "orders@acme.test", "name": "Acme" },
            "to": [{ "email": "taylor@example.com", "name": "Taylor" }],
            "subject": "Your order has shipped",
            "text": "It is on its way.",
        })
    );
}

#[tokio::test]
async fn html_an_attachment_copies_replies_and_headers_go_in_their_fields() {
    let (origin, fake) = Fake::start(200, accepted()).await;
    let app = app(&origin);

    app.scope(async || {
        mail::to("taylor@example.com")
            .cc("sales@example.com")
            .bcc(("audit@example.com", "Audit"))
            .send(
                Message::new()
                    .from(("billing@acme.test", "Acme Billing"))
                    .reply_to(["help@acme.test", "billing@acme.test"])
                    .subject("Your invoice")
                    .html("<p>Thanks!</p>")
                    .text("Thanks!")
                    .header("List-Unsubscribe", "<https://acme.test/unsubscribe>")
                    .tag("category", "invoice")
                    .attach(Attachment::from_bytes("pdf bytes", "Invoice-42.pdf")),
            )
            .await
    })
    .await
    .unwrap();

    assert_eq!(
        fake.received()[0].body,
        json!({
            "project_id": PROJECT,
            "from": { "email": "billing@acme.test", "name": "Acme Billing" },
            "to": [{ "email": "taylor@example.com" }],
            "cc": [{ "email": "sales@example.com" }],
            "bcc": [{ "email": "audit@example.com", "name": "Audit" }],
            "subject": "Your invoice",
            "text": "Thanks!",
            "html": "<p>Thanks!</p>",
            "attachments": [{
                "name": "Invoice-42.pdf",
                "type": "application/pdf",
                "content": STANDARD.encode("pdf bytes"),
            }],
            "additional_headers": [
                { "key": "Reply-To", "value": "help@acme.test, billing@acme.test" },
                { "key": "List-Unsubscribe", "value": "<https://acme.test/unsubscribe>" },
            ],
        })
    );
}

#[tokio::test]
async fn another_region_changes_the_path() {
    let (origin, fake) = Fake::start(200, accepted()).await;
    let app = configure()
        .with_config(move |config, env| {
            config.mail.add_mailer(
                "scaleway",
                Scaleway::from_env(env).endpoint(origin.clone()).region("nl-ams"),
            );
        })
        .create();

    app.scope(async || {
        mail::to("taylor@example.com")
            .send(Message::new().subject("Hello there").text("Hi"))
            .await
    })
    .await
    .unwrap();

    assert_eq!(
        fake.received()[0].path,
        "/transactional-email/v1alpha1/regions/nl-ams/emails"
    );
}

#[tokio::test]
async fn an_inline_image_fails_before_anything_is_sent() {
    let (origin, fake) = Fake::start(200, accepted()).await;
    let app = app(&origin);

    let error = app
        .scope(async || {
            mail::to("taylor@example.com")
                .send(
                    Message::new()
                        .subject("Welcome aboard")
                        .html(r#"<img src="cid:logo">"#)
                        .embed("logo", Attachment::from_bytes("png bytes", "logo.png")),
                )
                .await
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("can't send inline images"), "{error}");
    assert!(fake.received().is_empty());
}

/// Sends one email to a fake that answers with `status` and `answer`, and returns the rejection.
async fn rejected(status: u16, answer: Value) -> (laravel::Error, Failure) {
    let (origin, _fake) = Fake::start(status, answer).await;
    let app = app(&origin);
    let error = app
        .scope(async || {
            mail::to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();
    let failure = error
        .downcast_ref::<Rejection>()
        .unwrap_or_else(|| panic!("a rejection: {error}"))
        .failure();

    (error, failure)
}

#[tokio::test]
async fn a_bad_key_says_so() {
    let (error, failure) = rejected(
        401,
        json!({ "message": "authentication is denied", "method": "api_key", "reason": "not_found", "type": "denied_authentication" }),
    )
    .await;

    assert_eq!(failure, Failure::Key);
    let message = error.to_string();
    assert!(message.contains("HTTP 401"), "{message}");
    assert!(message.contains("SCALEWAY_SECRET_KEY"), "{message}");
    assert!(message.contains("authentication is denied"), "{message}");
    // The client's error for the response is in the chain, so a queued email fails for good on it.
    let status = error
        .chain()
        .find_map(|source| source.downcast_ref::<client::Error>())
        .and_then(client::Error::response)
        .map(|response| response.status().as_u16());
    assert_eq!(status, Some(401));
}

#[tokio::test]
async fn a_key_without_the_right_to_send_says_so() {
    let (error, failure) = rejected(
        403,
        json!({ "message": "insufficient permissions", "type": "permissions_denied", "details": [{ "resource": "tem", "action": "write" }] }),
    )
    .await;

    assert_eq!(failure, Failure::Permission);
    assert!(
        error.to_string().contains("may not send email in this Project"),
        "{error}"
    );
}

#[tokio::test]
async fn a_used_up_quota_says_so() {
    let (error, failure) = rejected(
        403,
        json!({ "message": "quota(s) exceeded for this resource", "type": "quotas_exceeded", "details": [{ "resource": "emails", "quota": 10000, "current": 10000 }] }),
    )
    .await;

    assert_eq!(failure, Failure::Quota);
    assert!(error.to_string().contains("quota is used up"), "{error}");
}

#[tokio::test]
async fn a_rate_limit_counts_as_a_quota() {
    let (_, failure) = rejected(429, json!({ "message": "too many requests" })).await;

    assert_eq!(failure, Failure::Quota);
}

#[tokio::test]
async fn an_unverified_sender_domain_says_so() {
    let (error, failure) = rejected(
        400,
        json!({
            "message": "invalid argument(s)",
            "type": "invalid_arguments",
            "details": [{ "argument_name": "from.email", "reason": "constraint", "help_message": "domain not found or not checked" }],
        }),
    )
    .await;

    assert_eq!(failure, Failure::SenderDomain);
    assert!(error.to_string().contains("sender's domain isn't verified"), "{error}");
}

#[tokio::test]
async fn a_recipients_domain_is_not_the_senders() {
    let (error, failure) = rejected(
        400,
        json!({
            "message": "invalid argument(s)",
            "type": "invalid_arguments",
            "details": [{ "argument_name": "to[0].email", "reason": "format", "help_message": "domain has no MX record" }],
        }),
    )
    .await;

    assert_eq!(failure, Failure::Invalid);
    assert!(
        error.to_string().contains("to[0].email: domain has no MX record"),
        "{error}"
    );
}

#[tokio::test]
async fn another_invalid_field_is_named_invalid() {
    let (error, failure) = rejected(
        400,
        json!({
            "message": "invalid argument(s)",
            "type": "invalid_arguments",
            "details": [{ "argument_name": "subject", "reason": "constraint", "help_message": "length must be between 6 and 998" }],
        }),
    )
    .await;

    assert_eq!(failure, Failure::Invalid);
    assert!(error.to_string().contains("invalid field"), "{error}");
    assert!(
        error.to_string().contains("subject: length must be between 6 and 998"),
        "{error}"
    );
}

#[tokio::test]
async fn an_outage_is_another_failure_with_its_body() {
    let (error, failure) = rejected(503, json!("upstream unavailable")).await;

    assert_eq!(failure, Failure::Other);
    assert!(error.to_string().contains("HTTP 503"), "{error}");
    assert!(error.to_string().contains("upstream unavailable"), "{error}");
}

#[tokio::test]
async fn a_missing_value_stops_the_start_and_names_it() {
    for (unset, variable) in [
        ("SCALEWAY_SECRET_KEY", "SCALEWAY_SECRET_KEY"),
        ("SCALEWAY_PROJECT_ID", "SCALEWAY_PROJECT_ID"),
    ] {
        let app = configure().with_envs([(unset, "")]).create();

        let error = app.boot().await.unwrap_err();

        assert!(error.to_string().contains(variable), "{error}");
    }
}

#[tokio::test]
async fn a_scaleway_mailer_behind_a_failover_is_checked_at_start() {
    let app = configure()
        .with_envs([("SCALEWAY_SECRET_KEY", "")])
        .with_config(|config, _| {
            config.mail.default = "resilient".into();
            config
                .mail
                .add_mailer("resilient", MailerConfig::failover(["log", "scaleway"]));
        })
        .create();

    let error = app.boot().await.unwrap_err();

    assert!(error.to_string().contains("SCALEWAY_SECRET_KEY"), "{error}");
}

#[tokio::test]
async fn without_values_the_log_mailer_still_starts() {
    let app = configure()
        .with_envs([
            ("MAIL_MAILER", "log"),
            ("SCALEWAY_SECRET_KEY", ""),
            ("SCALEWAY_PROJECT_ID", ""),
        ])
        .create();

    app.boot().await.unwrap();
    let error = app
        .scope(async || {
            mail::mailer("scaleway")
                .to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("SCALEWAY_SECRET_KEY"), "{error}");
}

#[test]
fn debug_never_shows_the_key() {
    let settings = Scaleway::new("very-secret", PROJECT);

    assert!(!format!("{settings:?}").contains("very-secret"));
}
