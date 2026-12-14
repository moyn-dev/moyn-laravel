//! The relay end to end: a hint told in a transaction, Postgres carrying the note, and a device's stream read over
//! plain HTTP.

use std::net::SocketAddr;
use std::time::Duration;

use laravel::Application;
use laravel::auth::{Auth, Authenticatable, RememberToken};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{self, create, model};
use laravel::prelude::*;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use moyn_laravel_relay::RelayServiceProvider;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// One key for every instance, as in production: a session cookie made on one is read on another.
const KEY: &str = "base64:UbVs3PCi620vHLsT9UN2///8IdbUJg3goKI7yORFpFk=";

#[model]
#[derive(Authenticatable)]
pub struct Member {
    pub id: i64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

laravel::db::migrations!(fn test_migrations = "tests/migrations");

async fn sign_in(auth: Auth<Member>, Params(id): Params<i64>) -> laravel::Result<&'static str> {
    let member = Member::query().find(id).await?.ok_or_else(|| laravel::abort(404))?;
    auth.login(&member).await?;
    Ok("signed in")
}

/// An app on `url`.
fn configure(url: &str, renew_after: Duration) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DATABASE_URL", url)
        .with_env("APP_KEY", KEY)
        .with_migrations(test_migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<Member>>();
        })
        .with_providers(move |providers| {
            providers.add(RelayServiceProvider::new().renew_after(renew_after));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/sign-in/{id}", sign_in);
                moyn_laravel_relay::streams::<Member>(route);
            });
        })
}

const LONG: Duration = Duration::from_secs(300);

/// A database of its own for this test, migrated, with members 1 and 2: Postgres sends a note only within its
/// database, so tests running side by side don't hear each other.
async fn fresh_database() -> String {
    let base = std::env::var("DATABASE_URL").expect("DATABASE_URL names a PostgreSQL server for the tests");
    let (server, _) = base.rsplit_once('/').expect("DATABASE_URL ends in a database name");
    let name = format!("relay_test_{}", laravel::str::random(10).to_lowercase());
    let (admin, connection) = tokio_postgres::connect(&base, tokio_postgres::NoTls)
        .await
        .expect("the test database answers");
    tokio::spawn(connection);
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .await
        .expect("the test may create databases");
    let url = format!("{server}/{name}");

    configure(&url, LONG)
        .create()
        .command("migrate --force")
        .await
        .assert_successful();
    on(&url, async || {
        for name in ["Ada", "Bea"] {
            create!(Member {
                name,
                email: format!("{}@example.test", name.to_lowercase()),
                password: "password",
            })
            .await?;
        }
        Ok(())
    })
    .await;

    url
}

/// Serves an app on `listener`.
async fn serve(url: &str, listener: TcpListener, renew_after: Duration) -> SocketAddr {
    let app = configure(url, renew_after).create();
    app.boot().await.expect("the server boots");
    let address = listener.local_addr().expect("the port's address");
    let router = app.into_router();
    tokio::spawn(async move {
        laravel::axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).await
    });

    address
}

async fn port() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.expect("a free port")
}

/// Runs `work` as the app would, in its context.
async fn on<T>(url: &str, work: impl AsyncFnOnce() -> laravel::Result<T>) -> T {
    configure(url, LONG)
        .create()
        .scope(work)
        .await
        .expect("the work succeeds")
}

/// Tells `users` the hint `event`, outside a transaction.
async fn tell(url: &str, users: &[i64], event: &str) {
    let users = users.to_vec();
    let event = event.to_owned();
    on(url, async move || {
        moyn_laravel_relay::tell(users, &event, &[("order", 7)]).await
    })
    .await;
}

// A browser, as little of one as the tests need: HTTP/1.1 over TCP, cookies by hand.

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    reader: BufReader<TcpStream>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn chunked(&self) -> bool {
        self.header("transfer-encoding")
            .is_some_and(|value| value.contains("chunked"))
    }

    /// The next piece of the body; `None` at its end.
    async fn piece(&mut self) -> Option<Vec<u8>> {
        if !self.chunked() {
            let mut rest = Vec::new();
            self.reader.read_to_end(&mut rest).await.ok()?;
            return (!rest.is_empty()).then_some(rest);
        }
        let mut size = String::new();
        self.reader.read_line(&mut size).await.ok()?;
        let size = usize::from_str_radix(size.trim(), 16).ok()?;
        if size == 0 {
            return None;
        }
        let mut piece = vec![0; size + 2];
        self.reader.read_exact(&mut piece).await.ok()?;
        piece.truncate(size);
        Some(piece)
    }
}

