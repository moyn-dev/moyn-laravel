# Changelog

Each crate's changes, newest first. The crates are below 1.0, so a minor release may change an API outright.

## 0.5.0

Every crate takes `laravel-rust` 0.4 in place of 0.3. An application on the framework's 0.3 stays on our 0.4.0; one
on 0.4 takes this release.

### moyn-laravel-mcp

- The guard before the endpoint is the framework's `RequestGuard`, whose `user` takes `&mut Request` since 0.4. A
  guard handed to `McpServiceProvider::guard` changes its signature to match; the endpoint is unchanged.

### The other crates

- As in 0.4.0. None of the framework's other breaking changes (bracketed choices in `#[validate]`, `load_where` on
  models, the lowercase `Ulid`, `TypesenseEngine`'s new field) touched them.

## 0.4.0

`moyn-laravel-signin` hands back the provider's token and refreshes one; the other crates are as in 0.3.0.

### moyn-laravel-signin

- `arrival` replaces `identity`: the callback hands back an `Arrival`, the `Identity` and `Option<Token>`. GitHub's
  token is the one the framework's social login got; an OpenID Connect provider's is read from its token answer:
  access, refresh, expiry and scopes. `Token` is the framework's `laravel::auth::social::Token`, re-exported, so an
  application seals it as `Encrypted<Token>`.
- `redirect` takes an `Ask`: scopes beyond the provider's own, and parameters of the authorization address such as
  `access_type=offline`. `Ask::default()` asks for nothing more. A parameter the sign-in sets itself panics.
- `refresh(name, &token)`, stateless: a new token by the old one's refresh token, at GitHub's token endpoint (under
  `GITHUB_URL`) or the one discovery names. An answer without a refresh token, or without scopes, keeps the old ones.
  It waits 8 seconds at most.
- `Error::RefreshRefused` (401): the provider refused the refresh for good (`invalid_grant`, GitHub's
  `bad_refresh_token`), or the token holds no refresh token. A refresh that may pass fails as `Error::Provider`.
- The fake gives a token (`.token`), answers refreshes (`.refreshes`, `.refuses_refresh`, `.fails_refresh`) and
  counts them (`.refreshes_asked`); its redirect address carries the `Ask`.
- No shim: `identity` and the three-argument `redirect` are gone.

## 0.3.0

`moyn-laravel-live` joins, and `moyn-laravel-dev` gains a check; the other crates are as in 0.2.0.

### moyn-laravel-live

- New here, as it stood in our private repo. A live stream: numbered events stored in Postgres, read over a
  WebSocket from the last number a reader holds. It shares its listening connection with `-relay`, through
  `-listen`; with all three in this repository an application takes them at one commit.

### moyn-laravel-dev

- `check::versions` fails a `Cargo.lock` that holds a crate taken by git more than once: at two commits, or by git
  and by path. A copy from the registry beside it is left alone. Cargo builds each copy and their types differ, so a
  process then holds two of what it should hold once, such as `-listen`'s connection, without a word. An application
  whose lock has such a pair turns red on taking this release, and is told which crate and from where.

## 0.2.0

Four crates join, as they stood in our private repo; the other five are as in 0.1.2.

### moyn-laravel-inertia

- New here. Inertia pages from typed structs: one props struct per page with its TypeScript type, props worked out
  only when sent, and route helpers written from the router.

### moyn-laravel-relay

- New here. Hints to a user's devices: `pg_notify` in the saving transaction, ids only, and one server-sent event
  stream per device.

### moyn-laravel-listen

- New here. One Postgres `LISTEN` connection per process, which `-relay` is built on. It has no
  `ServiceProvider`.

### moyn-laravel-dev

- New here. `dev:setup`, `dev:front` and the checks an application runs as tests. It is how we set up our own apps,
  and expects `mise`, Docker, Postgres and Caddy.

### The repository

- CI runs a PostgreSQL service: the tests of `-listen` and `-relay` need one at `DATABASE_URL`.

## 0.1.2

Only `moyn-laravel-mcp` changed; the other crates are as in 0.1.1.

### moyn-laravel-mcp

- A tool can declare its answer: `Tool::answers::<R>()` names the type the route answers on success, and
  `tools/list` gives the tool an `outputSchema` derived from `R` as serde writes it (JSON Schema 2020-12, its
  `$defs` inside). A type serde may write as something other than an object (a list, a string, an `Option`, an
  enum with a unit variant) panics, as the protocol versions the endpoint speaks (2025-06-18, 2025-11-25) want an
  object; an enum whose every variant is written as an object, such as an untagged enum of structs, counts as one.
- A call of such a tool keeps the schema's promise: `structuredContent` only on success, none on a failure such as
  a refused policy or a validation error, and a success whose route answers no JSON object is marked as an error.
  Tools that declare no answer behave as before.
- `Tool::name`, `Tool::input_schema` and `Tool::output_schema` give an application what `tools/list` lists, for
  its own checks.

## 0.1.1

Only `moyn-laravel-mcp` changed; the other crates are as in 0.1.0.

### moyn-laravel-mcp

- The endpoint can be an OAuth protected resource (RFC 9728), as the MCP authorization spec asks.
  `McpServiceProvider::guard::<G>()` puts a request guard of the application's before the whole endpoint:
  `initialize`, `ping`, `tools/list` and notifications answer `401` too, unless the guard names who sends them.
  Every `401` the endpoint sends, its own or a route's, carries
  `WWW-Authenticate: Bearer resource_metadata="…", scope="mcp"`, and `error="invalid_token"` when a bearer token was
  sent. A guard's error that is not a `401` is the answer as it is.
- The metadata is served at `/.well-known/oauth-protected-resource` followed by the endpoint's path, and at
  `/.well-known/oauth-protected-resource` alone, to any origin. Its addresses come from `APP_URL`, never from a
  request's `Host`. `authorization_server` names the issuer (`APP_URL` unless set); `scope` the scope (`mcp`).
- `through(&request)` says through which endpoint a request came: the endpoint marks its own request before the
  guard runs, and each request it hands to a tool's route, so a guard can open a token meant for the endpoint
  alone only there.
- An application that sets neither `guard` nor `authorization_server` gets the endpoint as before.

## 0.1.0

The first public release: `moyn-laravel-signin`, `moyn-laravel-mcp`, `moyn-laravel-hooks`,
`moyn-laravel-mail-mailpit` and `moyn-laravel-mail-scaleway`, 0.1.0.

### moyn-laravel-hooks

- A post is taken once by `Post::key`, a SHA-256 of its body unless the source sets `Dedupe::Delivery`. The
  delivery header isn't covered by GitHub's signature, so a captured post could come back under a new id.
- Each source has its own route, body limit (`Source::max_bytes`, 1 MiB unless set) and rate limit
  (`Source::per_minute`, 120 a minute unless set). Before: 25 MiB and 600 a minute, shared by every source.
- The doors' prefix is settable with `HooksServiceProvider::path`.
- The `testing` module comes only with the `testing` feature.

### moyn-laravel-signin

- `fake()` comes only with the `testing` feature.

### moyn-laravel-mcp

- The crate docs say what answers without sign-in and what the `Origin` check does and does not stop.
