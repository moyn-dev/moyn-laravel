//! Versions are held by a check, not by care: each is named in one file, exactly, and nowhere else differs.
//!
//! - tools: `mise.toml`'s `[tools]`, exact `x.y.z`; CI installs them from it.
//! - Postgres: `POSTGRES_IMAGE` in `mise.toml`; CI's service names the same image (GitHub reads no environment
//!   there, so it is written twice and held equal here); no other file names one.
//! - crates: `Cargo.toml` and `Cargo.lock`, in step; `laravel-rust` pinned with `=`; a git dependency at a `rev`.
//! - npm packages: exact versions in `package.json`, in step with `package-lock.json`.
//! - CI actions: each `uses:` at a version tag or a commit.
//! - the starter's agent skills: as the starter has them at the tag `upstream.toml` records, which is the framework
//!   `Cargo.toml` pins (`skills.rs`).
//!
//! Newness is not checked: `mise run outdated` reports what is behind, so a release does not turn CI red.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use super::{Problems, files, read, shown};

/// Check that every version is in its one place, exact, and in step.
pub fn versions(root: impl AsRef<Path>) -> Problems {
    let root = root.as_ref();
    let mut problems = Problems::new("A version is not in its one place");
    let mise = read(root, "mise.toml").unwrap_or_default();
    let tools = mise_tools(&mise);
    for (name, version) in &tools {
        if !is_exact(version) {
            problems.push(format!(
                "mise.toml: {name} = \"{version}\"; pin x.y.z, such as `mise latest {name}` gives"
            ));
        }
    }
    let tool = |name: &str| tools.iter().find(|(tool, _)| tool == name).map(|(_, v)| v.clone());
    let image = postgres_image_in(&mise);
    match &image {
        None => problems.push("mise.toml: name the Postgres image in [env] as POSTGRES_IMAGE = \"postgres:x.y-…\""),
        Some(image) if !image.contains(':') || image.ends_with(":latest") => {
            problems.push(format!("mise.toml: POSTGRES_IMAGE = \"{image}\" needs a version tag"));
        }
        Some(_) => {}
    }
    match tool("rust") {
        Some(rust) => problems.extend(cargo(root, &rust)),
        None => problems.push("mise.toml: [tools] names no rust"),
    }
    match tool("node") {
        Some(node) => problems.extend(npm(root, &node)),
        None => problems.push("mise.toml: [tools] names no node"),
    }
    problems.extend(ci(root, image.as_deref()));
    let framework = read(root, "Cargo.toml").as_deref().and_then(framework_pin);
    problems.extend(super::skills::skills(root, framework.as_deref()));
    if let Some(image) = &image {
        problems.extend(images_elsewhere(root, image));
    }
    problems
}

/// Check that `build-dir` gives each checkout a folder of its own: one folder for several checkouts gives one
/// checkout another's binary, and with it another's `.env`.
pub fn build_folder_per_checkout(root: impl AsRef<Path>) -> Problems {
    let root = root.as_ref();
    let mut problems = Problems::new("Checkouts share a Cargo build folder");
    let config = read(root, ".cargo/config.toml").unwrap_or_default();
    let dir = config
        .lines()
        .find_map(|line| line.trim().strip_prefix("build-dir"))
        .unwrap_or_default();
    if !dir.contains("{workspace-path-hash}") {
        problems.push(
            ".cargo/config.toml: set build-dir = \"{cargo-cache-home}/build/{workspace-path-hash}\" under [build]",
        );
    }
    problems
}

/// The image `POSTGRES_IMAGE = "…"` names in a `mise.toml`'s text.
#[must_use]
pub fn postgres_image_in(mise: &str) -> Option<String> {
    mise.lines()
        .find_map(|line| line.trim().strip_prefix("POSTGRES_IMAGE"))
        .filter(|rest| rest.trim_start().starts_with('='))
        .and_then(|rest| rest.split('"').nth(1))
        .map(str::to_owned)
}

