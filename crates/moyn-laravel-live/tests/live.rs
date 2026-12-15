//! Two servers on one database: events added on one, read on the other.

use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use laravel::Application;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::testing::MakesConsoleRequests as _;
use moyn_laravel_live::{LiveEvent, LiveServiceProvider};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// One key for both servers, as in production: a ticket made on one opens a socket on the other.
const KEY: &str = "base64:UbVs3PCi620vHLsT9UN2///8IdbUJg3goKI7yORFpFk=";

fn configure(url: &str) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DATABASE_URL", url)
        .with_env("APP_KEY", KEY)
        .with_providers(|providers| {
            providers.add(LiveServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.api(moyn_laravel_live::routes);
        })
}

/// A database of its own for this test, migrated: the servers must see each other's commits.
async fn fresh_database() -> String {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL names a PostgreSQL server for the tests");
    let (server, _) = base.rsplit_once('/').expect("DATABASE_URL ends in a database name");
    let name = format!("live_test_{}", laravel::str::random(10).to_lowercase());
    let (admin, connection) = tokio_postgres::connect(&base, tokio_postgres::NoTls)
        .await
        .expect("the test database answers");
    tokio::spawn(connection);
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .await
        .expect("the test may create databases");
    let url = format!("{server}/{name}");

    configure(&url)
        .create()
        .command("migrate --force")
        .await
        .assert_successful();

    url
}

async fn serve(url: &str) -> SocketAddr {
    let app = configure(url).create();
    app.boot().await.expect("the server boots");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    let address = listener.local_addr().expect("the port's address");
    let router = app.into_router();
    tokio::spawn(async move {
        laravel::axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await
    });

    address
}

/// Runs `work` as the application would, in its context.
async fn on<T>(url: &str, work: impl AsyncFnOnce() -> laravel::Result<T>) -> T {
    configure(url).create().scope(work).await.expect("the work succeeds")
}

async fn append(url: &str, stream: &str, body: Value) -> i64 {
    on(url, async || moyn_laravel_live::append(1, stream, body).await).await
}

async fn ticket(url: &str, stream: &str, holder: &str) -> String {
    on(url, async || moyn_laravel_live::ticket(1, stream, holder).await).await
}

async fn dial(address: SocketAddr, ticket: &str) -> Result<Socket, tungstenite::Error> {
    let encoded: String = url::form_urlencoded::byte_serialize(ticket.as_bytes()).collect();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/api/live?ticket={encoded}")).await?;

    Ok(socket)
}

async fn reader(address: SocketAddr, ticket: &str, after: i64) -> Socket {
    let mut socket = dial(address, ticket).await.expect("the ticket opens the socket");
    say(&mut socket, json!({ "type": "hello", "v": 2, "after": after })).await;
    socket
}

async fn say(socket: &mut Socket, frame: Value) {
    socket
        .send(Message::text(frame.to_string()))
        .await
        .expect("the frame is sent");
}

async fn hear(socket: &mut Socket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .expect("a frame within 10 s")
            .expect("the socket is open")
            .expect("a frame");
        if let Message::Text(text) = message {
            return serde_json::from_str(text.as_str()).expect("a JSON frame");
        }
    }
}

/// The next frame that is not about who is here.
async fn hear_event(socket: &mut Socket) -> Value {
    loop {
        let frame = hear(socket).await;
        if frame["type"] != "here" {
            return frame;
        }
    }
}

/// Frames until who is here is `holders`.
async fn hear_here(socket: &mut Socket, holders: Value) {
    loop {
        let frame = hear(socket).await;
        if frame["type"] == "here" && frame["holders"] == holders {
            return;
        }
    }
}

