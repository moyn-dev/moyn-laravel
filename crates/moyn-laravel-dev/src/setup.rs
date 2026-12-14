//! `dev:setup`: from a fresh checkout to a running install. Safe to run again: each step looks before it acts.

use std::path::{Path, PathBuf};
use std::time::Duration;

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::process;
use tokio_postgres::{Client, NoTls};

use crate::Dev;
use crate::env::{env_value, with_env_value};
use crate::front::{ADMIN, caddy_trusted};
use crate::local::{self, Local};

/// The variables setup writes, which a child it starts must read from `.env`, not from this process.
const MANAGED: &[&str] = &[
    "DEV_NAME",
    "APP_KEY",
    "APP_URL",
    "DATABASE_URL",
    "SERVER_PORT",
    "DEV_VITE_PORT",
    "REVERB_APP_KEY",
    "REVERB_APP_SECRET",
    "REVERB_PORT",
];

/// Make this checkout run: `.env`, its key, Postgres, the database, migrations, the seed, and a way in.
#[command("dev:setup")]
pub async fn setup(
    /// Start the database over: every table dropped, migrated and seeded again.
    #[arg(long)]
    fresh: bool,
    console: &mut Console,
    dev: Inject<Dev>,
) -> laravel::Result<u8> {
    let base = laravel::config().app.base_path.clone();
    let local = Local::of(&dev, &base);
    // Look before writing: a `.env` that is there and not local is left as it is.
    let found = match tokio::fs::read_to_string(base.join(".env")).await {
        Ok(env) => Some(env),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if found
        .as_deref()
        .is_some_and(|env| env_value(env, "APP_ENV").as_deref() != Some("local"))
    {
        console.error("dev:setup migrates and seeds a database: it runs only where .env says APP_ENV=local.");
        return Ok(1);
    }
    let kept = found.is_some();
    let env = env_file(&base, found, &dev, &local).await?;
    if env_value(&env, "APP_ENV").as_deref() != Some("local") {
        console.error(".env.example does not say APP_ENV=local: dev:setup runs only on a local install.");
        return Ok(1);
    }
    if env_value(&env, "APP_KEY").unwrap_or_default().is_empty() {
        child(&base, &["key:generate"]).await?;
    }
    let env = tokio::fs::read_to_string(base.join(".env")).await?;
    let url = env_value(&env, "DATABASE_URL").unwrap_or_default();
    let server = match database(&url, &base, &dev, console).await {
        Ok(server) => server,
        Err(problem) => {
            console.error(problem);
            return Ok(1);
        }
    };
    console.info(format!(
        "Database {} on {server}{}.",
        shown(&url),
        if kept {
            ", as the .env already here names it"
        } else {
            ""
        }
    ));
    let found = match state(&url).await {
        Ok(State::Unrecorded(problem)) if !fresh => {
            console.error(problem);
            return Ok(1);
        }
        Ok(state) => state,
        Err(problem) => {
            console.error(format!("Could not look into {}: {problem}", shown(&url)));
            return Ok(1);
        }
    };

    let migrate = if fresh { "migrate:fresh" } else { "migrate" };
    if child(&base, &[migrate, "--force"]).await.is_err() {
        console.error(format!(
            "`{migrate}` failed on {}. If that database holds tables of an older install, `mise run reset` drops every \
             table in it and starts over (its data goes); or name another database in .env. Setup dropped nothing.",
            shown(&url)
        ));
        return Ok(1);
    }
    // A seeder may make the same rows again, so only a database setup just made, or started over, is seeded.
    if fresh || found != State::Recorded {
        child(&base, &["db:seed", "--force"]).await?;
    } else {
        console.info("Seeded before; `mise run reset` starts the database over.");
    }

    let app_url = env_value(&env, "APP_URL").unwrap_or_default();
    console.success(format!("{} is set up, at {app_url}.", local.name));
    child(&base, &[dev.way_in]).await?;
    console.line(format!(
        "Then `mise run dev`: {app_url}, and https://{} through Caddy.",
        local.host
    ));
    if !caddy_trusted().await {
        console.line(format!(
            "Once, for HTTPS: after `mise run dev` started, `mise exec -- caddy trust --address {ADMIN}` (it asks for \
             your password)."
        ));
    }

    Ok(0)
}

/// `.env`, made from `.env.example` when missing with this checkout's port and database; an existing one keeps its
/// values and gains only what it lacks.
async fn env_file(base: &Path, found: Option<String>, dev: &Dev, local: &Local) -> laravel::Result<String> {
    let path = base.join(".env");
    let mut env = match found {
        Some(env) => env,
        None => {
            let example = tokio::fs::read_to_string(base.join(".env.example")).await?;
            let env = with_env_value(&example, "APP_URL", &format!("http://localhost:{}", local.port));
            // A Postgres the environment names (as CI's) wins over the container of ours; the database is ours.
            let server = std::env::var("DATABASE_URL")
                .ok()
                .and_then(|url| url.rsplit_once('/').map(|(server, _)| server.to_owned()))
                .unwrap_or_else(|| format!("postgres://postgres@127.0.0.1:{}", dev.postgres_port));
            with_env_value(&env, "DATABASE_URL", &format!("{server}/{}", local.database))
        }
    };
    let mut values = vec![
        ("DEV_NAME", local.name.clone()),
        ("SERVER_PORT", local.port.to_string()),
        ("DEV_VITE_PORT", local.vite_port.to_string()),
    ];
    // Broadcasts through the relay (moyn-laravel-relay) post to the app itself: a key and secret of this checkout's
    // own, and its port.
    if env_value(&env, "BROADCAST_CONNECTION").as_deref() == Some("reverb") {
        values.extend([
            ("REVERB_APP_KEY", laravel::str::random(32).to_lowercase()),
            ("REVERB_APP_SECRET", laravel::str::random(48)),
            ("REVERB_PORT", local.port.to_string()),
        ]);
    }
    for (key, value) in values {
        if env_value(&env, key).is_none_or(|value| value.is_empty()) {
            env = with_env_value(&env, key, &value);
        }
    }
    tokio::fs::write(&path, &env).await?;

    Ok(env)
}

/// The database at `url`, made when missing; Postgres in a container of ours when nothing answers and the URL is
/// ours. Gives which server it is, or what is wrong and what would fix it.
async fn database(url: &str, base: &Path, dev: &Dev, console: &mut Console) -> Result<String, String> {
    let (server, name) = url
        .rsplit_once('/')
        .ok_or_else(|| format!("DATABASE_URL `{}` names no database.", shown(url)))?;
    let admin = format!("{server}/postgres");
    if connect(&admin).await.is_err() {
        if !is_ours(server, dev.postgres_port) {
            return Err(format!(
                "Nothing answers at {}. Start that Postgres, or remove DATABASE_URL from .env and run setup again: it \
                 then starts one of its own in Docker.",
                shown(server)
            ));
        }
        let container = container(base);
        console.info(format!(
            "Starting Postgres in Docker ({container}, port {})...",
            dev.postgres_port
        ));
        start_postgres(&container, dev.postgres_port, base).await?;
        let mut answered = false;
        for _ in 0..60 {
            if connect(&admin).await.is_ok() {
                answered = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if !answered {
            return Err(format!("Postgres in {container} did not answer within 30 s."));
        }
    }
    let connection = connect(&admin).await?;
    create_database(&connection, name).await?;
    let publisher = if is_ours(server, dev.postgres_port) {
        publisher(dev.postgres_port).await
    } else {
        None
    };
    Ok(match publisher {
        Some(name) => format!("Postgres in Docker, container {name}"),
        None => format!("a Postgres setup did not start ({})", shown(server)),
    })
}

/// What the database holds before migrating.
#[derive(Debug, PartialEq, Eq)]
enum State {
    /// No table, or none but an empty `migrations`: setup made it, or nothing ran yet.
    Empty,
    /// Migrations recorded: an install of this app.
    Recorded,
    /// Tables that no migration recorded, an older install likely; what to do about them.
    Unrecorded(String),
}

/// Look at the database before migrating. Never drops a table; says what does.
async fn state(url: &str) -> Result<State, String> {
    let connection = connect(url).await?;
    let tables: Vec<String> = connection
        .query(
            "SELECT table_name::text FROM information_schema.tables \
             WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' ORDER BY 1",
            &[],
        )
        .await
        .map_err(|error| error.to_string())?
        .iter()
        .map(|row| row.try_get::<_, String>(0).map_err(|error| error.to_string()))
        .collect::<Result<_, _>>()?;
    let recorded = if tables.iter().any(|t| t == "migrations") {
        connection
            .query_one("SELECT count(*) FROM migrations", &[])
            .await
            .and_then(|row| row.try_get::<_, i64>(0))
            .map_err(|error| error.to_string())?
    } else {
        0
    };
    if recorded > 0 {
        return Ok(State::Recorded);
    }
    let others: Vec<&str> = tables
        .iter()
        .map(String::as_str)
        .filter(|t| *t != "migrations")
        .collect();
    if others.is_empty() {
        return Ok(State::Empty);
    }
    let listed = others.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    let more = if others.len() > 5 { ", …" } else { "" };
    Ok(State::Unrecorded(format!(
        "{} holds {} table(s) ({listed}{more}) that no migration recorded: an older install, likely. \
         `mise run reset` drops every table in it and starts over (its data goes); or name another database in .env. \
         Setup dropped nothing.",
        shown(url),
        others.len()
    )))
}

/// A connection of its own to `url`, outside the app's pool: setup runs before the database it names is there.
async fn connect(url: &str) -> Result<Client, String> {
    let (client, connection) = tokio_postgres::connect(url, NoTls)
        .await
        .map_err(|error| error.to_string())?;
    tokio::spawn(connection);

    Ok(client)
}

/// Make the database `name` unless it is there.
async fn create_database(connection: &Client, name: &str) -> Result<(), String> {
    let quoted = quoted(name)?;
    let exists = connection
        .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&name])
        .await
        .map_err(|error| error.to_string())?
        .is_some();
    if !exists {
        connection
            .batch_execute(&format!("CREATE DATABASE {quoted}"))
            .await
            .map_err(|error| error.to_string())?;
    }

    Ok(())
}

/// A database name of letters, digits and `_`, quoted for SQL, since one may start with a digit (`3d_shop`).
///
fn quoted(name: &str) -> Result<String, String> {
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(format!("\"{name}\""))
    } else {
        Err(format!("The database name `{name}` must be letters, digits and `_`."))
    }
}

