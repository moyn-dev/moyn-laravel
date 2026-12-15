# moyn-laravel

Building blocks for [Laravel for Rust](https://crates.io/crates/laravel-rust) applications, a crate each. We built
them for our own apps at moyn labs and share them as they are.

Not affiliated with or endorsed by Laravel Holdings Inc.

The crates at a glance: [laravel.moyn.dev](https://laravel.moyn.dev) (its files are in [`site/`](site)).

## The crates

| Crate | What it does |
| --- | --- |
| [`moyn-laravel-signin`](crates/moyn-laravel-signin) | Sign-in by OpenID Connect, a provider configured by its issuer (discovery, PKCE, state, nonce, the ID token checked against the issuer's keys), and by GitHub through the framework's social login. Hands the application a checked identity; who may come in stays the application's rule. |
| [`moyn-laravel-mcp`](crates/moyn-laravel-mcp) | A stateless MCP endpoint whose tools are the application's own routes. Each tool's schema comes from the route's input struct (`schemars`), and each call goes through the real router, so the route's guard and policies run. |
| [`moyn-laravel-hooks`](crates/moyn-laravel-hooks) | A signed door per source, `POST /hooks/{source}`: the raw body checked against the source's signature (HMAC-SHA256; GitHub's `X-Hub-Signature-256`) in constant time, limits per source, and a proven post handed to the application, which takes each post once. |
| [`moyn-laravel-mail-mailpit`](crates/moyn-laravel-mail-mailpit) | A mail transport that hands each email to [Mailpit](https://mailpit.axllent.org) through its HTTP send API, every part kept. For development, CI and demo installs. |
| [`moyn-laravel-mail-scaleway`](crates/moyn-laravel-mail-scaleway) | A mail transport for Scaleway's Transactional Email, with Scaleway's refusals told apart: a bad key, a missing right, an unverified sender domain, a quota, an invalid field. |
| [`moyn-laravel-inertia`](crates/moyn-laravel-inertia) | Inertia pages from typed structs: one props struct per page with its TypeScript type, props worked out only when sent (`lazy`, `once`, `defer`, `optional`), and route helpers written from the router. |
| [`moyn-laravel-live`](crates/moyn-laravel-live) | A live stream: numbered events the server adds inside its transaction, read over a WebSocket by a ticket, replayed from a reader's last number, with who is here; fanned out across servers by Postgres `LISTEN`/`NOTIFY`. |
| [`moyn-laravel-relay`](crates/moyn-laravel-relay) | Hints to a user's devices without a WebSocket server or a queue: `pg_notify` in the saving transaction, ids only, and one server-sent event stream per device for every hint of its user. |
| [`moyn-laravel-listen`](crates/moyn-laravel-listen) | One Postgres `LISTEN` connection per process, shared by the crates that need to hear `NOTIFY`, read from `DATABASE_URL` with TLS as the framework's pool reads it, and dialled again after a loss. |
| [`moyn-laravel-dev`](crates/moyn-laravel-dev) | A local install from a fresh checkout (`dev:setup`), an HTTPS front per checkout (`dev:front`), and checks an application runs as tests. How we set up our own apps: opinionated. |

Each crate depends on `laravel-rust` 0.3 with default features off, and has a `ServiceProvider`; `-listen` has none,
as a part other crates build on.

## Using a crate

The crates are not on crates.io yet. Depend on one by git tag:

```toml
[dependencies]
moyn-laravel-signin = { git = "https://github.com/moyn-dev/moyn-laravel", tag = "v0.3.0" }

[dev-dependencies]
# The test fakes of -signin and -hooks come with their `testing` feature, never in a production build.
moyn-laravel-signin = { git = "https://github.com/moyn-dev/moyn-laravel", tag = "v0.3.0", features = ["testing"] }
```

Each crate's README, or its crate docs, says how to wire it in.

## Behind a proxy

`moyn-laravel-hooks` limits posts by the client's address, which it reads from the framework's `Request::ip()`.
Behind a load balancer or reverse proxy, set the framework's trusted proxies
(`MiddlewareConfig::trust_proxies`) to the proxy's addresses, or every client looks like the proxy and shares one
limit. Trust no more than your own proxies: a client can write any `X-Forwarded-For` it likes.

## Support

We built these crates for our own apps. Issues are welcome; we take no pull requests (see
[CONTRIBUTING.md](CONTRIBUTING.md)). There is no SLA. Report a security flaw privately, as
[SECURITY.md](SECURITY.md) says.

## Working on the crates

The Mailpit transport's tests need Mailpit at `MAILPIT_URL` (`http://127.0.0.1:8025` when unset); no test needs a
database:

```sh
docker run -d --rm --name mailpit -p 127.0.0.1:8025:8025 axllent/mailpit:v1.34.1
cargo test
cargo clippy --all-targets -- -D warnings
```

`mise run check` runs what CI runs.

## Licence

MIT, see [LICENSE](LICENSE).
