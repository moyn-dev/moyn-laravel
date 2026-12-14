//! One connection carries every channel, and comes back after a loss.

use std::time::Duration;

use moyn_laravel_listen::{Dialer, Heard, LISTENER_NAME, Listener};
use tokio::sync::broadcast::Receiver;

/// A database of its own, so no other test's listener is counted.
async fn fresh_database() -> (String, tokio_postgres::Client) {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL names a PostgreSQL server for the tests");
    let (server, _) = base.rsplit_once('/').expect("DATABASE_URL ends in a database name");
    let name = format!("listen_test_{}", std::process::id());
    let (admin, connection) = tokio_postgres::connect(&base, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    admin
        .batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .await
        .unwrap();
    admin.batch_execute(&format!("CREATE DATABASE {name}")).await.unwrap();
    let url = format!("{server}/{name}?sslmode=disable");
    let (client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    (url, client)
}

async fn next(heard: &mut Receiver<Heard>) -> Heard {
    tokio::time::timeout(Duration::from_secs(10), heard.recv())
        .await
        .expect("heard within 10 s")
        .expect("the listener is there")
}

async fn listeners(client: &tokio_postgres::Client) -> i64 {
    client
        .query_one(
            "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1 AND datname = current_database()",
            &[&LISTENER_NAME],
        )
        .await
        .unwrap()
        .get(0)
}

#[tokio::test(flavor = "multi_thread")]
async fn two_channels_ride_one_connection_and_come_back_after_a_loss() {
    let (url, client) = fresh_database().await;
    let listener = Listener::new(Dialer::new(&url).unwrap());
    let mut live = listener.listen("live_events").await;
    let mut relay = listener.listen("live_relay").await;
    assert_eq!(listeners(&client).await, 1, "one connection for both channels");
    assert!(listener.is_listening());

    client
        .batch_execute("NOTIFY live_events, '7'; NOTIFY live_relay, 'x'")
        .await
        .unwrap();
    assert_eq!(next(&mut live).await, Heard::Note("7".into()));
    assert_eq!(next(&mut relay).await, Heard::Note("x".into()));

    client
        .batch_execute(&format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = '{LISTENER_NAME}' \
             AND datname = current_database()"
        ))
        .await
        .unwrap();
    assert_eq!(next(&mut live).await, Heard::Lost);
    assert!(
        !listener.is_listening(),
        "not listening by the time a receiver hears Lost"
    );
    assert_eq!(next(&mut relay).await, Heard::Lost);

    // Back within a few seconds, on both channels.
    let mut heard = None;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        client.batch_execute("NOTIFY live_relay, 'again'").await.unwrap();
        if let Ok(Ok(note)) = tokio::time::timeout(Duration::from_millis(250), relay.recv()).await {
            heard = Some(note);
            break;
        }
    }
    assert_eq!(heard, Some(Heard::Note("again".into())));
    assert!(listener.is_listening());
    client.batch_execute("NOTIFY live_events, '8'").await.unwrap();
    assert_eq!(next(&mut live).await, Heard::Note("8".into()));
}
