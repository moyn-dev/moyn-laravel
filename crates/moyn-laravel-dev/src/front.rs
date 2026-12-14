//! `dev:front`: Caddy in front of this checkout, at `https://<checkout>.<app>.localhost`, and Vite at `vite.` before
//! it. One Caddy serves every app and checkout on the machine, from a site file each; it keeps running after
//! `mise run dev` stops. Plain `http://localhost:<port>` works without it.

use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::process;

use crate::Dev;
use crate::env::env_value;
use crate::local::Local;

/// Caddy's admin address for our front, apart from any other Caddy on the machine.
pub const ADMIN: &str = "localhost:2099";

/// Put this checkout behind the HTTPS front. Prints on stdout only the shell lines `mise run dev` evaluates, and
/// none, with exit 1, when Caddy is missing or untrusted: the app then stays on plain HTTP.
#[command("dev:front")]
pub async fn front(console: &mut Console, dev: Inject<Dev>) -> laravel::Result<u8> {
    let base = laravel::config().app.base_path.clone();
    let local = Local::of(&dev, &base);
    let env = tokio::fs::read_to_string(base.join(".env")).await.unwrap_or_default();
    let port = env_value(&env, "SERVER_PORT")
        .filter(|port| !port.is_empty())
        .unwrap_or_else(|| local.port.to_string());
    let vite_port = env_value(&env, "DEV_VITE_PORT")
        .filter(|port| !port.is_empty())
        .unwrap_or_else(|| local.vite_port.to_string());

    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(1);
    };
    let folder = home.join(".config/moyn-laravel-dev");
    let sites = folder.join("sites");
    tokio::fs::create_dir_all(&sites).await?;
    let caddyfile = folder.join("Caddyfile");
    tokio::fs::write(&caddyfile, caddyfile_text()).await?;
    prune(&sites);
    let checkout = std::fs::canonicalize(&base).unwrap_or(base);
    tokio::fs::write(
        sites.join(format!("{}.caddy", local.host)),
        site_file(&checkout, &local, &port, &vite_port),
    )
    .await?;

    let config = caddyfile.to_string_lossy().into_owned();
    let reloaded = process::run(["caddy", "reload", "--config", &config, "--address", ADMIN]).await;
    let up = match reloaded {
        Ok(result) if result.successful() => true,
        Ok(_) => process::run(["caddy", "start", "--config", &config])
            .await
            .is_ok_and(|result| result.successful()),
        Err(_) => false,
    };
    if !up {
        console.warn(format!(
            "No HTTPS front (Caddy is missing or could not start): use http://localhost:{port}."
        ));
        return Ok(1);
    }

    // Caddy runs either way, so `caddy trust` has one to ask. Without a trusted authority the browser refuses Vite's
    // HTTPS origin, and even the plain HTTP page breaks: so no exports, and the app stays on plain HTTP.
    if !caddy_trusted().await {
        console.warn(format!(
            "Plain HTTP for now, http://localhost:{port}: trust Caddy's local authority once with \
             'mise exec -- caddy trust --address {ADMIN}'."
        ));
        return Ok(1);
    }
    console.line(format!("export APP_URL=https://{}", local.host));
    console.line(format!("export DEV_VITE_ORIGIN=https://{}", local.vite_host()));
    console.info(format!("https://{} and http://localhost:{port}", local.host));

    Ok(0)
}

/// The Caddyfile every app writes the same: its admin address, and the sites of every checkout.
#[must_use]
pub fn caddyfile_text() -> String {
    format!("{{\n\tadmin {ADMIN}\n\tauto_https disable_redirects\n}}\n\nimport sites/*.caddy\n")
}

