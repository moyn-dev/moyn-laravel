# moyn-laravel-mail-scaleway

A mail transport for [Scaleway's Transactional Email](https://www.scaleway.com/en/transactional-email-tem/), for
Laravel for Rust applications (`laravel-rust` 0.3). It sends each email with one call to the API's
`POST /transactional-email/v1alpha1/regions/{region}/emails`, through the framework's HTTP client, the way the
framework's own Resend transport does.

## Adding it to an application

Add the crate, and register its provider in `src/app.rs`:

```rust
use laravel::Application;

Application::configure()
    .with_providers(|providers| {
        providers.add(moyn_laravel_mail_scaleway::ScalewayServiceProvider);
    })
```

The provider registers the `scaleway` driver and adds a mailer of that name. Select it and give it its values in
`.env`:

```ini
MAIL_MAILER=scaleway
MAIL_FROM_ADDRESS=hello@mail.example.com
SCALEWAY_SECRET_KEY=...
SCALEWAY_PROJECT_ID=...
```

| Variable | Sets | Default |
| --- | --- | --- |
| `SCALEWAY_SECRET_KEY` | The secret key of an API key that may send email in the Project, sent as `X-Auth-Token` | none |
| `SCALEWAY_PROJECT_ID` | The Project whose verified domains send the email | none |
| `SCALEWAY_REGION` | The region | `fr-par`, the one region the service runs in |

When the default mailer sends through Scaleway, itself or by failing over, an empty key, Project or region stops the
application at start with a message that names the variable. A Scaleway mailer that only a send names, as
`mail::mailer("scaleway")`, is checked on its first send. So an application may keep `MAIL_MAILER=log` in development
without any Scaleway values.

A second Scaleway mailer, or one built in code, is a `Scaleway`:

```rust
use moyn_laravel_mail_scaleway::Scaleway;

Application::configure()
    .with_config(|config, env| {
        config.mail.add_mailer(
            "marketing",
            Scaleway::new(env.require::<String>("SCALEWAY_MARKETING_KEY"), "project-uuid"),
        );
    })
```

## What it sends

| Email | Scaleway |
| --- | --- |
| sender, `to`, `cc`, `bcc` | `from`, `to`, `cc`, `bcc`, each `{ email, name }` |
| subject, text, HTML | `subject`, `text`, `html` |
| attachments | `attachments`, each `{ name, type, content }` with the content in base64 |
| `reply_to` | a `Reply-To` header: the API has no field of its own for it; a `Reply-To` header the message sets wins |
| headers | `additional_headers`, each `{ key, value }` |
| tags | nothing: the API has no tags, so they are left out |
| inline images (`embed`) | refused before the request: the API can't send them. The framework gives a package no way to mark that refusal final, so a queued email tries it three times |

The returned message ID is the `message_id` Scaleway gives the email.

Scaleway's limits apply as it sets them: by default 10 recipients and 10 attachments an email, 2 MB an email with its
attachments, a list of allowed attachment types, and 10,000 emails a month. Each recipient counts as one email. The
API has no idempotency key, so a retry after a request that timed out once Scaleway had the email can send it twice.

## Failures

A refusal is a `Rejection`, whose `failure()` says what went wrong, read from the answer's status and its `type`:

| `Failure` | When |
| --- | --- |
| `Key` | `401`, or `denied_authentication`: Scaleway doesn't know the key |
| `SenderDomain` | a 4xx whose body names a domain and points at `from`, or at no recipient's field: the sender's domain isn't verified in the Project. Scaleway documents no error of its own for this, so it is read from the body |
| `Permission` | another `403`, or `permissions_denied`: the key may not send in the Project |
| `Quota` | `429`, or `quotas_exceeded` |
| `Invalid` | another `400` or `422`; the message names each field Scaleway named |
| `Other` | anything else, such as an outage |

The HTTP client's error for the response is the rejection's source, so a queued email fails for good on a 4xx other
than 408, 409 or 429, and retries on the rest, as with the framework's transports. A used-up quota
answered with a 4xx other than 429 fails for good too: a monthly quota doesn't come back within the queue's tries,
which span about a minute.

## What Scaleway needs

- A Project, and in it a domain added to Transactional Email and verified: its SPF, DKIM and MX records, and DMARC.
  The sender's address must be at exactly that domain.
- An API key, ideally of an IAM application whose policy may only send transactional email in that Project. Its
  secret key is `SCALEWAY_SECRET_KEY`.

## Tests

The tests run the transport against a fake Scaleway on a local port; none reaches Scaleway or sends mail.
