//! The rules the compiler does not hold, as checks an app runs from its tests, one line each:
//!
//! ```ignore
//! const ROOT: &str = env!("CARGO_MANIFEST_DIR");
//!
//! #[test]
//! fn versions() { check::versions(ROOT).assert(); }
//! #[test]
//! fn build_folder() { check::build_folder_per_checkout(ROOT).assert(); }
//! #[test]
//! fn layers() { check::layers(ROOT, MODULES).assert(); }
//! ```
//!
//! Each reads files only, and gives every fault it finds with what would fix it.

mod code;
mod layers;
mod skills;
mod versions;

use std::fmt;
use std::path::{Path, PathBuf};

pub use code::{code_of, has_word, line_naming, line_reaching};
pub use layers::layers;
pub use versions::{build_folder_per_checkout, postgres_image_in, versions};

#[cfg(test)]
pub(crate) use versions::tests::Tree as versions_tests_tree;

/// What a check found wrong, one fault a line; none when it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problems {
    what: &'static str,
    found: Vec<String>,
}

impl Problems {
    fn new(what: &'static str) -> Self {
        Self {
            what,
            found: Vec::new(),
        }
    }

    fn push(&mut self, problem: impl Into<String>) {
        self.found.push(problem.into());
    }

    fn extend(&mut self, other: Self) {
        self.found.extend(other.found);
    }

    /// The faults found.
    #[must_use]
    pub fn found(&self) -> &[String] {
        &self.found
    }

    /// Fail the test with every fault, when there is one.
    ///
    /// # Panics
    ///
    /// When a fault was found.
    #[track_caller]
    pub fn assert(&self) {
        assert!(self.found.is_empty(), "{self}");
    }
}

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}:", self.what)?;
        for problem in &self.found {
            writeln!(f, "- {problem}")?;
        }
        Ok(())
    }
}

fn read(root: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(root.join(file)).ok()
}

/// Every file under `dir`, sorted; those ending in `extension` only, when given.
fn files(dir: &Path, extension: Option<&str>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path, extension));
        } else if extension.is_none_or(|extension| path.extension().is_some_and(|e| e == extension)) {
            found.push(path);
        }
    }
    found.sort();
    found
}

fn shown(root: &Path, file: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).display().to_string()
}
