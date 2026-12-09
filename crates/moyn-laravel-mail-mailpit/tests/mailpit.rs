//! The transport against a real Mailpit at `MAILPIT_URL` (`http://127.0.0.1:8025` when unset): each test sends, then
//! reads back through Mailpit's API what Mailpit stored. Start one with
//! `docker run -d --rm -p 127.0.0.1:8025:8025 axllent/mailpit:v1.34.1`.

use laravel::Application;
use laravel::config::Env;
use laravel::config::mail::MailerConfig;
use laravel::foundation::ApplicationBuilder;
use laravel::http::client;
use laravel::mail::{self, Attachment, Message};
use moyn_laravel_mail_mailpit::{Mailpit, MailpitServiceProvider, Rejection};
use serde_json::{Value, json};

fn mailpit_url() -> String {
    std::env::var("MAILPIT_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| Mailpit::DEFAULT_URL.to_owned())
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("MAIL_MAILER", "mailpit".to_owned()),
            ("MAIL_FROM_ADDRESS", "orders@acme.test".to_owned()),
            ("MAIL_FROM_NAME", "Acme".to_owned()),
            ("MAILPIT_URL", mailpit_url()),
        ])
        .with_providers(|providers| {
            providers.add(MailpitServiceProvider);
        })
}

/// Reads `path` of Mailpit's API.
async fn api(path: &str) -> client::Response {
    let url = format!("{}/api/v1/{path}", mailpit_url().trim_end_matches('/'));
    client::get(url)
        .ensure_successful()
        .await
        .unwrap_or_else(|error| panic!("Mailpit at {} must answer: {error}", mailpit_url()))
}

