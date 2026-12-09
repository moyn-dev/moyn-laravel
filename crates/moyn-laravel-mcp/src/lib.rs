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
//! # What is open and what is guarded
//!
//! The endpoint has no guard of its own; each tool's route has. So `initialize`, `ping` and `tools/list` answer
//! anyone who can reach the path, signed in or not: the server's name and version, and every tool with its
//! description and input schema. Write nothing in a tool's description you would not show a stranger. A `tools/call`
//! runs the route with the caller's `Authorization` header and nothing else that proves who they are (no cookie, so
//! no session), and a route that answers `401` makes the whole call answer `401` with the route's
//! `WWW-Authenticate`, so a client can sign in.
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
mod result;
mod tool;

use std::sync::Arc;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use result::{TOOL_RESULT, ToolResult, asks_for_tool_result};
pub use schemars::JsonSchema;
pub use tool::{NoInput, Tool};

use crate::endpoint::Endpoint;

/// The protocol versions the endpoint speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];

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

    /// Offer `tool`.
    #[must_use]
    pub fn tool(mut self, tool: Tool) -> Self {
        self.server.tools.push(tool);
        self
    }
}

impl ServiceProvider for McpServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.middleware().append(Endpoint(Arc::new(self.server.clone())));
    }
}