/// The `[tools]` of `mise.toml`: name and version, from `name = "v"` or `name = { version = "v", .. }`.
fn mise_tools(mise: &str) -> Vec<(String, String)> {
    let mut tools = Vec::new();
    let mut in_tools = false;
    for line in mise.lines().map(str::trim) {
        if line.starts_with('[') {
            in_tools = line == "[tools]";
            continue;
        }
        if !in_tools || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let version = if value.starts_with('{') {
            value
                .split("version")
                .nth(1)
                .and_then(|rest| rest.split('"').nth(1))
                .unwrap_or_default()
        } else {
            value.split('"').nth(1).unwrap_or(value)
        };
        tools.push((name.trim().trim_matches('"').to_owned(), version.to_owned()));
    }
    tools
}

/// The version `laravel-rust = { version = "=x.y.z", .. }` pins in a `Cargo.toml`'s text.
fn framework_pin(manifest: &str) -> Option<String> {
    manifest
        .lines()
        .map(str::trim)
        .find(|line| {
            line.split_once('=')
                .is_some_and(|(key, _)| key.trim() == "laravel-rust")
        })
        .and_then(|line| line.split("\"=").nth(1))
        .and_then(|rest| rest.split('"').next())
        .map(str::to_owned)
}

fn is_exact(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// `x.y.z`, with a pre-release after `-` if any, such as `0.1.0-beta.24`.
fn is_exact_npm(version: &str) -> bool {
    let (core, pre) = version
        .split_once('-')
        .map_or((version, None), |(core, pre)| (core, Some(pre)));
    is_exact(core)
        && pre
            .is_none_or(|pre| !pre.is_empty() && pre.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))
}

