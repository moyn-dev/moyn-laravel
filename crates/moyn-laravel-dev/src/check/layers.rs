//! The layers of one crate, a folder per module under `src/`: a module names only the modules below it, and only
//! through their `mod.rs`. "Only through `mod.rs`" is the compiler's to hold once every part of a module is private:
//! this check holds that they are.

use std::path::Path;

use super::{Problems, code_of, files, line_reaching, read, shown};

/// Check the layers from `modules`: each module, lowest first, with the modules it may use.
pub fn layers(root: impl AsRef<Path>, modules: &[(&str, &[&str])]) -> Problems {
    let root = root.as_ref();
    let mut problems = Problems::new("A module reaches past the layers (tests/checks.rs lists them)");
    for (module, may_use) in modules {
        let dir = root.join("src").join(module);
        if !dir.join("mod.rs").exists() {
            problems.push(format!("src/{module}/mod.rs: the module is listed but not there"));
            continue;
        }
        for file in files(&dir, Some("rs")) {
            let code = code_of(&std::fs::read_to_string(&file).unwrap_or_default());
            let in_mod_rs = file.file_name().is_some_and(|name| name == "mod.rs");
            for (other, _) in modules {
                if other == module || may_use.contains(other) {
                    continue;
                }
                if let Some(line) = line_reaching(&code, other, in_mod_rs) {
                    problems.push(format!(
                        "{}:{line}: names `{other}`, which it may not use",
                        shown(root, &file)
                    ));
                }
            }
        }
        let mod_rs = format!("src/{module}/mod.rs");
        for (number, line) in code_of(&read(root, &mod_rs).unwrap_or_default()).lines().enumerate() {
            let line = line.trim();
            if line.starts_with("pub") && line.contains("mod ") {
                problems.push(format!(
                    "{mod_rs}:{}: `{line}`: a part is public, so others reach past mod.rs; hand out what they need \
                     with `pub use`",
                    number + 1
                ));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::versions::tests::Tree;

    const MODULES: &[(&str, &[&str])] = &[("audit", &[]), ("board", &["audit"])];

    #[test]
    fn modules_that_keep_to_their_layers_pass() {
        let tree = Tree::new(&[
            ("src/audit/mod.rs", "mod models;\npub use models::Entry;\n"),
            ("src/audit/models.rs", "// the board writes here\npub struct Entry;\n"),
            ("src/board/mod.rs", "use crate::audit::Entry;\n"),
        ]);
        assert_eq!(layers(&tree.root, MODULES).found(), &[] as &[String]);
    }

    #[test]
    fn a_lower_module_naming_a_higher_one_and_a_public_part_fail() {
        let tree = Tree::new(&[
            ("src/audit/mod.rs", "pub mod models;\n"),
            ("src/audit/models.rs", "use crate::board::Line;\n"),
            ("src/board/mod.rs", ""),
        ]);
        let found = layers(&tree.root, MODULES).found().to_vec();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("src/audit/models.rs:1: names `board`"));
        assert!(found[1].starts_with("src/audit/mod.rs:1: `pub mod models;`"));
    }

    #[test]
    fn a_part_field_or_variable_of_the_same_name_is_not_the_module() {
        let tree = Tree::new(&[
            ("src/audit/mod.rs", "mod board;\npub use board::Entry;\n"),
            ("src/audit/board.rs", "pub struct Entry { pub board: i64 }\n"),
            ("src/audit/models.rs", "use super::board::Entry;\n"),
            ("src/board/mod.rs", ""),
        ]);
        assert_eq!(layers(&tree.root, MODULES).found(), &[] as &[String]);
    }

    #[test]
    fn a_listed_module_that_is_not_there_fails() {
        let tree = Tree::new(&[("src/audit/mod.rs", "")]);
        assert_eq!(layers(&tree.root, MODULES).found().len(), 1);
    }
}
