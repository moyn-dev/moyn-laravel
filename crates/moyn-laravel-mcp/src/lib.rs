//! A stateless MCP endpoint (JSON-RPC over HTTP POST) whose tools are the application's own routes.
//!
//! Each tool names a route and the input struct the route validates; the tool's JSON schema is derived from that
//! struct with `schemars`, never written by hand. A call becomes a request to the route and goes through the real
//! router, so the route's middleware, its guard and its policies run as they do for any other client. The endpoint
//! is a global middleware: global middleware run before routing, so it may hand the router a request of its own.
//!
//! A route answers JSON, which becomes the call's text and structured content; or, asked for it, a [`ToolResult`]
//! of MCP's own blocks, such as an image beside its text.
//!
//! A tool may also name the type its route answers ([`Tool::answers`]): `tools/list` then gives its `outputSchema`,
//! derived from that type as serde writes it, and a call carries structured content only when it succeeds.
//!
//! # What is open and what is guarded
//!
//! Without a guard, the endpoint has none of its own; each tool's route has. So `initialize`, `ping` and
//! `tools/list` answer anyone who can reach the path, signed in or not: the server's name and version, and every tool
//! with its description and input schema. Write nothing in a tool's description you would not show a stranger. A
//! `tools/call` runs the route with the caller's `Authorization` header and nothing else that proves who they are (no
//! cookie, so no session), and a route that answers `401` makes the whole call answer `401` with the route's
//! `WWW-Authenticate`, so a client can sign in.
//!
//! [`McpServiceProvider::guard`] puts a guard of the application's before the whole endpoint and makes it an OAuth
//! protected resource (RFC 9728): it serves its metadata, every `401` it sends names that metadata and its scope, and
//! [`through`] marks each request that came through it. Every address it gives is built from `APP_URL`, never from a
//! request's `Host`.
//!
//! A message must be `Content-Type: application/json`, which a page elsewhere can't send without a CORS preflight,
//! and a request with an `Origin` header must come from the endpoint's own origin: that stops a web page in a
//! browser from driving the endpoint, as the MCP spec asks against DNS rebinding. It stops no client outside a
//! browser, which sends any `Origin` or none: there the token is the only wall.
//!
//! The endpoint asks each route for [`TOOL_RESULT`] first, a media type in our own vendor tree
//! (`application/vnd.moyn.…`). It is a word between the endpoint and the application's own routes, never sent to an
//! MCP client, so it is not registered; a route that never answers it is served as JSON.

#![warn(missing_docs)]

mod endpoint;
mod resource;
mod result;
mod tool;

use std::sync::Arc;

use laravel::auth::RequestGuard;
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use resource::through;
pub use result::{TOOL_RESULT, ToolResult, asks_for_tool_result};
pub use schemars::JsonSchema;
pub use tool::{NoInput, Tool};

use crate::endpoint::Endpoint;
use crate::resource::{Check, Resource};

/// The protocol versions the endpoint speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];

/// The scope a client asks for unless the application names another.
pub const SCOPE: &str = "mcp";

/// The largest JSON-RPC message the endpoint reads unless set: 1 MiB, room for most tools' arguments.
pub const LARGEST_MESSAGE: usize = 1 << 20;

/// Serves MCP at a path, `/mcp` unless set, with the tools given.
#[derive(Debug)]
pub struct McpServiceProvider {
    server: Server,
}

#[derive(Debug, Clone)]
pub(crate) struct Server {
    pub(crate) path: String,
    pub(crate) largest_message: usize,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) tools: Vec<Tool>,
    pub(crate) guard: Option<Check>,
    pub(crate) authorization_server: Option<String>,
    pub(crate) scope: String,
}

impl McpServiceProvider {
    /// An endpoint that names itself `name` at `version` to clients, with no tool yet.
    #[must_use]
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            server: Server {
                path: "/mcp".to_owned(),
                largest_message: LARGEST_MESSAGE,
                name: name.into(),
                version: version.into(),
                tools: Vec::new(),
                guard: None,
                authorization_server: None,
                scope: SCOPE.to_owned(),
            },
        }
    }

    /// Serve at `path`, `/mcp` unless set.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.server.path = path.into();
        self
    }

    /// Read messages of up to this many bytes, [`LARGEST_MESSAGE`] unless set. A tool that takes a file in base64
    /// needs a third more than the file, and its route a [`LimitBody`](laravel::http::middleware::LimitBody) as large.
    #[must_use]
    pub fn largest_message(mut self, bytes: usize) -> Self {
        self.server.largest_message = bytes;
        self
    }

    /// Let no message in, `initialize` and `tools/list` too, unless guard `G` names who sends it.
    ///
    /// The guard runs before the endpoint reads a message, on a request already marked with [`through`]. A refused
    /// message is answered `401` with a challenge that names the endpoint's metadata and its scope, and
    /// `error="invalid_token"` when a bearer token was sent. A guard's error other than a `401`, such as a store
    /// that is down, is the answer as it is. Each tool's route still runs its own guard.
    ///
    /// A guard, or [`authorization_server`](Self::authorization_server), makes the endpoint a protected resource
    /// (RFC 9728): it serves its metadata at `/.well-known/oauth-protected-resource` followed by its path, and at
    /// `/.well-known/oauth-protected-resource` alone, and puts its challenge on every `401` it sends, its own or a
    /// route's. Every address in them is built from `APP_URL`, never from a request's `Host`.
    #[must_use]
    pub fn guard<G: RequestGuard>(mut self) -> Self {
        self.server.guard = Some(resource::check::<G>);
        self
    }

    /// Name the authorization server that issues the endpoint's tokens, `APP_URL` unless set. Without a
    /// [`guard`](Self::guard) the endpoint serves its metadata and challenges a route's `401`, but lets every
    /// message in as before.
    #[must_use]
    pub fn authorization_server(mut self, issuer: impl Into<String>) -> Self {
        self.server.authorization_server = Some(issuer.into());
        self
    }

    /// The scope a client asks for, [`SCOPE`] unless set: named in the metadata and in every challenge.
    #[must_use]
    pub fn scope(mut self, scope: impl Into<String>) -> Self {
        self.server.scope = scope.into();
        self
    }

    /// Offer `tool`.
    #[must_use]
    pub fn tool(mut self, tool: Tool) -> Self {
        self.server.tools.push(tool);
        self
    }
}

impl ServiceProvider for McpServiceProvider {
    fn register(&self, app: &mut Registrar) {
        let server = &self.server;
        let resource = Resource::new(
            &app.config().app.url,
            &server.path,
            server.authorization_server.as_deref(),
            &server.scope,
        );
        let protected = server.guard.is_some() || server.authorization_server.is_some();
        app.middleware().append(Endpoint {
            server: Arc::new(server.clone()),
            resource: Arc::new(resource),
            protected,
        });
    }
}