/// The container is named after the main clone, as `git worktree list` gives it: one for every checkout of an app,
/// a database each.
fn container(base: &Path) -> String {
    format!("{}-pg", local::main_clone_or_folder(base))
}

/// The container that publishes `port`, which may be another app's or an older one's that holds the port.
async fn publisher(port: u16) -> Option<String> {
    let filter = format!("publish={port}");
    let out = process::run(["docker", "ps", "--filter", &filter, "--format", "{{.Names}}"])
        .await
        .ok()?;
    let name = out.output().lines().next()?.trim().to_owned();
    (out.successful() && !name.is_empty()).then_some(name)
}

/// Whether the server is the container of ours: on this machine, at the app's port.
fn is_ours(server: &str, port: u16) -> bool {
    let host = server.rsplit_once('@').map_or(server, |(_, host)| host);
    let host = host
        .trim_start_matches("postgres://")
        .trim_start_matches("postgresql://");
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// A database URL as it may be shown: without a password.
fn shown(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    match rest.rsplit_once('@') {
        Some((userinfo, host)) => {
            let user = userinfo.split(':').next().unwrap_or_default();
            format!("{scheme}://{user}@{host}")
        }
        None => url.to_owned(),
    }
}

/// The container's `/dev/shm`.
const SHM_SIZE: &str = "1g";

async fn start_postgres(container: &str, port: u16, base: &Path) -> Result<(), String> {
    let started = process::run(["docker", "start", container]).await;
    if started.as_ref().is_ok_and(process::ProcessResult::successful) {
        return Ok(());
    }
    let published = format!("127.0.0.1:{port}:5432");
    let data = format!("{container}-data:/var/lib/postgresql");
    let run = process::run([
        "docker",
        "run",
        "-d",
        "--name",
        container,
        "-p",
        &published,
        // The databases in a volume named for the container, kept when the container is made anew.
        "-v",
        &data,
        // Postgres keeps its shared statistics in /dev/shm, an entry per table of every database: Docker's 64 MB fill
        // once several checkouts and their tests' databases are there ("No space left on device").
        "--shm-size",
        SHM_SIZE,
        "-e",
        "POSTGRES_HOST_AUTH_METHOD=trust",
        &postgres_image(base),
        "-c",
        "max_locks_per_transaction=512",
        // Nothing here is synced to the disk: the data is seeded or made by tests, and a machine that crashes costs
        // a `dev:setup --fresh`. Synced, every `CREATE DATABASE` and `DROP DATABASE` of a test waits for a checkpoint
        // that goes to the disk through Docker, and the tests of several checkouts stand in one queue for it: a test
        // with a database of its own took 228 s, and takes 1.3 s without.
        "-c",
        "fsync=off",
        "-c",
        "synchronous_commit=off",
        "-c",
        "full_page_writes=off",
    ])
    .await
    .map_err(|_| "Docker is not installed or not running; start it, or set DATABASE_URL in .env.".to_owned())?;
    if run.successful() {
        Ok(())
    } else {
        Err(format!(
            "Docker could not start Postgres: {}",
            run.error_output().trim()
        ))
    }
}

/// Runs this binary's `args` in `base`, reading `.env` afresh: a child must not see the values this process
/// started with.
async fn child(base: &Path, args: &[&str]) -> laravel::Result<()> {
    let exe: PathBuf = std::env::current_exe()?;
    let mut command = tokio::process::Command::new(exe);
    command.args(args).current_dir(base);
    for key in MANAGED {
        command.env_remove(key);
    }
    let status = command.status().await?;
    if !status.success() {
        return Err(laravel::Error::msg(format!("`{}` failed.", args.join(" "))));
    }

    Ok(())
}

/// The Postgres image, as `mise.toml` names it once: from the environment under mise, else from the file itself.
fn postgres_image(base: &Path) -> String {
    if let Ok(image) = std::env::var("POSTGRES_IMAGE") {
        return image;
    }
    let mise = std::fs::read_to_string(base.join("mise.toml")).unwrap_or_default();
    crate::check::postgres_image_in(&mise).unwrap_or_else(|| "postgres".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_on_this_machine_at_the_apps_port_is_ours() {
        assert!(is_ours("postgres://postgres@127.0.0.1:55432", 55432));
        assert!(is_ours("postgres://localhost:55432", 55432));
        assert!(!is_ours("postgres://postgres@db.example.com:55432", 55432));
        assert!(!is_ours("postgres://postgres@127.0.0.1:5432", 55432));
    }

    #[test]
    fn a_password_is_never_shown() {
        assert_eq!(
            shown("postgres://postgres:secret@127.0.0.1:5432/x"),
            "postgres://postgres@127.0.0.1:5432/x"
        );
        assert_eq!(
            shown("postgres://postgres@127.0.0.1/x"),
            "postgres://postgres@127.0.0.1/x"
        );
    }

    #[test]
    fn a_plain_name_is_quoted_and_anything_else_refused() {
        assert_eq!(quoted("3d_shop").as_deref(), Ok("\"3d_shop\""));
        assert!(quoted("a;DROP").is_err());
        assert!(quoted("").is_err());
    }

    /// Needs Postgres at `DATABASE_URL`, with the right to make databases, as CI gives.
    #[tokio::test]
    async fn a_database_whose_name_starts_with_a_digit_is_made_once() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            return;
        };
        let (server, _) = url.rsplit_once('/').unwrap();
        let connection = connect(&format!("{server}/postgres")).await.unwrap();
        let name = format!("7dev_{}", std::process::id());
        create_database(&connection, &name).await.unwrap();
        create_database(&connection, &name).await.unwrap();

        let url = format!("{server}/{name}");
        assert_eq!(state(&url).await, Ok(State::Empty), "an empty database is fine");
        let db = connect(&url).await.unwrap();
        db.batch_execute("CREATE TABLE accounts (id bigint)").await.unwrap();
        let Ok(State::Unrecorded(problem)) = state(&url).await else {
            panic!("tables without a record are an older install's");
        };
        assert!(
            problem.contains("1 table(s) (accounts)") && problem.contains("mise run reset"),
            "{problem}"
        );
        db.batch_execute("CREATE TABLE migrations (migration text)")
            .await
            .unwrap();
        db.batch_execute("INSERT INTO migrations VALUES ('0001')")
            .await
            .unwrap();
        assert_eq!(
            state(&url).await,
            Ok(State::Recorded),
            "recorded tables are this install's"
        );
        drop(db);

        connection
            .batch_execute(&format!("DROP DATABASE \"{name}\" WITH (FORCE)"))
            .await
            .unwrap();
    }
}
