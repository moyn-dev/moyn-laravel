//! What a local install is called and where it listens, from its folder's name, so two checkouts run at once.

use std::path::Path;

use crate::Dev;
use crate::env::env_value;

/// A checkout's name, ports, database and host. The main clone is the app's own name on the app's ports; a worktree
/// `<clone>-wt-<name>` is `<name>`, on ports taken from its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub name: String,
    pub port: u16,
    pub vite_port: u16,
    pub database: String,
    pub host: String,
}

impl Local {
    /// The checkout at `base`. `DEV_NAME` in the environment or in `.env` names it outright (CI says `ci`); else its
    /// folder does, against the main clone's folder, which `git worktree list` gives first.
    #[must_use]
    pub fn of(dev: &Dev, base: &Path) -> Self {
        let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
        let named = std::env::var("DEV_NAME")
            .ok()
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let env = std::fs::read_to_string(base.join(".env")).unwrap_or_default();
                env_value(&env, "DEV_NAME")
            });
        let main = main_clone(&base);
        Self::named(
            dev,
            &Self::name_of(dev, &folder(&base), main.as_deref(), named.as_deref()),
        )
    }

    /// A checkout's name: the one given, else the main clone's (the app's name), else the folder's after
    /// `<main>-wt-`, else the folder's own.
    #[must_use]
    pub fn name_of(dev: &Dev, folder: &str, main: Option<&str>, named: Option<&str>) -> String {
        if let Some(named) = named.filter(|named| !named.is_empty()) {
            return slug(&named.to_lowercase());
        }
        let folder = folder.to_lowercase();
        let Some(main) = main.map(str::to_lowercase) else {
            return dev.name.to_owned();
        };
        if folder == main {
            return dev.name.to_owned();
        }
        match folder.strip_prefix(&format!("{main}-wt-")) {
            Some(rest) => slug(rest),
            None => slug(&folder),
        }
    }

    /// The checkout of that name: the app's own ports and database for the app's name, else ports offset by the
    /// name and a database of its own.
    #[must_use]
    pub fn named(dev: &Dev, name: &str) -> Self {
        let vite = dev.vite_port;
        if name == dev.name {
            return Self {
                name: name.to_owned(),
                port: dev.port,
                vite_port: vite,
                database: dev.database.to_owned(),
                host: format!("{}.localhost", dev.name),
            };
        }
        let offset = 1 + u16::try_from(fnv(name) % 899).unwrap_or_default();
        Self {
            name: name.to_owned(),
            port: dev.port + offset,
            vite_port: vite + offset,
            database: format!("{}_{}", dev.database, name.replace('-', "_")),
            host: format!("{name}.{}.localhost", dev.name),
        }
    }

    #[must_use]
    pub fn vite_host(&self) -> String {
        format!("vite.{}", self.host)
    }
}

fn folder(base: &Path) -> String {
    base.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The main clone's folder name: the first worktree git lists.
fn main_clone(base: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(base)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let path = text.lines().next()?.strip_prefix("worktree ")?;
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// The main clone's folder name, else this folder's, as a name fit for a container.
pub(crate) fn main_clone_or_folder(base: &Path) -> String {
    let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    slug(&main_clone(&base).unwrap_or_else(|| folder(&base)).to_lowercase())
}

fn slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() { "local".to_owned() } else { slug }
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STUDIO: Dev = Dev {
        name: "studio",
        database: "studio_next",
        port: 8000,
        vite_port: 5173,
        postgres_port: 55432,
        way_in: "studio:way-in",
    };

    #[test]
    fn the_main_clone_is_the_app_on_its_own_ports() {
        let name = Local::name_of(&STUDIO, "studio-next", Some("studio-next"), None);
        assert_eq!(
            Local::named(&STUDIO, &name),
            Local {
                name: "studio".to_owned(),
                port: 8000,
                vite_port: 5173,
                database: "studio_next".to_owned(),
                host: "studio.localhost".to_owned(),
            }
        );
    }

    #[test]
    fn a_worktree_is_named_after_its_folder_and_offset_from_the_app() {
        let name = Local::name_of(&STUDIO, "studio-next-wt-Board", Some("studio-next"), None);
        let local = Local::named(&STUDIO, &name);
        assert_eq!(local.name, "board");
        assert_eq!(local.host, "board.studio.localhost");
        assert_eq!(local.database, "studio_next_board");
        assert!((8001..=8899).contains(&local.port));
        assert_eq!(local.port - 8000, local.vite_port - 5173);
        assert_eq!(local.vite_host(), "vite.board.studio.localhost");
    }

    #[test]
    fn a_folder_of_another_shape_keeps_its_own_name_and_a_given_name_wins() {
        assert_eq!(Local::name_of(&STUDIO, "pn", Some("studio-next"), None), "pn");
        assert_eq!(
            Local::name_of(&STUDIO, "studio-next-wt-x", Some("studio-next"), Some("CI")),
            "ci"
        );
        assert_eq!(Local::name_of(&STUDIO, "anything", None, None), "studio");
        assert_eq!(
            Local::name_of(&STUDIO, "studio-next-wt-a b", Some("studio-next"), None),
            "a-b"
        );
    }
}
