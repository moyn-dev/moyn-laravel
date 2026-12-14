//! Whether the generated files an app commits are what the code makes now, as helpers an app calls from one test file:
//!
//! ```ignore
//! const ROOT: &str = env!("CARGO_MANIFEST_DIR");
//!
//! #[laravel::test]
//! async fn the_page_types_are_written(_app: Application) {
//!     moyn_laravel_inertia::check::types(ROOT);
//! }
//!
//! #[laravel::test]
//! async fn the_route_helpers_are_written(app: Application) {
//!     moyn_laravel_inertia::check::routes(ROOT, app.routes());
//! }
//! ```
//!
//! Each panics with the files that differ and the command that writes them again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::routing::RouteTable;

use crate::routes::{FOLDER, typescript};

/// Fails when the folder `TS_RS_EXPORT_DIR` names under `root` is not what `pages:ts` writes. The test binary must
/// link the app's code, as a `#[laravel::test]` that builds the app does, or nothing is registered.
///
/// # Panics
///
/// When a file differs, is missing or is one too many, nothing is registered, ts-rs cannot write or a file cannot be
/// read.
pub fn types(root: impl AsRef<Path>) {
    assert!(
        crate::registered().next().is_some(),
        "no page is registered: the test must build the app, so its pages are linked in"
    );
    let config = ts_rs::Config::from_env();
    let committed = root.as_ref().join(config.out_dir());
    let made = Scratch::new();
    crate::types::export(&config.with_out_dir(&made.0))
        .unwrap_or_else(|why| panic!("ts-rs cannot write the types: {why}"));
    let differ = differ(&files(&made.0), &files(&committed));
    assert!(
        differ.is_empty(),
        "{} is not what the page structs make ({differ:?}): run `cargo run -- pages:ts` and commit it",
        committed.display()
    );
}

/// Fails when `resources/js/routes` under `root` is not what `routes:ts` writes from `routes`. Build the app as a
/// local install builds it, so routes registered only there have helpers too.
///
/// # Panics
///
/// When a file differs, is missing or is one too many, the router holds no handler of the app's or one the helpers
/// cannot name, or a file cannot be read.
pub fn routes(root: impl AsRef<Path>, routes: &RouteTable) {
    let made = typescript(routes).unwrap_or_else(|why| panic!("{why}"));
    assert!(
        !made.is_empty(),
        "the router holds no handler under `app::`: nothing to check"
    );
    let committed = files(&root.as_ref().join(FOLDER));
    let made: BTreeMap<String, String> = made.into_iter().collect();
    let differ = differ(&made, &committed);
    assert!(
        differ.is_empty(),
        "{FOLDER} is not what the router makes ({differ:?}): run `cargo run -- routes:ts` and commit it"
    );
}

fn differ(made: &BTreeMap<String, String>, committed: &BTreeMap<String, String>) -> BTreeSet<String> {
    made.keys()
        .chain(committed.keys())
        .filter(|name| made.get(*name) != committed.get(*name))
        .cloned()
        .collect()
}

/// Every file under `folder`, by its path from there, with its text; none when the folder is missing.
fn files(folder: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let entries = std::fs::read_dir(dir).unwrap_or_else(|why| panic!("cannot read {}: {why}", dir.display()));
        for entry in entries {
            let path = entry
                .unwrap_or_else(|why| panic!("cannot read {}: {why}", dir.display()))
                .path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if let Ok(rel) = path.strip_prefix(base) {
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|why| panic!("cannot read {}: {why}", path.display()));
                out.insert(rel.to_string_lossy().replace('\\', "/"), text);
            }
        }
    }
    let mut out = BTreeMap::new();
    if folder.exists() {
        walk(folder, folder, &mut out);
    }
    out
}

/// An empty folder no other check shares, removed when it goes, panic or not.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "moyn-laravel-inertia-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // A folder a crashed run of the same process id left behind.
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap_or_else(|why| panic!("cannot make {}: {why}", dir.display()));
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
