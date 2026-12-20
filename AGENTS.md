# moyn-laravel

Building blocks for Laravel for Rust applications, a crate each; see [README.md](README.md).

- **Clean cuts over compatibility.** The crates are young and below 1.0: when a better shape is clear, change the
  API outright and say so in [CHANGELOG.md](CHANGELOG.md). No shims and no deprecated paths kept for old callers.
- **The framework's own way first.** Write a part of our own only where Laravel for Rust has none. Each crate
  depends on `laravel-rust` 0.4 with default features off, and has a `ServiceProvider`; `-listen` has none, as
  a part other crates build on (`docs/packages.md` in the
  framework's docs).
- **A package can't register the session guard**; it brings guard types, and the application registers them.
- **Test fakes sit behind a `testing` feature**, so a production build never compiles them.
- The checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. The Mailpit
  transport's tests need Mailpit at `MAILPIT_URL`; the tests of `-listen`, `-relay` and `-live` need PostgreSQL at
  `DATABASE_URL`, and one of `-dev` is skipped without it.