fn addresses(message: &Value, field: &str) -> Vec<(String, String)> {
    message[field]
        .as_array()
        .unwrap_or_else(|| panic!("`{field}` in {message}"))
        .iter()
        .map(|address| {
            (
                address["Name"].as_str().unwrap().to_owned(),
                address["Address"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pair(name: &str, address: &str) -> (String, String) {
    (name.to_owned(), address.to_owned())
}

#[tokio::test]
async fn every_part_of_an_email_arrives_in_mailpit() {
    let app = configure().create();
    app.boot().await.unwrap();

    app.scope(async || {
        let sent = mail::to(("taylor@example.com", "Taylor"))
            .cc("sales@example.com")
            .bcc("audit@example.com")
            .send(
                Message::new()
                    .subject("Your order has shipped")
                    .reply_to(("support@acme.test", "Support"))
                    .header("X-Order", "42")
                    .tag("category", "shipping")
                    .text("It is on its way.")
                    .html(r#"<p>It is on its way.</p><img src="cid:logo">"#)
                    .attach(Attachment::from_bytes("order 42, 3 items", "receipt.txt"))
                    .embed(
                        "logo",
                        Attachment::from_bytes(b"\x89PNG not really".to_vec(), "logo.png"),
                    ),
            )
            .await?;
        let id = sent.id().expect("Mailpit's ID for the stored message");

        let message: Value = api(&format!("message/{id}")).await.json()?;
        assert_eq!(message["Subject"], "Your order has shipped");
        assert_eq!(
            message["From"],
            json!({ "Name": "Acme", "Address": "orders@acme.test" })
        );
        assert_eq!(addresses(&message, "To"), [pair("Taylor", "taylor@example.com")]);
        assert_eq!(addresses(&message, "Cc"), [pair("", "sales@example.com")]);
        assert_eq!(addresses(&message, "Bcc"), [pair("", "audit@example.com")]);
        assert_eq!(addresses(&message, "ReplyTo"), [pair("Support", "support@acme.test")]);
        assert_eq!(message["Text"].as_str().unwrap().trim(), "It is on its way.");
        assert!(message["HTML"].as_str().unwrap().contains("<p>It is on its way.</p>"));
        assert_eq!(message["Tags"], json!(["category shipping"]));
        assert!(
            message["MessageID"].as_str().unwrap().ends_with("@acme.test"),
            "{message}"
        );

        let attachments = message["Attachments"].as_array().unwrap();
        assert_eq!(attachments.len(), 1, "{message}");
        assert_eq!(attachments[0]["FileName"], "receipt.txt");
        assert_eq!(attachments[0]["ContentType"], "text/plain");
        let part = attachments[0]["PartID"].as_str().unwrap();
        assert_eq!(
            api(&format!("message/{id}/part/{part}")).await.text(),
            "order 42, 3 items"
        );

        let inline = message["Inline"].as_array().unwrap();
        assert_eq!(inline.len(), 1, "{message}");
        assert_eq!(inline[0]["FileName"], "logo.png");
        assert_eq!(inline[0]["ContentID"], "logo");

        let headers: Value = api(&format!("message/{id}/headers")).await.json()?;
        assert_eq!(headers["X-Order"], json!(["42"]));

        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_inline_image_without_html_arrives_as_an_attachment() {
    let app = configure().create();

    app.scope(async || {
        let sent = mail::to("taylor@example.com")
            .send(
                Message::new()
                    .subject("A logo, but no HTML")
                    .text("See the logo.")
                    .embed(
                        "logo",
                        Attachment::from_bytes(b"\x89PNG not really".to_vec(), "logo.png"),
                    ),
            )
            .await?;

        let message: Value = api(&format!("message/{}", sent.id().unwrap())).await.json()?;
        assert_eq!(message["Attachments"][0]["FileName"], "logo.png", "{message}");
        assert_eq!(message["Inline"], json!([]), "{message}");

        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_mailpit_that_is_down_says_where_it_was_looked_for() {
    // Port 9 is discard, which nothing on a test machine serves.
    let app = configure().with_envs([("MAILPIT_URL", "http://127.0.0.1:9")]).create();
    app.boot().await.unwrap();

    let error = app
        .scope(async || {
            mail::to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();

    let said = error.to_string();
    assert!(said.contains("couldn't reach Mailpit at http://127.0.0.1:9"), "{said}");
    assert!(said.contains("MAILPIT_URL"), "{said}");
    assert!(error.downcast_ref::<Rejection>().is_none(), "{said}");
}

/// A stand-in for Mailpit at a free local port that answers every request with `status` and `body`, for answers a
/// real Mailpit gives only under load or past its size limit.
async fn answering(status: &'static str, body: &'static str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            // Read the whole request, so the client sees the answer and not a reset.
            let mut request = Vec::new();
            let mut chunk = [0; 8192];
            loop {
                let read = stream.read(&mut chunk).await.unwrap_or(0);
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse().ok())?
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                if read == 0 {
                    break;
                }
            }
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.ok();
        }
    });

    format!("http://{address}")
}

async fn send_to(url: String) -> laravel::Error {
    let app = configure().with_envs([("MAILPIT_URL", url)]).create();

    app.scope(async || {
        mail::to("taylor@example.com")
            .send(Message::new().subject("Hello there").text("Hi"))
            .await
    })
    .await
    .unwrap_err()
}

#[tokio::test]
async fn a_refusal_carries_mailpits_status_and_words() {
    // What Mailpit answers when too many emails arrive at once.
    let url = answering("503 Service Unavailable", r#"{"Error":"too many messages, try again"}"#).await;

    let error = send_to(url).await;

    let rejection = error
        .downcast_ref::<Rejection>()
        .unwrap_or_else(|| panic!("a rejection: {error}"));
    assert_eq!(rejection.status(), 503);
    assert_eq!(rejection.message(), "too many messages, try again");
    assert!(
        error
            .to_string()
            .contains("Mailpit rejected the email with HTTP 503: too many messages, try again"),
        "{error}"
    );
}

#[tokio::test]
async fn an_answer_without_an_id_names_mailpit_and_the_variable() {
    let url = answering("200 OK", "<html>not Mailpit</html>").await;

    let error = send_to(url).await;

    let said = error.to_string();
    assert!(said.contains("took the email but answered without its ID"), "{said}");
    assert!(said.contains("MAILPIT_URL"), "{said}");
}

#[tokio::test]
async fn a_path_mailpit_does_not_serve_is_a_refusal_too() {
    // A wrong webroot in `MAILPIT_URL`: Mailpit answers 405, with no JSON.
    let url = format!("{}/no-such-webroot", mailpit_url().trim_end_matches('/'));
    let app = configure().with_envs([("MAILPIT_URL", url)]).create();

    let error = app
        .scope(async || {
            mail::to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();

    let rejection = error
        .downcast_ref::<Rejection>()
        .unwrap_or_else(|| panic!("a rejection: {error}"));
    assert_eq!(rejection.status(), 405);
    assert!(
        error
            .to_string()
            .starts_with("Mailpit rejected the email with HTTP 405"),
        "{error}"
    );
}

#[tokio::test]
async fn credentials_in_the_address_go_as_basic_auth_and_are_never_shown() {
    // Mailpit without auth takes the header and ignores it: the send succeeds, so the credentials left the URL.
    let url = mailpit_url().replacen("://", "://mail:hunter2@", 1);
    let app = configure().with_envs([("MAILPIT_URL", url)]).create();
    app.boot().await.unwrap();
    app.scope(async || {
        mail::to("taylor@example.com")
            .send(Message::new().subject("With credentials").text("Hi"))
            .await
    })
    .await
    .unwrap();

    let down = Mailpit::new("http://mail:hunter2@127.0.0.1:9");
    assert!(!format!("{down:?}").contains("hunter2"), "{down:?}");
    let app = configure().with_envs([("MAILPIT_URL", down.url.clone())]).create();
    let error = app
        .scope(async || {
            mail::to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();
    let said = format!("{error} {error:?}");
    assert!(!said.contains("hunter2"), "{said}");
    assert!(said.contains("http://***@127.0.0.1:9"), "{said}");

    let bad = Mailpit::new("ftp://mail:hunter2@mailpit");
    let said = bad.check("mailpit").unwrap_err().to_string();
    assert!(
        !said.contains("hunter2") && said.contains("ftp://***@mailpit"),
        "{said}"
    );
}

#[tokio::test]
async fn an_address_that_is_no_url_stops_the_start_and_names_the_variable() {
    for url in [
        "mailpit:8025",
        "ftp://mailpit",
        "http://",
        "http://:8025",
        "http://mailpit:8025/?page=2",
        "http://mailpit:8025/#inbox",
    ] {
        let app = configure().with_envs([("MAILPIT_URL", url)]).create();

        let error = app.boot().await.unwrap_err();

        assert!(error.to_string().contains("MAILPIT_URL"), "{url}: {error}");
    }
}

#[tokio::test]
async fn a_mailpit_mailer_behind_a_failover_is_checked_at_start() {
    let app = configure()
        .with_envs([("MAILPIT_URL", "mailpit:8025")])
        .with_config(|config, _| {
            config.mail.default = "resilient".into();
            config
                .mail
                .add_mailer("resilient", MailerConfig::failover(["log", "mailpit"]));
        })
        .create();

    let error = app.boot().await.unwrap_err();

    assert!(error.to_string().contains("MAILPIT_URL"), "{error}");
}

#[tokio::test]
async fn with_the_log_mailer_a_bad_address_waits_for_a_send_that_names_mailpit() {
    let app = configure()
        .with_envs([("MAIL_MAILER", "log"), ("MAILPIT_URL", "mailpit:8025")])
        .create();

    app.boot().await.unwrap();
    let error = app
        .scope(async || {
            mail::mailer("mailpit")
                .to("taylor@example.com")
                .send(Message::new().subject("Hello there").text("Hi"))
                .await
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("MAILPIT_URL"), "{error}");
}

#[tokio::test]
async fn the_mail_fake_records_instead_of_sending() {
    // An address nothing serves: were the fake to send, this would fail.
    let app = configure().with_envs([("MAILPIT_URL", "http://127.0.0.1:9")]).create();

    app.scope(async || {
        let mail = mail::fake();
        mail::to("taylor@example.com")
            .send(Message::new().subject("Faked").text("Hi"))
            .await?;

        mail.assert_sent_where::<Message>(|sent| sent.subject() == "Faked" && sent.has_to("taylor@example.com"));

        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[test]
fn an_unset_or_blank_variable_gives_mailpits_own_address() {
    for env in [
        Env::from_iter::<[(&str, &str); 0]>([]),
        Env::from_iter([("MAILPIT_URL", "  ")]),
    ] {
        let settings = Mailpit::from_env(&env);

        assert_eq!(settings.url, "http://127.0.0.1:8025");
        settings.check("mailpit").unwrap();
    }
}

#[test]
fn an_address_is_read_as_a_url() {
    for url in [
        "HTTP://Mailpit:8025/mail/",
        " https://mailpit.test ",
        "http://[::1]:8025",
    ] {
        Mailpit::new(url)
            .check("mailpit")
            .unwrap_or_else(|error| panic!("{url}: {error}"));
    }
}
