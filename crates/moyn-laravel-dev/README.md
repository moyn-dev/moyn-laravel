# moyn-laravel-dev

A local install from a fresh checkout, for Laravel for Rust applications (`laravel-rust` 0.3): one command that makes
a checkout run, an HTTPS front per checkout, and checks an application runs as tests.

This crate is how we set up and hold our own apps. It is opinionated: it expects `mise`, Docker, Postgres and, for
HTTPS, Caddy. Take it whole, or read it for ideas.

## Adding it to an application

The application says what is its own in one `Dev`:

```rust
use laravel::Application;
use moyn_laravel_dev::{Dev, DevServiceProvider};

const DEV: Dev = Dev {
    name: "shop",              // the main clone is shop.localhost
    database: "shop",          // a worktree's is shop_<checkout>
    port: 8000,                // a worktree's is offset by 1 to 899, from its name
    vite_port: 5173,           // offset the same way
    postgres_port: 54329,      // the container setup starts when nothing answers
    way_in: "dev:sign-in",     // the app's own command, run last, which prints how to sign in
};

Application::configure()
    .with_providers(|providers| {
        providers.add(DevServiceProvider::new(DEV));
    })
```

The provider brings two commands. On a local install it also trusts loopback's `X-Forwarded-*` headers, so links and
OAuth callbacks say `https` behind the front.

## `dev:setup`

Makes this checkout run, and is safe to run again: each step looks before it acts.

1. `.env` from `.env.example`, with a name, ports and a database of this checkout's own.
2. An application key, if there is none.
3. Postgres: the one that answers at `DATABASE_URL`, else a Docker container it starts, from the image `mise.toml`
   names as `POSTGRES_IMAGE`.
4. The database, migrations and the seed.
5. The application's `way_in` command.

It runs only where `.env` says `APP_ENV=local`, since it migrates and seeds. `--fresh` drops every table and starts
the database over.

Each checkout of an application is told apart by its folder's name, so a main clone and several git worktrees run
side by side, each with its own port, database and `.env`.

## `dev:front`

Puts the checkout behind one Caddy at `https://<checkout>.<app>.localhost`, with Vite at `vite.` before it. One Caddy
serves every app and checkout on the machine, from a site file each, and keeps running after the app stops. Plain
`http://localhost:<port>` works without it.

The command prints only shell lines for a `mise` task to evaluate. When Caddy is missing or its certificate is not
trusted it prints none and exits 1, and the app stays on plain HTTP.

## The checks

Rules the compiler does not hold, as helpers an application calls from a test, one line each:

```rust
use moyn_laravel_dev::check;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn versions() { check::versions(ROOT).assert(); }

#[test]
fn build_folder() { check::build_folder_per_checkout(ROOT).assert(); }

#[test]
fn layers() { check::layers(ROOT, MODULES).assert(); }
```

Each reads files, and names every fault it finds with what would fix it. `versions` also asks `cargo metadata`,
offline, for what the lock file holds.

- **`versions`**: every version is named in one place, exactly, and nothing else differs. Tools in `mise.toml`;
  the Postgres image in `mise.toml` and CI alike; crates in `Cargo.toml` in step with `Cargo.lock`, `laravel-rust`
  pinned with `=`, a git dependency at a `rev`, and no crate taken by git in the lock file twice (cargo builds
  both, and a process then holds two of what it should hold one of); npm packages exact and in step with the lock file; CI actions at a
  tag or a commit; the starter's agent skills as the starter has them at the pinned tag.
- **`build_folder_per_checkout`**: Cargo's `build-dir` gives each checkout a folder of its own. One folder for
  several checkouts hands one checkout another's binary, and with it another's `.env`.
- **`layers`**: in a crate with a folder per module under `src/`, a module names only the modules below it, and only
  through their `mod.rs`.

## Tests

One test needs a PostgreSQL server at `DATABASE_URL` and is skipped without it.
