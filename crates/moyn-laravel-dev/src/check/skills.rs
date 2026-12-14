//! The starter's agent skills move with the framework: `.agents/skills/<name>` is the starter's folder at the tag
//! `upstream.toml` records, and that tag is the framework the app pins.
//!
//! `upstream.toml` names the starter and, under `[skills]`, the git tree id of each of its skill folders at that tag
//! (`git rev-parse <tag>:.agents/skills/<name>` in the starter). A folder here is hashed the way git hashes a tree, so
//! the check needs neither git nor the network. A skill of our own (not in the list) is not checked.
//!
//! An app may keep a starter's skill in its own words where its rules differ, such as where its components live:
//! `[ours]` names the skill and why, and the check then asks only that the folder is there. The reason is the
//! record of what differs, read again when the tag moves.

use std::path::Path;

use sha1::{Digest, Sha1};

use super::{Problems, read};

/// The starter as `upstream.toml` records it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Upstream {
    pub(super) tag: String,
    pub(super) skills: Vec<(String, String)>,
    /// The starter's skills this app keeps in its own words, each with why.
    pub(super) ours: Vec<(String, String)>,
}

pub(super) fn upstream(text: &str) -> Upstream {
    let mut upstream = Upstream::default();
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.split(']').next().unwrap_or_default().trim().to_owned();
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (
            key.trim().trim_matches('"'),
            value.split('"').nth(1).unwrap_or_default(),
        );
        match (section.as_str(), key) {
            ("", "tag") => value.clone_into(&mut upstream.tag),
            ("skills", name) => upstream.skills.push((name.to_owned(), value.to_owned())),
            ("ours", name) => upstream.ours.push((name.to_owned(), value.to_owned())),
            _ => {}
        }
    }
    upstream
}

/// Check the skills against the starter's at the recorded tag, and that tag against the pinned framework.
pub(super) fn skills(root: &Path, framework: Option<&str>) -> Problems {
    let mut problems = Problems::new("skills");
    let Some(text) = read(root, "upstream.toml") else {
        problems.push("upstream.toml: not there; take it from the template the app was made from (in ours, `mise run template:diff`)");
        return problems;
    };
    let upstream = upstream(&text);
    if let Some(framework) = framework
        && upstream.tag.strip_prefix('v') != Some(framework)
    {
        problems.push(format!(
            "upstream.toml follows the starter at {}, but Cargo.toml pins laravel-rust ={framework}: take the starter's \
             skills at v{framework} and record that tag (in our template, `mise run upstream:diff`)",
            upstream.tag
        ));
    }
    for (name, why) in &upstream.ours {
        if !upstream.skills.iter().any(|(skill, _)| skill == name) {
            problems.push(format!(
                "upstream.toml: [ours] names {name}, which is no skill of the starter's at {}",
                upstream.tag
            ));
        } else if why.trim().is_empty() {
            problems.push(format!(
                "upstream.toml: [ours] keeps {name} in our own words; say why, as its value"
            ));
        }
    }
    for (name, want) in &upstream.skills {
        let dir = root.join(".agents/skills").join(name);
        let ours = upstream.ours.iter().any(|(skill, _)| skill == name);
        match tree_id(&dir) {
            None => problems.push(format!(
                ".agents/skills/{name}: not there; take the starter's at {}",
                upstream.tag
            )),
            Some(have) if &have != want && !ours => problems.push(format!(
                ".agents/skills/{name}: not the starter's at {} (tree {have}, want {want}); take its folder as it is, \
                 or name it under [ours] in upstream.toml with why it differs",
                upstream.tag
            )),
            Some(_) => {}
        }
    }
    problems
}

/// The id git gives the tree of `dir`'s files, or none when it is no folder or holds no file.
pub(super) fn tree_id(dir: &Path) -> Option<String> {
    tree(dir).map(|id| id.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn tree(dir: &Path) -> Option<[u8; 20]> {
    let mut entries: Vec<(String, &str, [u8; 20])> = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        // Finder's droppings are never committed, so they are not the skill's.
        if name == ".DS_Store" {
            continue;
        }
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            if let Some(id) = tree(&path) {
                entries.push((format!("{name}/"), "40000", id));
            }
        } else if kind.is_file() {
            let content = std::fs::read(&path).ok()?;
            entries.push((
                name,
                if executable(&path) { "100755" } else { "100644" },
                object("blob", &content),
            ));
        }
    }
    // git keeps no folder that holds no file.
    if entries.is_empty() {
        return None;
    }
    // git sorts a folder as if its name ended in `/`.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut body = Vec::new();
    for (name, mode, id) in &entries {
        body.extend_from_slice(format!("{mode} {}\0", name.trim_end_matches('/')).as_bytes());
        body.extend_from_slice(id);
    }
    Some(object("tree", &body))
}