fn cargo(root: &Path, rust: &str) -> Problems {
    let mut problems = Problems::new("cargo");
    let Some(manifest) = read(root, "Cargo.toml") else {
        problems.push("Cargo.toml: not there");
        return problems;
    };
    let minor = rust.rsplit_once('.').map(|(minor, _)| minor).unwrap_or_default();
    let declared = manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("rust-version"))
        .and_then(|rest| rest.split('"').nth(1));
    if declared != Some(minor) {
        problems.push(format!(
            "Cargo.toml: set rust-version = \"{minor}\", as mise.toml's rust {rust}"
        ));
    }
    for line in manifest.lines().map(str::trim).filter(|line| !line.starts_with('#')) {
        if line.starts_with("laravel-rust") && !line.contains("\"=") {
            problems.push("Cargo.toml: pin laravel-rust exactly, version = \"=x.y.z\"");
        }
        if line.contains("git = ") && !line.contains("rev = ") {
            problems.push(format!(
                "Cargo.toml: `{line}`: pin a git dependency to a commit, rev = \"…\""
            ));
        }
    }
    if let Some(lock) = read(root, "Cargo.lock") {
        for (name, sources) in built_twice(&lock) {
            problems.push(format!(
                "Cargo.lock: {name} is built {} times, from {}; take it at one commit everywhere, also where a crate \
                 of ours names it, or the app holds two of what it should hold one of",
                sources.len(),
                sources.join(" and ")
            ));
        }
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let locked = Command::new(cargo)
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--no-deps",
        ])
        .current_dir(root)
        .output();
    match locked {
        Ok(out) if out.status.success() => {}
        Ok(out) => problems.push(format!(
            "Cargo.lock is out of step with Cargo.toml; run `cargo update -w`: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        Err(error) => problems.push(format!("cargo did not run: {error}")),
    }
    problems
}

/// The crates a lock file holds more than once outside the registry with a git source among them, each with where
/// its copies come from: a crate taken by git at two commits, or by git and by path. Cargo builds each copy, and
/// their types differ, so what a process should hold once (a listener, say) it then holds once per copy, without a
/// word. A copy from the registry beside one from git is another version of the crate by its number, as two from
/// the registry are, and is left alone.
fn built_twice(lock: &str) -> Vec<(String, Vec<String>)> {
    let mut seen: Vec<(String, Vec<String>)> = Vec::new();
    for block in lock.split("[[package]]").skip(1) {
        let field = |key: &str| {
            block
                .lines()
                // The block ends where the next table begins, such as `[[patch.unused]]` after the last package.
                .take_while(|line| !line.starts_with('['))
                .find_map(|line| line.strip_prefix(key)?.trim().strip_prefix("= \""))
                .and_then(|rest| rest.split('"').next())
        };
        let Some(name) = field("name") else { continue };
        // A path crate has no source.
        let source = field("source").unwrap_or("a path");
        if source.starts_with("registry+") {
            continue;
        }
        match seen.iter_mut().find(|(seen, _)| seen == name) {
            Some((_, sources)) => sources.push(source.to_owned()),
            None => seen.push((name.to_owned(), vec![source.to_owned()])),
        }
    }
    seen.retain(|(_, sources)| sources.len() > 1 && sources.iter().any(|source| source.starts_with("git+")));
    seen
}

fn npm(root: &Path, node: &str) -> Problems {
    let mut problems = Problems::new("npm");
    let Some(package) = read(root, "package.json").and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
        problems.push("package.json: not there, or not JSON");
        return problems;
    };
    if package["engines"]["node"] != format!(">={node}") {
        problems.push(format!(
            "package.json: set engines.node to \">={node}\", as mise.toml's node"
        ));
    }
    let major = node.split('.').next().unwrap_or_default();
    let types = package["devDependencies"]["@types/node"].as_str().unwrap_or_default();
    if types.split('.').next() != Some(major) {
        problems.push(format!(
            "package.json: @types/node {types} is not Node {major}'s; take the newest {major}.x"
        ));
    }
    let lock = read(root, "package-lock.json")
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(Value::Null);
    for section in ["dependencies", "devDependencies", "overrides"] {
        for (name, spec) in package[section].as_object().into_iter().flatten() {
            let spec = spec.as_str().unwrap_or_default();
            let version = spec.rsplit('@').next().unwrap_or(spec);
            if !is_exact_npm(version) {
                problems.push(format!(
                    "package.json {section}: {name} = \"{spec}\"; write the exact version"
                ));
            }
            if section != "overrides" && lock["packages"][""][section][name] != spec {
                problems.push(format!(
                    "package-lock.json does not have {name} {spec}; run `npm install`"
                ));
            }
        }
    }
    problems
}

fn ci(root: &Path, image: Option<&str>) -> Problems {
    let mut problems = Problems::new("ci");
    for file in files(&root.join(".github/workflows"), None) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let name = shown(root, &file);
        let lines = text.lines().enumerate().map(|(n, line)| (n + 1, line.trim()));
        for (number, line) in lines.filter(|(_, line)| !line.starts_with('#')) {
            let line = line.split(" #").next().unwrap_or(line).trim();
            for (said, why) in [
                ("node-version", "Node comes from mise.toml (jdx/mise-action)"),
                ("toolchain", "Rust comes from mise.toml (jdx/mise-action)"),
                ("setup-node", "Node comes from mise.toml (jdx/mise-action)"),
            ] {
                if line.contains(said) {
                    problems.push(format!("{name}:{number}: {line}: {why}"));
                }
            }
            if let Some(found) = line
                .strip_prefix("image:")
                .map(|found| found.trim().trim_matches(['"', '\'']))
                && found.contains("postgres")
                && Some(found) != image
            {
                problems.push(format!(
                    "{name}:{number}: image {found}; use mise.toml's POSTGRES_IMAGE, {}",
                    image.unwrap_or("(none)")
                ));
            }
            if let Some(action) = line.trim_start_matches("- ").strip_prefix("uses:").map(str::trim)
                && !action.starts_with("./")
            {
                let pinned = action.split_once('@').is_some_and(|(_, at)| {
                    (at.starts_with('v') && at[1..].starts_with(|c: char| c.is_ascii_digit()))
                        || (at.len() == 40 && at.chars().all(|c| c.is_ascii_hexdigit()))
                });
                if !pinned {
                    problems.push(format!(
                        "{name}:{number}: {action}: pin the action to a version tag or a commit"
                    ));
                }
            }
        }
    }
    problems
}

