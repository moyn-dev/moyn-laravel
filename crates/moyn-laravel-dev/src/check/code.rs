//! Reading Rust source as code: comments and the insides of literals taken out, so a check finds names, not words.

/// The first line on which `code` names `module` as a word, if any.
#[must_use]
pub fn line_naming(code: &str, module: &str) -> Option<usize> {
    code.lines()
        .position(|line| has_word(line, module))
        .map(|index| index + 1)
}

/// The first line on which `code` reaches the crate's module `module` by a path, if any: `crate::module`, a
/// `crate::{.., module, ..}` group, or `super::module` from a `mod.rs` (`super::super::module` from another file of
/// a module). A part of the module's own that has the same name, or a field or a variable, is no path to it.
#[must_use]
pub fn line_reaching(code: &str, module: &str, in_mod_rs: bool) -> Option<usize> {
    let up = if in_mod_rs { "super::" } else { "super::super::" };
    let mut found: Option<usize> = None;
    for root in ["crate::", up] {
        let mut from = 0;
        while let Some(at) = code[from..].find(root).map(|at| at + from) {
            from = at + root.len();
            let before = code[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ':' || c == '$') {
                continue;
            }
            for (name, at) in first_segments(code, from) {
                if name == module {
                    let line = code[..at].matches('\n').count() + 1;
                    found = Some(found.map_or(line, |seen| seen.min(line)));
                }
            }
        }
    }
    found
}

/// The first segment of each path that starts at `at`: one name, or each name of a `{..}` group.
fn first_segments(code: &str, at: usize) -> Vec<(&str, usize)> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let rest = &code[at..];
    if let Some(group) = rest.strip_prefix('{') {
        let mut depth = 0usize;
        let mut names = Vec::new();
        let mut expect = true;
        let mut word_start: Option<usize> = None;
        for (offset, c) in group.char_indices() {
            let place = at + 1 + offset;
            if is_part(c) {
                if expect && word_start.is_none() {
                    word_start = Some(place);
                }
                continue;
            }
            if let Some(start) = word_start.take() {
                if depth == 0 {
                    names.push((&code[start..place], start));
                }
                expect = false;
            }
            match c {
                '{' => depth += 1,
                '}' if depth == 0 => break,
                '}' => depth -= 1,
                ',' if depth == 0 => expect = true,
                _ => {}
            }
        }
        return names;
    }
    let end = rest.find(|c: char| !is_part(c)).unwrap_or(rest.len());
    if end == 0 { Vec::new() } else { vec![(&rest[..end], at)] }
}

/// Whether `word` stands in `line` as a whole word.
#[must_use]
pub fn has_word(line: &str, word: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(word).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        !before.is_some_and(is_part) && !after.is_some_and(is_part)
    })
}

/// The source with comments and the insides of string and char literals blanked, line breaks kept.
#[must_use]
pub fn code_of(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut code = String::with_capacity(source.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        if c == '/' && next == Some('/') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
        } else if c == '/' && next == Some('*') {
            at += 2;
            while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                if chars[at] == '\n' {
                    code.push('\n');
                }
                at += 1;
            }
            at += 2;
        } else if c == 'r'
            && raw_string_at(&chars, at + 1)
            && !chars
                .get(at.wrapping_sub(1))
                .is_some_and(|p| p.is_alphanumeric() || *p == '_')
        {
            let mut hashes = 0;
            at += 1;
            while chars.get(at) == Some(&'#') {
                hashes += 1;
                at += 1;
            }
            at += 1;
            let closing: Vec<char> = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
            while at < chars.len() && !chars[at..].starts_with(&closing) {
                if chars[at] == '\n' {
                    code.push('\n');
                }
                at += 1;
            }
            at += closing.len();
            code.push_str("\"\"");
        } else if c == '"' {
            at += 1;
            while at < chars.len() && chars[at] != '"' {
                if chars[at] == '\\' {
                    at += 1;
                }
                if chars.get(at) == Some(&'\n') {
                    code.push('\n');
                }
                at += 1;
            }
            at += 1;
            code.push_str("\"\"");
        } else if c == '\'' && next == Some('\\') {
            at += 3;
            while at < chars.len() && chars[at] != '\'' {
                at += 1;
            }
            at += 1;
            code.push_str("' '");
        } else if c == '\'' && chars.get(at + 2) == Some(&'\'') {
            at += 3;
            code.push_str("' '");
        } else {
            code.push(c);
            at += 1;
        }
    }
    code
}

/// Whether a raw string starts at `at`, just after its `r`: some `#`, then `"`. `r#type` is a raw identifier.
fn raw_string_at(chars: &[char], mut at: usize) -> bool {
    while chars.get(at) == Some(&'#') {
        at += 1;
    }
    chars.get(at) == Some(&'"')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_is_reached_by_a_path_not_by_a_word() {
        assert_eq!(line_reaching("use crate::events::Door;\n", "events", false), Some(1));
        assert_eq!(
            line_reaching("x\nuse crate::{audit, events::Door};\n", "events", false),
            Some(2)
        );
        assert_eq!(
            line_reaching("use crate::{\n    audit,\n    events,\n};\n", "events", false),
            Some(3)
        );
        assert_eq!(
            line_reaching("let x = crate::events::make();\n", "events", false),
            Some(1)
        );
        assert_eq!(
            line_reaching("use crate::{audit::{events, Filter}};\n", "events", false),
            None
        );
        assert_eq!(
            line_reaching("mod events;\npub use events::Made;\n", "events", true),
            None
        );
        assert_eq!(line_reaching("use super::events::Made;\n", "events", false), None);
        assert_eq!(line_reaching("use super::events::Made;\n", "events", true), Some(1));
        assert_eq!(
            line_reaching("use super::super::events::Made;\n", "events", false),
            Some(1)
        );
        assert_eq!(
            line_reaching("pub events: Vec<Event>,\nlet runs = 1;\n", "events", false),
            None
        );
        assert_eq!(line_reaching("use app::crate_events;\n", "events", false), None);
    }

    #[test]
    fn names_are_found_in_code_and_not_in_comments_or_strings() {
        let code = code_of("// crate::board::x in a comment\nlet s = \"board::y\";\nuse super::{audit, board};\n");
        assert_eq!(line_naming(&code, "board"), Some(3));
        assert_eq!(line_naming(&code, "work"), None);
        assert_eq!(
            line_naming(&code_of("const BOARD_READ: u8 = 1;\nlet keyboard = 2;"), "board"),
            None
        );
        assert_eq!(
            line_naming(&code_of("use crate::{\n    accounts::models::User,\n};"), "accounts"),
            Some(2)
        );
        assert_eq!(
            line_naming(&code_of("let s = r#\"board\"#;\nlet c = 'b';\nboard()"), "board"),
            Some(3)
        );
        assert_eq!(line_naming(&code_of("/* board\n board */ x"), "board"), None);
        assert_eq!(
            line_naming(&code_of("let r#type = 1;\nuse crate::board;"), "board"),
            Some(2)
        );
        assert_eq!(
            line_naming(&code_of("let q = '\\'';\nuse crate::board;"), "board"),
            Some(2)
        );
        assert_eq!(line_naming(&code_of("let s = \"a\\\n b\";\nboard"), "board"), Some(3));
    }
}
