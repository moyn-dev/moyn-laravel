use std::collections::BTreeSet;
use std::sync::Mutex;

use laravel::foundation::ApplicationBuilder;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use moyn_laravel_hooks::testing::Delivery;
use moyn_laravel_hooks::{Dedupe, HooksServiceProvider, Pending, Post, Receive, Received, Source};

const SECRET: &str = "test-secret";

/// Keeps each post once by its source and key, and refuses a post whose body says `"refuse": true`.
#[derive(Default)]
struct Keeper {
    seen: Mutex<BTreeSet<String>>,
}

impl Receive for Keeper {
    fn receive(&self, post: Post) -> Pending<'_, Received> {
        Box::pin(async move {
            let body: serde_json::Value = serde_json::from_slice(&post.body)?;
            if body["refuse"] == true {
                return Ok(Received::Refused);
            }
            assert!(post.header("x-github-event").is_some());
            let new = self
                .seen
                .lock()
                .unwrap()
                .insert(format!("{}|{}", post.source, post.key));

            Ok(if new { Received::Kept } else { Received::Again })
        })
    }
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(
                HooksServiceProvider::new(Keeper::default())
                    .source(Source::github(SECRET))
                    .source(Source::github(SECRET).named("by-delivery").dedupe(Dedupe::Delivery))
                    .source(Source::github(SECRET).named("small").max_bytes(64).per_minute(1))
                    .sources(|_config| vec![Source::github("").named("shut")]),
            );
        })
}

fn create() -> Application {
    configure().create()
}

async fn send(app: &Application, delivery: Delivery) -> TestResponse {
    let mut request = app.post(&delivery.path);
    for (name, value) in &delivery.headers {
        request = request.header(name, value);
    }
    request.body(delivery.body).await
}

fn at(mut delivery: Delivery, path: &str) -> Delivery {
    delivery.path = path.to_owned();
    delivery
}

#[laravel::test(app = create)]
async fn a_signed_post_is_kept_once(app: Application) {
    let payload = json!({ "zen": "Keep it logically awesome." });

    send(&app, Delivery::github(SECRET, "ping", "d-1", &payload))
        .await
        .assert_status(202);
    send(&app, Delivery::github(SECRET, "ping", "d-1", &payload))
        .await
        .assert_ok();
    send(
        &app,
        Delivery::github(SECRET, "ping", "d-2", &json!({ "zen": "Another." })),
    )
    .await
    .assert_status(202);
}

#[laravel::test(app = create)]
async fn a_captured_post_under_a_new_delivery_id_is_taken_once(app: Application) {
    let payload = json!({ "zen": "Captured." });

    send(&app, Delivery::github(SECRET, "ping", "d-1", &payload))
        .await
        .assert_status(202);
    // The delivery header isn't signed, so a replay may carry any id; the body's hash still knows it...
    send(&app, Delivery::github(SECRET, "ping", "d-forged", &payload))
        .await
        .assert_ok();

    // ...unless the source is set to take posts once by their delivery id.
    let by_delivery = |id| at(Delivery::github(SECRET, "ping", id, &payload), "/hooks/by-delivery");
    send(&app, by_delivery("d-1")).await.assert_status(202);
    send(&app, by_delivery("d-forged")).await.assert_status(202);
}

#[laravel::test(app = create)]
async fn each_source_has_its_own_limits(app: Application) {
    let small = |zen: &str| {
        at(
            Delivery::github(SECRET, "ping", "d-1", &json!({ "zen": zen })),
            "/hooks/small",
        )
    };

    send(&app, small(&"x".repeat(100))).await.assert_status(413);
    send(&app, small("a")).await.assert_status(202);
    send(&app, small("b")).await.assert_too_many_requests();

    // The source with the defaults is not held by the small one's limit.
    send(&app, Delivery::github(SECRET, "ping", "d-1", &json!({ "zen": "c" })))
        .await
        .assert_status(202);
}

fn elsewhere() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(
                HooksServiceProvider::new(Keeper::default())
                    .path("in/")
                    .source(Source::github(SECRET)),
            );
        })
        .create()
}

#[laravel::test(app = elsewhere)]
async fn the_doors_may_lie_elsewhere(app: Application) {
    let payload = json!({ "zen": "Elsewhere." });

    send(
        &app,
        at(Delivery::github(SECRET, "ping", "d-1", &payload), "/in/github"),
    )
    .await
    .assert_status(202);
    send(&app, Delivery::github(SECRET, "ping", "d-2", &payload))
        .await
        .assert_not_found();
}

#[laravel::test(app = create)]
async fn a_recorded_post_replays(app: Application) {
    let delivery = Delivery::replay_github("tests/fixtures/github-push.json", SECRET);

    send(&app, delivery).await.assert_status(202);
}

#[laravel::test(app = create)]
async fn a_bad_signature_is_not_found(app: Application) {
    let payload = json!({ "zen": "x" });

    send(&app, Delivery::github(SECRET, "ping", "d-1", &payload).tampered())
        .await
        .assert_not_found();
    send(&app, Delivery::github("another", "ping", "d-1", &payload))
        .await
        .assert_not_found();

    let mut unsigned = Delivery::github(SECRET, "ping", "d-1", &payload);
    unsigned.headers.retain(|(name, _)| name != "x-hub-signature-256");
    send(&app, unsigned).await.assert_not_found();
}

#[laravel::test(app = create)]
async fn a_post_needs_a_delivery(app: Application) {
    let mut delivery = Delivery::github(SECRET, "ping", "d-1", &json!({}));
    delivery.headers.retain(|(name, _)| name != "x-github-delivery");

    send(&app, delivery).await.assert_not_found();
}

#[laravel::test(app = create)]
async fn an_unknown_source_or_an_empty_secret_is_not_found(app: Application) {
    let mut other = Delivery::github(SECRET, "ping", "d-1", &json!({}));
    other.path = "/hooks/gitlab".to_owned();
    send(&app, other).await.assert_not_found();

    // Signed under the empty secret the source holds: a source with no secret takes nothing.
    let mut shut = Delivery::github("", "ping", "d-1", &json!({}));
    shut.path = "/hooks/shut".to_owned();
    send(&app, shut).await.assert_not_found();
}

#[laravel::test(app = create)]
async fn the_receiver_may_refuse(app: Application) {
    send(
        &app,
        Delivery::github(SECRET, "ping", "d-1", &json!({ "refuse": true })),
    )
    .await
    .assert_not_found();
}
