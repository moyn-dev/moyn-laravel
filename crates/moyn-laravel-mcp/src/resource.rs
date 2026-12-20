//! The endpoint as an OAuth protected resource (RFC 9728): its metadata documents, the guard before every message,
//! the challenge on every `401`, and the mark on the requests it hands to routes.

use std::future::Future;
use std::pin::Pin;

use laravel::auth::RequestGuard;
use laravel::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE,
    ALLOW, WWW_AUTHENTICATE,
};
use laravel::http::{Method, StatusCode};
use laravel::prelude::*;
use serde_json::json;

/// Where RFC 9728 keeps a resource's metadata: this, then the resource's path.
pub(crate) const WELL_KNOWN: &str = "/.well-known/oauth-protected-resource";

/// What a guard said of a request.
pub(crate) enum Verdict {
    /// It names someone: the message goes on.
    Let,
    /// It names no one, or refused the token with a `401`: the endpoint answers its own `401`.
    Refuse,
}

/// The application's guard, its type erased: resolved from the container on each message.
pub(crate) type Check =
    for<'a> fn(&'a mut Request) -> Pin<Box<dyn Future<Output = laravel::Result<Verdict>> + Send + 'a>>;

pub(crate) fn check<G: RequestGuard>(
    request: &mut Request,
) -> Pin<Box<dyn Future<Output = laravel::Result<Verdict>> + Send + '_>> {
    Box::pin(async move {
        let guard = laravel::resolve::<G>().await?;
        match guard.user(request).await {
            Ok(Some(_)) => Ok(Verdict::Let),
            Ok(None) => Ok(Verdict::Refuse),
            Err(error) if error.status() == StatusCode::UNAUTHORIZED => Ok(Verdict::Refuse),
            Err(error) => Err(error),
        }
    })
}

/// The endpoint's addresses, built once from `APP_URL` when the application starts, never from a request's `Host`.
#[derive(Debug, Clone)]
pub(crate) struct Resource {
    /// The endpoint's own address, such as `https://example.com/mcp`: the resource, and what [`through`] says.
    pub(crate) address: String,
    /// Where its metadata lies, named in every challenge.
    pub(crate) metadata: String,
    /// The path of that metadata on this server.
    pub(crate) metadata_path: String,
    /// The one authorization server that issues its tokens, `APP_URL` unless the application names another.
    pub(crate) authorization_server: String,
    /// The one scope a client asks for.
    pub(crate) scope: String,
}

impl Resource {
    pub(crate) fn new(app_url: &str, path: &str, authorization_server: Option<&str>, scope: &str) -> Self {
        let base = app_url.trim_end_matches('/');
        let address = format!("{base}{path}");
        // RFC 9728 3.1: the well-known part goes between the host and the resource's whole path, `APP_URL`'s own
        // path too, and a resource at the root adds no trailing slash...
        let after_scheme = address.find("://").map_or(0, |at| at + 3);
        let (origin, resource_path) = match address[after_scheme..].find('/') {
            Some(at) => address.split_at(after_scheme + at),
            None => (address.as_str(), ""),
        };
        let metadata_path = match resource_path {
            "" | "/" => WELL_KNOWN.to_owned(),
            path => format!("{WELL_KNOWN}{path}"),
        };

        Self {
            metadata: format!("{origin}{metadata_path}"),
            address,
            metadata_path,
            authorization_server: authorization_server.unwrap_or(base).trim_end_matches('/').to_owned(),
            scope: scope.to_owned(),
        }
    }

    /// Whether `path` is one of the two addresses of the metadata: under the resource's path, or bare.
    pub(crate) fn is_metadata(&self, path: &str) -> bool {
        path == self.metadata_path || path == WELL_KNOWN
    }