async fn get(address: SocketAddr, path: &str, cookie: &str) -> Answer {
    let stream = TcpStream::connect(address)
        .await
        .expect("the server takes the connection");
    let mut reader = BufReader::new(stream);
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream, application/json\r\nCookie: {cookie}\r\n\
         Connection: close\r\n\r\n"
    );
    reader
        .get_mut()
        .write_all(request.as_bytes())
        .await
        .expect("the request is sent");
    let mut line = String::new();
    reader.read_line(&mut line).await.expect("a status line");
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse().ok())
        .expect("a status");
    let mut headers = Vec::new();
    loop {
        line.clear();
        reader.read_line(&mut line).await.expect("a header line");
        let Some((key, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.push((key.to_owned(), value.to_owned()));
    }
    Answer {
        status,
        headers,
        reader,
    }
}

/// The cookies of a member signed in at `address`.
async fn signed_in(address: SocketAddr, member: i64) -> String {
    let answer = get(address, &format!("/sign-in/{member}"), "").await;
    assert_eq!(answer.status, 200, "member {member} signs in");
    answer
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| value.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

/// A tab's stream, and what it has read but not yet handed out.
struct Tab {
    answer: Answer,
    read: String,
}

impl Tab {
    async fn open(address: SocketAddr, cookie: &str) -> Self {
        let answer = get(address, "/relay", cookie).await;
        assert_eq!(answer.status, 200, "the stream opens");
        Self::reading(answer).await
    }

    async fn reading(answer: Answer) -> Self {
        assert!(
            answer
                .header("content-type")
                .is_some_and(|value| value.starts_with("text/event-stream")),
            "an event stream"
        );
        let mut tab = Self {
            answer,
            read: String::new(),
        };
        let (name, data) = tab.event().await.expect("the stream says it is open");
        assert_eq!(name, "relay:open");
        assert!(data.contains("renew_in"));
        tab
    }

    /// The next event's name and data, within ten seconds; `None` when the stream ended.
    async fn event(&mut self) -> Option<(String, String)> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(end) = self.read.find("\n\n") {
                    let frame: String = self.read.drain(..end + 2).collect();
                    let mut name = "message".to_owned();
                    let mut data = String::new();
                    for line in frame.lines() {
                        if let Some(value) = line.strip_prefix("event:") {
                            name = value.trim().to_owned();
                        } else if let Some(value) = line.strip_prefix("data:") {
                            data.push_str(value.trim());
                        }
                    }
                    if frame.lines().all(|line| line.is_empty() || line.starts_with(':')) {
                        continue;
                    }
                    return Some((name, data));
                }
                let piece = self.answer.piece().await?;
                self.read.push_str(&String::from_utf8_lossy(&piece));
            }
        })
        .await
        .expect("an event, or the end, within 10 s")
    }

    /// Nothing arrives for a while.
    async fn quiet_for(&mut self, wait: Duration) -> bool {
        tokio::time::timeout(wait, self.event()).await.is_err()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_hears_its_user_s_hints_and_no_one_else_s() {
    let url = fresh_database().await;
    let address = serve(&url, port().await, LONG).await;

    let guest = get(address, "/relay", "").await;
    assert!(
        guest.status >= 300 && guest.status != 503,
        "a guest gets no stream: {}",
        guest.status
    );

    let mut ada = Tab::open(address, &signed_in(address, 1).await).await;
    let mut bea = Tab::open(address, &signed_in(address, 2).await).await;

    tell(&url, &[1], "order.shipped").await;
    let (name, data) = ada.event().await.expect("the hint arrives");
    assert_eq!(name, "order.shipped");
    assert_eq!(data, r#"{"order":7}"#, "ids, nothing else");
    assert!(
        bea.quiet_for(Duration::from_millis(500)).await,
        "another user's hint is not hers"
    );

    tell(&url, &[1, 2], "order.paid").await;
    assert_eq!(ada.event().await.expect("Ada hears").0, "order.paid");
    assert_eq!(bea.event().await.expect("Bea hears").0, "order.paid");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hint_told_in_a_transaction_goes_out_at_commit_and_never_on_rollback() {
    let url = fresh_database().await;
    let address = serve(&url, port().await, LONG).await;
    let mut ada = Tab::open(address, &signed_in(address, 1).await).await;

    on(&url, async || {
        let rolled_back: laravel::Result<()> = laravel::db::transaction(async |_| {
            moyn_laravel_relay::tell([1], "order.kept", &[("order", 1)]).await?;
            Err(laravel::Error::msg("changed my mind"))
        })
        .await;
        assert!(rolled_back.is_err());
        laravel::db::transaction(async |_| moyn_laravel_relay::tell([1], "order.saved", &[("order", 2)]).await).await
    })
    .await;
    let (name, data) = ada.event().await.expect("the committed hint arrives");
    assert_eq!(
        (name.as_str(), data.as_str()),
        ("order.saved", r#"{"order":2}"#),
        "the rolled back one never does"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hint_for_many_users_goes_out_in_notes_postgres_takes() {
    let url = fresh_database().await;
    let address = serve(&url, port().await, LONG).await;
    let mut ada = Tab::open(address, &signed_in(address, 1).await).await;
    let mut bea = Tab::open(address, &signed_in(address, 2).await).await;
    // Far more users than one note holds, with Ada first and Bea last.
    let mut users: Vec<i64> = vec![1];
    users.extend(1_000_000..1_002_000);
    users.push(2);
    tell(&url, &users, "order.many").await;
    assert_eq!(ada.event().await.expect("Ada hears").0, "order.many");
    assert_eq!(bea.event().await.expect("Bea hears").0, "order.many");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_on_one_database_both_deliver() {
    let url = fresh_database().await;
    let first = serve(&url, port().await, LONG).await;
    let second = serve(&url, port().await, LONG).await;
    let mut on_first = Tab::open(first, &signed_in(first, 1).await).await;
    let mut on_second = Tab::open(second, &signed_in(second, 1).await).await;

    tell(&url, &[1], "order.shipped").await;
    assert_eq!(on_first.event().await.expect("heard on the first").0, "order.shipped");
    assert_eq!(on_second.event().await.expect("heard on the second").0, "order.shipped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_ends_when_the_listener_dies_and_the_next_one_hears() {
    let url = fresh_database().await;
    let address = serve(&url, port().await, LONG).await;
    let ada = signed_in(address, 1).await;
    let mut tab = Tab::open(address, &ada).await;

    let (admin, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let killed = admin
        .query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE application_name = $1 AND datname = current_database()",
            &[&moyn_laravel_listen::LISTENER_NAME],
        )
        .await
        .unwrap();
    assert_eq!(killed.len(), 1, "one listening connection for the app");
    assert_eq!(tab.event().await, None, "the stream ends: a hint may have been missed");

    // The device comes back. Until the process listens again its stream is refused, since it could miss a hint
    // without ending; once it opens, the next hint arrives.
    let mut refused = 0;
    let mut tab = loop {
        let answer = get(address, "/relay", &ada).await;
        if answer.status == 200 {
            break Tab::reading(answer).await;
        }
        assert_eq!(answer.status, 503, "refused while not listening, and only so");
        refused += 1;
        assert!(refused < 50, "listening again within 10 s");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    tell(&url, &[1], "order.shipped").await;
    assert_eq!(tab.event().await.expect("the next hint arrives").0, "order.shipped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_ends_when_it_is_due_to_renew() {
    let url = fresh_database().await;
    let address = serve(&url, port().await, Duration::from_secs(1)).await;
    let mut tab = Tab::open(address, &signed_in(address, 1).await).await;
    assert_eq!(
        tab.event().await,
        None,
        "the stream ends after its time, for the device to sign in again"
    );
}