/// A checkout's site file: its folder on the first line, so a later run can tell it is gone; then the app and its
/// Vite, each refusing anyone but this machine (macOS lets a user's Caddy listen on 443 only on every interface).
/// Caddy drops an idle connection to the app after 60 s, before the app's own 75 s: else Caddy may send a request
/// down a connection the app has just closed, and a `POST` comes back `502`.
#[must_use]
pub fn site_file(checkout: &Path, local: &Local, port: &str, vite_port: &str) -> String {
    let site = |host: String, port: &str| {
        format!(
            "{host} {{\n\ttls internal\n\t@outside not remote_ip 127.0.0.1/8 ::1\n\trespond @outside 403\n\t\
             reverse_proxy localhost:{port} {{\n\t\ttransport http {{\n\t\t\tkeepalive 60s\n\t\t}}\n\t}}\n}}\n"
        )
    };
    format!(
        "# checkout {}\n{}\n{}",
        checkout.display(),
        site(local.host.clone(), port),
        site(local.vite_host(), vite_port)
    )
}

/// Remove the site files whose checkout's folder is gone.
pub fn prune(sites: &Path) {
    for entry in std::fs::read_dir(sites).into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let gone = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("# checkout "))
            .is_some_and(|folder| !Path::new(folder).exists());
        if gone {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Whether Caddy is here and the system trusts its local authority, as macOS's `security verify-cert` says.
/// `DEV_HTTPS=1` says yes elsewhere, once `caddy trust` ran; `DEV_HTTPS=0` says no, for plain HTTP.
pub async fn caddy_trusted() -> bool {
    match std::env::var("DEV_HTTPS").as_deref() {
        Ok("0") => return false,
        Ok("1") => return true,
        _ => {}
    }
    let caddy = process::run(["caddy", "version"])
        .await
        .is_ok_and(|result| result.successful());
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return false;
    };
    let root = home.join("Library/Application Support/Caddy/pki/authorities/local/root.crt");
    caddy
        && cfg!(target_os = "macos")
        && root.exists()
        && process::run(["security", "verify-cert", "-c", &root.to_string_lossy()])
            .await
            .is_ok_and(|result| result.successful())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::versions_tests_tree as Tree;

    fn local() -> Local {
        Local {
            name: "board".to_owned(),
            port: 8123,
            vite_port: 5296,
            database: "x".to_owned(),
            host: "board.studio.localhost".to_owned(),
        }
    }

    #[test]
    fn a_site_file_names_its_checkout_and_serves_the_app_and_vite_to_this_machine_only() {
        let text = site_file(Path::new("/w/studio-next-wt-board"), &local(), "8123", "5296");
        assert!(text.starts_with("# checkout /w/studio-next-wt-board\n"));
        assert!(text.contains("board.studio.localhost {\n\ttls internal\n"));
        assert!(text.contains("reverse_proxy localhost:8123"));
        assert!(text.contains("vite.board.studio.localhost {"));
        assert!(text.contains("reverse_proxy localhost:5296"));
        assert_eq!(text.matches("respond @outside 403").count(), 2);
        assert_eq!(
            text.matches("keepalive 60s").count(),
            2,
            "shorter than the app's 75 s idle timeout"
        );
        assert!(caddyfile_text().contains("admin localhost:2099"));
    }

    #[test]
    fn the_sites_of_checkouts_that_are_gone_are_dropped() {
        let tree = Tree::new(&[("here/.keep", "")]);
        let sites = tree.root.join("sites");
        std::fs::create_dir_all(&sites).unwrap();
        let here = tree.root.join("here");
        std::fs::write(sites.join("a.caddy"), site_file(&here, &local(), "1", "2")).unwrap();
        std::fs::write(
            sites.join("b.caddy"),
            site_file(&tree.root.join("gone"), &local(), "1", "2"),
        )
        .unwrap();
        std::fs::write(sites.join("c.caddy"), "old { }\n").unwrap();
        prune(&sites);
        assert!(sites.join("a.caddy").exists());
        assert!(!sites.join("b.caddy").exists());
        assert!(
            sites.join("c.caddy").exists(),
            "a file without a checkout line is not ours to judge"
        );
    }
}
