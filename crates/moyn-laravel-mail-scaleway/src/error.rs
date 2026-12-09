use std::fmt;

use laravel::http::client;
use serde_json::Value;

/// What Scaleway's answer says went wrong, read from its status and its error `type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
    /// Scaleway doesn't know the key, or the key has expired.
    Key,
    /// The key is valid but may not send email in the Project.
    Permission,
    /// The sender's domain isn't one the Project has verified.
    SenderDomain,
    /// The Project's quota or rate limit is used up.
    Quota,
    /// Scaleway found a field invalid, such as an address or an attachment's type.
    Invalid,
    /// Any other answer, such as an outage.
    Other,
}

impl Failure {
    const fn says(self) -> &'static str {
        match self {
            Self::Key => "the secret key was refused; check `SCALEWAY_SECRET_KEY`",
            Self::Permission => {
                "the key may not send email in this Project; give it the right to send transactional email, or check `SCALEWAY_PROJECT_ID`"
            }
            Self::SenderDomain => "the sender's domain isn't verified in the Project",
            Self::Quota => "the Project's sending quota is used up",
            Self::Invalid => "the email has an invalid field",
            Self::Other => "the request failed",
        }
    }
}

/// Scaleway's refusal of an email.
///
/// Its source is the HTTP client's error for the response, so a queued email fails for good on a 4xx other than
/// 408, 409 or 429, and retries on the rest, as with the framework's own transports.
#[derive(Debug)]
pub struct Rejection {
    failure: Failure,
    status: u16,
    message: String,
    response: client::Error,
}

impl Rejection {
    pub(crate) fn new(response: client::Response) -> Self {
        let status = response.status().as_u16();
        let body = response.json::<Value>().unwrap_or(Value::Null);
        let mut message = body
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| response.text().trim().to_owned(), str::to_owned);
        let details = arguments(&body)
            .map(|(argument, help)| {
                if help.is_empty() {
                    argument.to_owned()
                } else {
                    format!("{argument}: {help}")
                }
            })
            .collect::<Vec<_>>();
        if !details.is_empty() {
            message = format!("{message}; {}", details.join("; "));
        }

        Self {
            failure: classify(status, &body),
            status,
            message,
            response: client::Error::Status(Box::new(response)),
        }
    }

    /// What went wrong.
    #[must_use]
    pub const fn failure(&self) -> Failure {
        self.failure
    }

    /// The response's HTTP status.
    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status
    }

    /// Scaleway's own message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Scaleway rejected the email with HTTP {}: {}",
            self.status,
            self.failure.says()
        )?;
        if !self.message.is_empty() {
            write!(f, " (Scaleway: {})", self.message)?;
        }

        Ok(())
    }
}

impl std::error::Error for Rejection {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.response)
    }
}

/// Scaleway's errors carry a `type` (its SDKs name them `denied_authentication`, `permissions_denied`,
/// `quotas_exceeded`, `invalid_arguments`, ...); the status decides when the type is missing. The API documents no
/// type for a sender's domain that isn't verified, so an answer is taken as one about it when it names a domain and
/// points at the `from` field, or names a domain and no recipient's field.
fn classify(status: u16, body: &Value) -> Failure {
    match body.get("type").and_then(Value::as_str) {
        Some("denied_authentication") => return Failure::Key,
        Some("quotas_exceeded") => return Failure::Quota,
        _ => {}
    }
    match status {
        401 => Failure::Key,
        429 => Failure::Quota,
        400..500 if about_the_sender_domain(body) => Failure::SenderDomain,
        _ if body.get("type").and_then(Value::as_str) == Some("permissions_denied") => Failure::Permission,
        403 => Failure::Permission,
        400 | 422 => Failure::Invalid,
        _ => Failure::Other,
    }
}

/// Each argument the answer names, with its help: `details[].argument_name` and `help_message` (or `reason`) of an
/// `invalid_arguments` answer, and the keys of `fields` of an `invalid_request_error`.
fn arguments(body: &Value) -> impl Iterator<Item = (&str, String)> {
    let details = body
        .get("details")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|detail| {
            let argument = detail.get("argument_name")?.as_str()?;
            let help = ["help_message", "reason"]
                .iter()
                .find_map(|key| detail.get(*key).and_then(Value::as_str))
                .unwrap_or_default();
            Some((argument, help.to_owned()))
        });
    let fields = body
        .get("fields")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(field, problems)| {
            let help = problems
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            (field.as_str(), help)
        });

    details.chain(fields)
}

fn about_the_sender_domain(body: &Value) -> bool {
    if !names_a_domain(body) {
        return false;
    }
    // `from`, `from.email`, `to[0].email`, ...
    let field = |argument: &str, name: &str| {
        argument
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '[']))
    };
    let arguments = arguments(body).map(|(argument, _)| argument).collect::<Vec<_>>();
    if arguments.iter().any(|argument| field(argument, "from")) {
        return true;
    }

    !arguments
        .iter()
        .any(|argument| ["to", "cc", "bcc"].iter().any(|name| field(argument, name)))
}

fn names_a_domain(body: &Value) -> bool {
    match body {
        Value::String(text) => text.to_ascii_lowercase().contains("domain"),
        Value::Array(items) => items.iter().any(names_a_domain),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| key.to_ascii_lowercase().contains("domain") || names_a_domain(value)),
        _ => false,
    }
}
