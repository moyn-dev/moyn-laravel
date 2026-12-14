//! Reading and writing a `.env` file's text, line by line, keeping what it does not touch.

/// The value of `key` in a `.env` file's text, without quotes.
#[must_use]
pub fn env_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().trim_matches('"').to_owned())
    })
}

/// The `.env` text with `key` set to `value`: the line replaced, or added at the end.
#[must_use]
pub fn with_env_value(text: &str, key: &str, value: &str) -> String {
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|line| match line.split_once('=') {
            Some((name, _)) if name.trim() == key => {
                found = true;
                format!("{key}={value}")
            }
            _ => line.to_owned(),
        })
        .collect();
    if !found {
        lines.push(format!("{key}={value}"));
    }
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_read_without_quotes_and_set_in_place_or_at_the_end() {
        let text = "APP_NAME=\"Shop\"\nAPP_KEY=\n";
        assert_eq!(env_value(text, "APP_NAME").as_deref(), Some("Shop"));
        assert_eq!(env_value(text, "APP_KEY").as_deref(), Some(""));
        assert_eq!(env_value(text, "DEV_NAME"), None);
        assert_eq!(with_env_value(text, "APP_KEY", "k"), "APP_NAME=\"Shop\"\nAPP_KEY=k\n");
        assert_eq!(
            with_env_value(text, "DEV_NAME", "x"),
            "APP_NAME=\"Shop\"\nAPP_KEY=\nDEV_NAME=x\n"
        );
    }
}
