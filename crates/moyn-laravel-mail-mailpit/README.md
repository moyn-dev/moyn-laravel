# moyn-laravel-mail-mailpit

A mail transport that hands each email to [Mailpit](https://mailpit.axllent.org), for Laravel for Rust applications
(`laravel-rust` 0.3). Mailpit catches email and shows it in a web inbox; nothing reaches a real mailbox. The
transport sends each email with one call to Mailpit's `POST /api/v1/send`, through the framework's HTTP client, the way
the framework's own Resend transport does.

Use it where email should be seen but not delivered: on a developer's machine, in CI, and on a demo install.

## Adding it to an application

Add the crate, and register its provider in `src/app.rs`:

```rust
use laravel::Application;

Application::configure()
    .with_providers(|providers| {
        providers.add(moyn_laravel_mail_mailpit::MailpitServiceProvider);
    })
```

The provider registers the `mailpit` driver and adds a mailer of that name. Select it, and say where Mailpit is, in
`.env`:

```ini
MAIL_MAILER=mailpit
MAIL_FROM_ADDRESS=hello@example.com
MAILPIT_URL=http://127.0.0.1:8025
```

| Variable | Sets | Default |
| --- | --- | --- |
| `MAILPIT_URL` | Mailpit's address: the origin of its web UI and API, with its webroot if it has one. A `user:password@` in it goes as basic authentication, for a Mailpit started with `--ui-auth-file`; errors and `Debug` show it as `***` | `http://127.0.0.1:8025`, where Mailpit listens when started with no options |

Start a Mailpit to match:

```sh
docker run -d --rm --name mailpit -p 127.0.0.1:8025:8025 axllent/mailpit:v1.34.1
```

and open `http://127.0.0.1:8025` to read what the application sent.

When the default mailer sends through Mailpit, itself or by failing over, an address that is not an `http` or
`https` URL with a host, or that has a query or a fragment, stops the application at start, with a message that names
`MAILPIT_URL`. Whether Mailpit
answers is not checked at start, since it may come up after the application. A Mailpit mailer that only a send names,
as `mail::mailer("mailpit")`, is checked on its first send.

A second Mailpit mailer, or one built in code, is a `Mailpit`:

```rust
use moyn_laravel_mail_mailpit::Mailpit;

Application::configure()
    .with_config(|config, _env| {
        config.mail.add_mailer("inbox", Mailpit::new("http://mailpit:8025"));
    })
```

## What it sends

Mailpit's send API takes every part of an email the framework has. Only a blind copy's name is lost:

| Email | Mailpit |
| --- | --- |
| sender, `to`, `cc`, `reply_to` | `From`, `To`, `Cc`, `ReplyTo`, each `{ Email, Name }` |
| `bcc` | `Bcc`, addresses only: the API takes no name for a blind copy |
| subject, text, HTML | `Subject`, `Text`, `HTML` |
| attachments | `Attachments`, each `{ Filename, ContentType, Content }` with the content in base64. A URL attachment is downloaded first, since Mailpit fetches nothing |
| inline images (`embed`) | `Attachments` with their `ContentID`. Without HTML to show them in, they become plain attachments, as in the framework's own MIME |
| headers | `Headers` |
| the email's ID | a `Message-ID` header, `<id@sender's domain>`, as the framework's own MIME has it, so a retry keeps it |
| tags | `Tags`, each written `name=value`; Mailpit shows it as `name value` |

The returned message ID is Mailpit's ID for the stored message: `GET /api/v1/message/{id}` reads it back.

## Failures

- **Mailpit is down, or not at that address.** The send fails with "couldn't reach Mailpit at `<url>`: is it running,
  and is `MAILPIT_URL` its address?", and the HTTP client's error beneath it. A queued email retries, as with any
  connection failure.
- **Mailpit refuses the email.** A `Rejection` carries the status and Mailpit's own message: `400` for an address or
  a header it can't read (the framework checks both first, so this is rare), `413` for an email over its size limit (50 MB unless `--max-message-size` says otherwise), `503` when
  too many arrive at once, `405` when `MAILPIT_URL` names a path Mailpit doesn't serve. Its source is the HTTP
  client's error for the response, so a queued email fails for good on a 4xx other than 408, 409 or 429, and retries
  on the rest, as with the framework's transports.

- **Something else answers.** A success without Mailpit's ID fails with "Mailpit at `<url>` took the email but
  answered without its ID: is `MAILPIT_URL` Mailpit's address?".

Each request may take ten seconds; `Mailpit::timeout` changes that.

## Tests

`mail::fake()` works as with any mailer: it records the email and sends nothing, so an application's tests need no
Mailpit.

This crate's own tests send to a real Mailpit at `MAILPIT_URL` (`http://127.0.0.1:8025` when unset) and read back
through its API what it stored: every field above, an attachment's bytes, an inline image, a Mailpit that is down,
a wrong webroot, and credentials in the address. Answers a real Mailpit gives only under load come from a stand-in
server in the test. Start one as above before `cargo test`; CI runs it as a service.

## Why this crate, and why HTTP

What we looked for first, on 9 December 2026:

- **The framework.** Laravel for Rust 0.3.0, its newest version, ships the mailers `log`, Resend, SES and failover.
  Its `docs/mail.md` says it bundles no SMTP transport and that an application or package may write one; its
  repository has none either.
- **crates.io.** No Mailpit transport for the framework. `smtp-for-laravel` 0.1.0 (Teneo, an SMTP relay's vendor) is
  a sound SMTP transport over lettre, but it depends on `laravel-rust` 0.1.4, which our 0.3.0 apps can't take.
  `mailpit_client` is a client for Mailpit's API, not a mail transport.
- **Our own crates and template.** `moyn-laravel-mail-scaleway` is the one transport of ours; it is the model for
  this one. The template and the apps used the `log` mailer.

Mailpit takes mail by SMTP and by `POST /api/v1/send`. The send API won:

- It takes every part of the framework's `Email` as a field, cc, bcc, reply-to, headers, attachments, inline images
  and tags, so the transport needs no MIME of its own and no SMTP client: the framework's HTTP client is enough, and
  nothing new compiles.
- It answers with the stored message's ID and, on a refusal, a status and a message in JSON, which a test can read
  and an error can quote. SMTP would give a reply code and no ID.
- It is plain HTTP on the port Mailpit's inbox already serves, so a cluster needs one Service and one port, and a
  network rule can say who may send.

What SMTP would have given and HTTP does not: the same transport for a real SMTP server later. That is a separate
transport when we need one; for a real provider we have Scaleway.