fn object(kind: &str, body: &[u8]) -> [u8; 20] {
    let mut hash = Sha1::new();
    hash.update(format!("{kind} {}\0", body.len()).as_bytes());
    hash.update(body);
    hash.finalize().into()
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::super::versions_tests_tree as Tree;
    use super::*;

    fn git(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn a_folder_hashes_as_git_hashes_its_tree() {
        let tree = Tree::new(&[
            ("skill/SKILL.md", "# A skill\n"),
            ("skill/scripts/run.sh", "#!/bin/sh\necho hi\n"),
            ("skill/scripts.md", "sorted before the folder of the same stem\n"),
            ("skill/z.md", ""),
            ("skill/.DS_Store", "Finder's"),
        ]);
        std::fs::create_dir_all(tree.root.join("skill/empty/emptier")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = tree.root.join("skill/scripts/run.sh");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&tree.root, &["init", "-q"]);
        git(&tree.root, &["add", "skill"]);
        git(
            &tree.root,
            &["rm", "-q", "--cached", "--ignore-unmatch", "skill/.DS_Store"],
        );
        let want = git(&tree.root, &["write-tree", "--prefix=skill/"]);
        assert_eq!(tree_id(&tree.root.join("skill")).as_deref(), Some(want.as_str()));
    }

    #[test]
    fn upstream_toml_is_read() {
        let read = upstream(
            "repo = \"laravel/rust\"\ntag = \"v0.2.0\" # the starter\ncommit = \"46f2\"\n\n[skills] # theirs\n\
             a-skill = \"e881\"\n",
        );
        assert_eq!(read.tag, "v0.2.0");
        assert_eq!(read.skills, vec![("a-skill".to_owned(), "e881".to_owned())]);
    }

    #[test]
    fn skills_of_the_starter_at_the_pinned_tag_pass_and_others_fail() {
        let tree = Tree::new(&[(".agents/skills/a/SKILL.md", "# A\n")]);
        let id = tree_id(&tree.root.join(".agents/skills/a")).unwrap();
        std::fs::write(
            tree.root.join("upstream.toml"),
            format!("tag = \"v0.2.0\"\n[skills]\na = \"{id}\"\nb = \"{id}\"\n"),
        )
        .unwrap();
        let found = skills(&tree.root, Some("0.2.0")).found().to_vec();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with(".agents/skills/b: not there"), "{found:?}");

        std::fs::write(tree.root.join(".agents/skills/a/SKILL.md"), "# A, edited\n").unwrap();
        let found = skills(&tree.root, Some("0.3.0")).found().to_vec();
        assert!(
            found.iter().any(|f| f.contains("pins laravel-rust =0.3.0")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|f| f.starts_with(".agents/skills/a: not the starter's")),
            "{found:?}"
        );
    }

    #[test]
    fn a_skill_kept_in_our_own_words_passes_with_its_reason() {
        let tree = Tree::new(&[(".agents/skills/a/SKILL.md", "# A, with our own line\n")]);
        let theirs = "0123456789abcdef0123456789abcdef01234567";
        let write = |ours: &str| {
            std::fs::write(
                tree.root.join("upstream.toml"),
                format!("tag = \"v0.2.0\"\n[skills]\na = \"{theirs}\"\n[ours]\n{ours}\n"),
            )
            .unwrap();
        };
        write("a = \"our components live elsewhere\"");
        assert!(skills(&tree.root, Some("0.2.0")).found().is_empty());

        std::fs::remove_dir_all(tree.root.join(".agents/skills/a")).unwrap();
        let found = skills(&tree.root, Some("0.2.0")).found().to_vec();
        assert!(
            found.iter().any(|f| f.starts_with(".agents/skills/a: not there")),
            "{found:?}"
        );
        std::fs::create_dir_all(tree.root.join(".agents/skills/a")).unwrap();
        std::fs::write(tree.root.join(".agents/skills/a/SKILL.md"), "# A, with our own line\n").unwrap();

        write("a = \"\"");
        let found = skills(&tree.root, Some("0.2.0")).found().to_vec();
        assert!(found.iter().any(|f| f.contains("say why")), "{found:?}");

        write("z = \"not the starter's\"");
        let found = skills(&tree.root, Some("0.2.0")).found().to_vec();
        assert!(found.iter().any(|f| f.contains("[ours] names z")), "{found:?}");
        assert!(
            found
                .iter()
                .any(|f| f.starts_with(".agents/skills/a: not the starter's")),
            "{found:?}"
        );
    }

    #[test]
    fn no_upstream_toml_fails() {
        let tree = Tree::new(&[("Cargo.toml", "")]);
        assert_eq!(skills(&tree.root, None).found().len(), 1);
    }
}
