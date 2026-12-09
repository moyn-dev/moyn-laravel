//! Posts for tests, and a recorded post replayed: signed with the test's secret, since the recording's own signature
//! was made under a secret the test does not hold.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::HmacSha256;

/// A post as a source would send it: where to, its headers and its body.
#[derive(Debug, Clone)]
pub struct Delivery {
    /// The door's path, such as `/hooks/github`.
    pub path: String,
    /// The headers, names in lower case.
    pub headers: Vec<(String, String)>,
    /// The body, as signed.
    pub body: String,
}

/// A post kept as it came, in a JSON file: `{ "source", "headers": { name: value }, "body": <JSON> }`.
#[derive(Debug, Clone, Deserialize)]
pub struct Recorded {
    /// The source's name.
    pub source: String,
    /// The headers it came with.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The body, as JSON.
    pub body: Value,
}

impl Delivery {
    /// A GitHub delivery of `event` with the id `delivery`, signed under `secret`.
    #[must_use]
    pub fn github(secret: &str, event: &str, delivery: &str, payload: &Value) -> Self {
        let body = payload.to_string();
        let signature = github_signature(secret, body.as_bytes());

        Self {
            path: "/hooks/github".to_owned(),
            headers: vec![
                ("content-type".to_owned(), "application/json".to_owned()),
                ("x-github-event".to_owned(), event.to_owned()),
                ("x-github-delivery".to_owned(), delivery.to_owned()),
                ("x-hub-signature-256".to_owned(), signature),
            ],
            body,
        }
    }

    /// A recorded GitHub post from `path`, signed anew under `secret`.
    ///
    /// # Panics
    ///
    /// When the file can't be read or isn't a recorded post.
    #[must_use]
    pub fn replay_github(path: impl AsRef<Path>, secret: &str) -> Self {
        let text = std::fs::read_to_string(path.as_ref()).expect("a recorded post can be read");
        let recorded: Recorded = serde_json::from_str(&text).expect("a recorded post is JSON");
        let header = |name: &str| {
            recorded
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        let mut delivery = Self::github(
            secret,
            &header("x-github-event"),
            &header("x-github-delivery"),
            &recorded.body,
        );
        // The rest of the recorded headers go along, the signature and content type excepted.
        for (name, value) in &recorded.headers {
            let name = name.to_ascii_lowercase();
            if !delivery.headers.iter().any(|(kept, _)| *kept == name)
                && name != "x-hub-signature"
                && name != "content-length"
            {
                delivery.headers.push((name, value.clone()));
            }
        }

        delivery
    }

    /// The same post with its body changed after it was signed.
    #[must_use]
    pub fn tampered(mut self) -> Self {
        self.body.push(' ');
        self
    }
}

/// `X-Hub-Signature-256` for `body` under `secret`.
#[must_use]
pub fn github_signature(secret: &str, body: &[u8]) -> String {
    HmacSha256::new(secret, "x-hub-signature-256", "sha256=").sign(body)
}
