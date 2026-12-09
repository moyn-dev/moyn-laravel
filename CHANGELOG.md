# Changelog

Each crate's changes, newest first. The crates are below 1.0, so a minor release may change an API outright.

## Unreleased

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
