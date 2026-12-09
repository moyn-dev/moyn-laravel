use std::fmt;

use laravel::http::client;
use serde_json::Value;

/// Mailpit's refusal of an email, such as an address it can't read (`400`), an email over its size limit (`413`), or
/// too many at once (`503`).
///
/// Its source is the HTTP client's error for the response, so a queued email fails for good on a 4xx other than
/// 408, 409 or 429, and retries on the rest, as with the framework's own transports.
#[derive(Debug)]
pub struct Rejection {
    status: u16,
    message: String,
    response: client::Error,
}

impl Rejection {
    pub(crate) fn new(response: client::Response) -> Self {
        let status = response.status().as_u16();
        let message = response
            .json::<Value>()
            .ok()
            .and_then(|body| body.get("Error").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| response.text().trim().to_owned());

        Self {
            status,
            message,
            response: client::Error::Status(Box::new(response)),
        }
    }

    /// The response's HTTP status.
    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status
    }

    /// Mailpit's own message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mailpit rejected the email with HTTP {}", self.status)?;
        if !self.message.is_empty() {
            write!(f, ": {}", self.message)?;
        }

        Ok(())
    }
}

impl std::error::Error for Rejection {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.response)
    }
}