async fn closed_with(socket: &mut Socket) -> u16 {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .expect("a frame within 10 s")
        {
            Some(Ok(Message::Close(Some(frame)))) => return u16::from(frame.code),
            Some(Ok(_)) => {}
            other => panic!("expected a close, got {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_on_one_server_hears_what_the_other_adds_and_misses_nothing_after_a_reconnect() {
    let url = fresh_database().await;
    let (one, two) = (serve(&url).await, serve(&url).await);

    let ticket = ticket(&url, "walk-1", "frame").await;
    let mut socket = reader(two, &ticket, 0).await;
    assert_eq!(
        hear(&mut socket).await,
        json!({ "type": "welcome", "v": 2, "stream": "walk-1" })
    );
    assert_eq!(hear(&mut socket).await, json!({ "type": "replayed", "seq": 0 }));

    for n in 1..=3 {
        assert_eq!(append(&url, "walk-1", json!({ "line": n })).await, n);
    }
    for seq in 1..=3 {
        assert_eq!(
            hear_event(&mut socket).await,
            json!({ "type": "event", "seq": seq, "body": { "line": seq } })
        );
    }

    socket.close(None).await.expect("the reader leaves");
    append(&url, "walk-1", json!({ "line": 4 })).await;
    append(&url, "walk-1", json!({ "line": 5 })).await;

    let mut socket = reader(one, &ticket, 3).await;
    assert_eq!(hear_event(&mut socket).await["type"], "welcome");
    assert_eq!(hear_event(&mut socket).await["seq"], 4);
    assert_eq!(hear_event(&mut socket).await["seq"], 5);
    assert_eq!(hear_event(&mut socket).await, json!({ "type": "replayed", "seq": 5 }));

    append(&url, "walk-1", json!({ "line": 6 })).await;
    assert_eq!(hear_event(&mut socket).await["seq"], 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_added_in_a_transaction_that_rolls_back_is_never_stored_nor_heard() {
    let url = fresh_database().await;
    let server = serve(&url).await;
    let ticket = ticket(&url, "walk-1", "frame").await;
    let mut socket = reader(server, &ticket, 0).await;
    assert_eq!(hear_event(&mut socket).await["type"], "welcome");
    assert_eq!(hear_event(&mut socket).await["type"], "replayed");

    let refused = configure(&url)
        .create()
        .scope(async || {
            db::transaction(async |_| {
                moyn_laravel_live::append(1, "walk-1", json!({ "kind": "lost" })).await?;
                Err::<(), _>(laravel::abort(422))
            })
            .await
        })
        .await;
    assert!(refused.is_err());
    assert_eq!(
        append(&url, "walk-1", json!({ "kind": "kept" })).await,
        1,
        "the number of the rolled back event is free again"
    );
    assert_eq!(
        hear_event(&mut socket).await,
        json!({ "type": "event", "seq": 1, "body": { "kind": "kept" } })
    );

    let stored = on(&url, async || LiveEvent::query().count().await).await;
    assert_eq!(stored, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_reader_is_told_who_else_reads_and_when_one_leaves() {
    let url = fresh_database().await;
    let (one, two) = (serve(&url).await, serve(&url).await);

    let mut frame = reader(one, &ticket(&url, "walk-1", "frame").await, 0).await;
    hear_here(&mut frame, json!(["frame"])).await;

    let mut recorder = reader(two, &ticket(&url, "walk-1", "recorder").await, 0).await;
    hear_here(&mut recorder, json!(["frame", "recorder"])).await;
    hear_here(&mut frame, json!(["frame", "recorder"])).await;
    assert_eq!(
        on(&url, async || moyn_laravel_live::present(1, "walk-1").await).await,
        ["frame", "recorder"]
    );

    recorder.close(None).await.expect("the recorder leaves");
    hear_here(&mut frame, json!(["frame"])).await;
    assert_eq!(
        on(&url, async || moyn_laravel_live::present(1, "walk-1").await).await,
        ["frame"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_a_stream_closes_its_readers_and_starts_it_again_from_one() {
    let url = fresh_database().await;
    let server = serve(&url).await;
    append(&url, "walk-1", json!({ "line": 1 })).await;
    let ticket = ticket(&url, "walk-1", "frame").await;
    let mut socket = reader(server, &ticket, 0).await;
    assert_eq!(hear_event(&mut socket).await["type"], "welcome");
    assert_eq!(hear_event(&mut socket).await["seq"], 1);

    on(&url, async || moyn_laravel_live::clear(1, "walk-1").await).await;
    assert_eq!(closed_with(&mut socket).await, 4410);
    assert_eq!(on(&url, async || LiveEvent::query().count().await).await, 0);

    let refused = dial(server, &ticket).await;
    assert!(
        matches!(&refused, Err(tungstenite::Error::Http(response)) if response.status() == 404),
        "a ticket of a cleared stream opens nothing"
    );
    assert_eq!(append(&url, "walk-1", json!({ "line": 1 })).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_ticket_and_a_bad_hello_are_refused() {
    let url = fresh_database().await;
    let server = serve(&url).await;

    let status = |result: Result<Socket, tungstenite::Error>| match result {
        Err(tungstenite::Error::Http(response)) => response.status().as_u16(),
        other => panic!("expected a refusal, got {:?}", other.map(|_| "a socket")),
    };
    assert_eq!(status(dial(server, "made-up").await), 403);
    let elsewhere = configure(&url)
        .with_env("APP_KEY", "base64:2nLsGFGzyoae2ax3EF2Lyq/hH6QghBGLIq5uL+Gp8/w=")
        .create()
        .scope(async || moyn_laravel_live::ticket(1, "walk-1", "frame").await)
        .await
        .expect("a ticket under another key");
    assert_eq!(status(dial(server, &elsewhere).await), 403, "a key of another install");

    let ticket = ticket(&url, "walk-1", "frame").await;
    let mut old = dial(server, &ticket).await.expect("the ticket opens the socket");
    say(&mut old, json!({ "type": "hello", "v": 1, "after": 0 })).await;
    assert_eq!(closed_with(&mut old).await, 4426);

    let mut ahead = dial(server, &ticket).await.expect("the ticket opens the socket");
    say(&mut ahead, json!({ "type": "hello", "v": 2, "after": 9 })).await;
    assert_eq!(closed_with(&mut ahead).await, 4400);
}