/// A Postgres image named outside `mise.toml` and CI's service (which the check above holds equal).
fn images_elsewhere(root: &Path, image: &str) -> Problems {
    let mut problems = Problems::new("images");
    let named = image.split(':').next().unwrap_or("postgres");
    for dir in ["src", "scripts", "database", "tests"] {
        for file in files(&root.join(dir), None) {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if names_an_image(&text, named) {
                problems.push(format!(
                    "{}: names a Postgres image; read POSTGRES_IMAGE instead",
                    shown(root, &file)
                ));
            }
        }
    }
    problems
}

/// Whether `text` names an image of `named` with a version, such as `postgres:19.0-alpine`; a URL's
/// `postgres:1234@host` is a password, not an image.
fn names_an_image(text: &str, named: &str) -> bool {
    let tag = format!("{named}:");
    text.match_indices(&tag).any(|(at, _)| {
        let rest = &text[at + tag.len()..];
        let version: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        version.starts_with(|c: char| c.is_ascii_digit()) && !rest[version.len()..].starts_with('@')
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A tree of files in a fresh temporary folder, removed when dropped.
    pub(crate) struct Tree {
        pub(crate) root: PathBuf,
    }

    impl Tree {
        pub(crate) fn new(files: &[(&str, &str)]) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "moyn-laravel-dev-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&root);
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self { root }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    const MISE: &str = "[tools]\nrust = { version = \"1.100.1\", components = \"rustfmt\" }\nnode = \"26.14.0\"\n\n\
                        [env]\nPOSTGRES_IMAGE = \"postgres:19.0-alpine\"\n";
    const CARGO: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\nrust-version = \"1.100\"\n\
                         \n[lib]\npath = \"lib.rs\"\n";
    const PACKAGE: &str = r#"{"engines":{"node":">=26.14.0"},"devDependencies":{"@types/node":"26.6.11"}}"#;
    const LOCK: &str = r#"{"packages":{"":{"devDependencies":{"@types/node":"26.6.11"}}}}"#;
    const CI: &str = "jobs:\n  rust:\n    services:\n      postgres:\n        image: postgres:19.0-alpine\n    \
                      steps:\n      - uses: actions/checkout@v7\n      - uses: jdx/mise-action@v5\n";

    fn good() -> Vec<(&'static str, &'static str)> {
        vec![
            ("mise.toml", MISE),
            ("Cargo.toml", CARGO),
            ("lib.rs", ""),
            ("package.json", PACKAGE),
            ("package-lock.json", LOCK),
            (".github/workflows/ci.yml", CI),
            ("upstream.toml", "tag = \"v0.2.0\"\n"),
        ]
    }

    fn lock(tree: &Tree) {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
        let out = Command::new(cargo)
            .args(["generate-lockfile", "--offline"])
            .current_dir(&tree.root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn with(files: &[(&'static str, &'static str)]) -> Tree {
        let mut all = good();
        for (path, text) in files {
            all.retain(|(p, _)| p != path);
            all.push((path, text));
        }
        let tree = Tree::new(&all);
        lock(&tree);
        tree
    }

    #[test]
    fn a_tree_with_every_version_in_its_place_passes() {
        let tree = with(&[]);
        assert_eq!(versions(&tree.root).found(), &[] as &[String]);
    }

    #[test]
    fn a_floating_tool_fails() {
        let tree = with(&[("mise.toml", &*MISE.replace("26.14.0", "26").leak())]);
        let found = versions(&tree.root).found().join("\n");
        assert!(found.contains("mise.toml: node = \"26\""), "{found}");
    }

    #[test]
    fn rust_version_out_of_step_with_mise_fails() {
        let tree = with(&[("Cargo.toml", &*CARGO.replace("1.100", "1.99").leak())]);
        assert!(
            versions(&tree.root)
                .found()
                .join("\n")
                .contains("rust-version = \"1.100\"")
        );
    }

    #[test]
    fn a_loose_npm_version_and_a_lock_out_of_step_fail() {
        let package = r#"{"engines":{"node":">=26.14.0"},"devDependencies":{"@types/node":"^26.6.11"}}"#;
        let tree = with(&[("package.json", package)]);
        let found = versions(&tree.root).found().join("\n");
        assert!(found.contains("write the exact version"), "{found}");
        assert!(found.contains("package-lock.json does not have"), "{found}");
    }

    #[test]
    fn ci_naming_another_image_or_a_floating_action_or_its_own_node_fails() {
        let ci = "services:\n  postgres:\n    image: postgres:18-alpine\nsteps:\n  - uses: actions/checkout@main\n  \
                  - uses: actions/setup-node@v6\n";
        let tree = with(&[(".github/workflows/ci.yml", ci)]);
        let found = versions(&tree.root).found().join("\n");
        assert!(found.contains("image postgres:18-alpine"), "{found}");
        assert!(found.contains("actions/checkout@main"), "{found}");
        assert!(found.contains("setup-node"), "{found}");
    }

    #[test]
    fn an_image_written_in_the_code_fails() {
        let tree = with(&[("src/main.rs", "const IMAGE: &str = \"postgres:19.0\";")]);
        assert!(
            versions(&tree.root)
                .found()
                .join("\n")
                .contains("src/main.rs: names a Postgres image")
        );
    }

    #[test]
    fn a_git_dependency_without_a_commit_fails() {
        let cargo = format!("{CARGO}\n[dependencies]\nx = {{ git = \"https://example.com/x\" }}\n");
        let tree = Tree::new(&[("Cargo.toml", cargo.leak())]);
        assert!(cargo_problems(&tree).contains("pin a git dependency to a commit"));
    }

    #[test]
    fn a_crate_taken_by_git_at_two_commits_is_found_and_two_versions_from_the_registry_are_not() {
        let lock = "version = 4\n\n\
            [[package]]\nname = \"listen\"\nversion = \"0.2.0\"\n\
            source = \"git+https://example.com/ours?rev=aaa#aaa\"\n\n\
            [[package]]\nname = \"listen\"\nversion = \"0.3.0\"\n\
            source = \"git+https://example.com/ours?rev=bbb#bbb\"\n\n\
            [[package]]\nname = \"relay\"\nversion = \"0.3.0\"\n\
            source = \"git+https://example.com/ours?rev=bbb#bbb\"\n\n\
            [[package]]\nname = \"base64\"\nversion = \"0.21.7\"\n\
            source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
            [[package]]\nname = \"base64\"\nversion = \"0.22.1\"\n\
            source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
            [[package]]\nname = \"app\"\nversion = \"0.1.0\"\n";
        assert_eq!(
            built_twice(lock),
            [(
                "listen".to_owned(),
                vec![
                    "git+https://example.com/ours?rev=aaa#aaa".to_owned(),
                    "git+https://example.com/ours?rev=bbb#bbb".to_owned()
                ]
            )]
        );
    }

    #[test]
    fn a_crate_taken_by_git_and_by_path_is_found() {
        let lock = "[[package]]\nname = \"listen\"\nversion = \"0.2.0\"\n\n\
            [[package]]\nname = \"listen\"\nversion = \"0.2.0\"\n\
            source = \"git+https://example.com/ours?rev=aaa#aaa\"\n";
        let found = built_twice(lock);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, ["a path", "git+https://example.com/ours?rev=aaa#aaa"]);
    }

    #[test]
    fn a_fork_by_git_beside_the_registry_s_version_is_left_alone() {
        let lock = "[[package]]\nname = \"tower\"\nversion = \"0.4.13\"\n\
            source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
            [[package]]\nname = \"tower\"\nversion = \"0.5.2\"\n\
            source = \"git+https://example.com/fork?rev=aaa#aaa\"\n";
        assert_eq!(built_twice(lock), []);
    }

    #[test]
    fn an_unused_patch_after_the_last_package_is_not_read_as_its_source() {
        let lock = "[[package]]\nname = \"listen\"\nversion = \"0.2.0\"\n\
            source = \"git+https://example.com/ours?rev=aaa#aaa\"\n\n\
            [[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
            [[patch.unused]]\nname = \"listen\"\nversion = \"0.2.0\"\n\
            source = \"git+https://example.com/ours?rev=bbb#bbb\"\n\n\
            [[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\
            source = \"git+https://example.com/ours?rev=ccc#ccc\"\n";
        assert_eq!(built_twice("version = 4\n"), []);
        // Read wrongly, the first `app` would take the patch's source and stand twice by git.
        let found = built_twice(lock);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, ["a path", "git+https://example.com/ours?rev=ccc#ccc"]);
    }

    fn cargo_problems(tree: &Tree) -> String {
        cargo(&tree.root, "1.100.1").found().join("\n")
    }

    #[test]
    fn a_shared_build_folder_fails_and_one_per_checkout_passes() {
        let shared = Tree::new(&[(
            ".cargo/config.toml",
            "[build]\nbuild-dir = \"{cargo-cache-home}/build/x\"\n",
        )]);
        assert_eq!(build_folder_per_checkout(&shared.root).found().len(), 1);
        let own = Tree::new(&[(
            ".cargo/config.toml",
            "[build]\nbuild-dir = \"{cargo-cache-home}/build/{workspace-path-hash}\"\n",
        )]);
        build_folder_per_checkout(&own.root).assert();
    }

    #[test]
    fn exact_npm_versions_are_three_numbers_and_maybe_a_pre_release() {
        assert!(is_exact_npm("0.1.0-beta.24"));
        assert!(is_exact_npm("19.3.1"));
        assert!(!is_exact_npm("26"));
        assert!(!is_exact_npm("26.14"));
        assert!(!is_exact_npm("1.2.x"));
        assert!(!is_exact_npm("^1.2.3"));
    }

    #[test]
    fn an_image_is_told_from_a_password() {
        assert!(names_an_image("image = \"postgres:19.0-alpine\"", "postgres"));
        assert!(!names_an_image("postgres://postgres:1234@localhost/x", "postgres"));
        assert!(!names_an_image("postgres://postgres:password@localhost/x", "postgres"));
    }

    #[test]
    fn comments_local_actions_and_other_images_in_ci_pass() {
        let ci = "# - uses: x/y@main\nservices:\n  redis:\n    image: redis:8\n  postgres:\n    image: \"postgres:19.0-alpine\"\n\
                  steps:\n  - uses: ./.github/actions/x\n  - uses: actions/checkout@v7 # the newest\n";
        let tree = with(&[(".github/workflows/ci.yml", ci)]);
        assert_eq!(versions(&tree.root).found(), &[] as &[String]);
    }

    #[test]
    fn a_tool_with_a_comment_after_it_is_read() {
        assert_eq!(
            mise_tools("[tools]\nnode = \"26.14.0\" # lts\n"),
            [("node".to_owned(), "26.14.0".to_owned())]
        );
    }

    #[test]
    fn the_image_is_read_from_its_line_only() {
        assert_eq!(postgres_image_in(MISE).as_deref(), Some("postgres:19.0-alpine"));
        assert_eq!(postgres_image_in("POSTGRES_IMAGE_OLD = \"x:1\""), None);
    }
}