    /// The metadata document, which any origin may read: it takes no cookie and says nothing secret.
    pub(crate) fn document(&self, method: &Method) -> Response {
        let response = match *method {
            Method::GET | Method::HEAD => Response::new(Json(json!({
                "resource": self.address,
                "authorization_servers": [self.authorization_server],
                "scopes_supported": [self.scope],
                "bearer_methods_supported": ["header"],
            }))),
            Method::OPTIONS => Response::new(StatusCode::NO_CONTENT)
                .with_header(ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
                .with_header(ACCESS_CONTROL_ALLOW_HEADERS, "*")
                .with_header(ACCESS_CONTROL_MAX_AGE, "86400"),
            _ => Response::new(StatusCode::METHOD_NOT_ALLOWED).with_header(ALLOW, "GET, HEAD, OPTIONS"),
        };

        response.with_header(ACCESS_CONTROL_ALLOW_ORIGIN, "*")
    }

    /// The `WWW-Authenticate` of a `401`: where to learn how to sign in, the scope to ask for, and `invalid_token`
    /// when a token was sent and refused.
    pub(crate) fn challenge(&self, token_sent: bool) -> String {
        let mut challenge = format!(
            r#"Bearer resource_metadata="{}", scope="{}""#,
            self.metadata, self.scope
        );
        if token_sent {
            challenge.push_str(r#", error="invalid_token""#);
        }
        challenge
    }

    /// A `401` with this resource's challenge.
    pub(crate) fn refuse(&self, response: Response, token_sent: bool) -> Response {
        response
            .with_status(StatusCode::UNAUTHORIZED)
            .with_header(WWW_AUTHENTICATE, self.challenge(token_sent))
    }
}

/// The mark the endpoint sets on a request it serves, and on each request it hands to a tool's route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Through(pub(crate) String);

/// The address of the MCP endpoint a request came through, such as `https://example.com/mcp`, or `None` when it
/// came straight to the route.
///
/// The endpoint sets it on its own request before its guard runs, and on every request it hands to a tool's route.
/// A client can't set it: it lives in the request's extensions, not in a header. A guard reads it to open a token
/// that is meant for the endpoint alone, an audience, only on a request that came through it.
#[must_use]
pub fn through(request: &Request) -> Option<&str> {
    request.extension::<Through>().map(|mark| mark.0.as_str())
}

#[cfg(test)]
mod tests {
    use super::Resource;

    #[test]
    fn addresses_come_from_the_app_url_and_the_path() {
        let resource = Resource::new("https://example.com/", "/mcp", None, "mcp");
        assert_eq!(resource.address, "https://example.com/mcp");
        assert_eq!(
            resource.metadata,
            "https://example.com/.well-known/oauth-protected-resource/mcp"
        );
        assert_eq!(resource.authorization_server, "https://example.com");
        assert!(resource.is_metadata("/.well-known/oauth-protected-resource/mcp"));
        assert!(resource.is_metadata("/.well-known/oauth-protected-resource"));
        assert!(!resource.is_metadata("/.well-known/oauth-protected-resource/other"));
    }

    #[test]
    fn the_well_known_part_goes_before_the_whole_path() {
        let resource = Resource::new("https://example.com/studio", "/mcp", None, "mcp");
        assert_eq!(resource.address, "https://example.com/studio/mcp");
        assert_eq!(
            resource.metadata,
            "https://example.com/.well-known/oauth-protected-resource/studio/mcp"
        );
        assert!(resource.is_metadata("/.well-known/oauth-protected-resource/studio/mcp"));

        let root = Resource::new("https://example.com", "/", None, "mcp");
        assert_eq!(root.address, "https://example.com/");
        assert_eq!(
            root.metadata,
            "https://example.com/.well-known/oauth-protected-resource"
        );
    }

    #[test]
    fn a_challenge_says_invalid_token_only_when_a_token_was_sent() {
        let resource = Resource::new("https://example.com", "/mcp", Some("https://login.example/"), "mcp");
        assert_eq!(resource.authorization_server, "https://login.example");
        assert_eq!(
            resource.challenge(false),
            r#"Bearer resource_metadata="https://example.com/.well-known/oauth-protected-resource/mcp", scope="mcp""#
        );
        assert!(resource.challenge(true).ends_with(r#", error="invalid_token""#));
    }
}
