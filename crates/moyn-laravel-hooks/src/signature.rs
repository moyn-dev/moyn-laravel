use hmac::{Hmac, KeyInit, Mac};
use laravel::http::HeaderMap;
use sha2::Sha256;

/// How a source proves a post: checked over the raw bytes, before anything is parsed.
pub trait Signature: Send + Sync + 'static {
    /// Whether `headers` prove `body` came from the source. Compare in constant time.
    fn holds(&self, headers: &HeaderMap, body: &[u8]) -> bool;
}

/// An HMAC-SHA256 of the body under a shared secret, in hex, in one header after a prefix (GitHub's
/// `X-Hub-Signature-256: sha256=…`). Compared in constant time.
#[derive(Clone)]
pub struct HmacSha256 {
    secret: Vec<u8>,
    header: String,
    prefix: String,
}

impl HmacSha256 {
    /// Checks `header`, which holds `prefix` and then the hex MAC of the body under `secret`. An empty secret
    /// proves nothing.
    #[must_use]
    pub fn new(secret: impl Into<Vec<u8>>, header: impl Into<String>, prefix: impl Into<String>) -> Self {
        Self {
            secret: secret.into(),
            header: header.into().to_ascii_lowercase(),
            prefix: prefix.into(),
        }
    }

    /// The header's value for `body`, as the source would send it.
    #[must_use]
    pub fn sign(&self, body: &[u8]) -> String {
        format!("{}{}", self.prefix, hex::encode(self.mac(body).finalize().into_bytes()))
    }

    /// The header the signature is sent in, in lower case.
    #[must_use]
    pub fn header(&self) -> &str {
        &self.header
    }

    fn mac(&self, body: &[u8]) -> Hmac<Sha256> {
        let mut mac =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&self.secret).expect("an HMAC takes a key of any length");
        mac.update(body);
        mac
    }
}

impl Signature for HmacSha256 {
    fn holds(&self, headers: &HeaderMap, body: &[u8]) -> bool {
        // An empty secret proves nothing: a door with no secret set is shut...
        if self.secret.is_empty() {
            return false;
        }
        let Some(sent) = headers
            .get(self.header.as_str())
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix(self.prefix.as_str()))
            .and_then(|hex| hex::decode(hex).ok())
        else {
            return false;
        };

        self.mac(body).verify_slice(&sent).is_ok()
    }
}
