//! A tool's answer in MCP's own content blocks, for a route that has more to give than JSON: a picture, say.

use base64::Engine as _;
use laravel::http::header::{ACCEPT, CONTENT_TYPE};
use laravel::prelude::*;
use serde_json::{Value, json};

/// The media type of a [`ToolResult`]. The endpoint asks every route for it first, and passes an answer of this type
/// on as the call's result, block for block.
pub const TOOL_RESULT: &str = "application/vnd.moyn.mcp-tool-result+json";

/// A route's answer as MCP content blocks: text, images, and a structured value beside them. A route that serves
/// other clients too answers this only when [`asks_for_tool_result`] says the caller wants it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolResult {
    content: Vec<Value>,
    structured: Option<Value>,
}

impl ToolResult {
    /// A result with no block yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A text block.
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.content.push(json!({ "type": "text", "text": text.into() }));
        self
    }

    /// An image block: the bytes of an image of `mime_type`, such as `image/png`, which the endpoint sends in base64.
    #[must_use]
    pub fn image(mut self, bytes: &[u8], mime_type: impl Into<String>) -> Self {
        self.content.push(json!({
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            "mimeType": mime_type.into(),
        }));
        self
    }

    /// The structured value beside the blocks; MCP wants a JSON object here. Give it as text too, for clients that
    /// read only the blocks.
    #[must_use]
    pub fn structured(mut self, value: Value) -> Self {
        self.structured = Some(value);
        self
    }
}

impl IntoResponse for ToolResult {
    fn into_response(self) -> Response {
        let mut body = json!({ "content": self.content });
        if let Some(structured) = self.structured {
            body["structuredContent"] = structured;
        }
        Json(body).into_response().with_header(CONTENT_TYPE, TOOL_RESULT)
    }
}

/// Whether the request asks for a [`ToolResult`], as the MCP endpoint's requests do. A media type given `q=0` is
/// one the caller refuses.
#[must_use]
pub fn asks_for_tool_result(request: &Request) -> bool {
    request.header(ACCEPT).is_some_and(|accept| {
        accept.split(',').any(|kind| {
            let mut parts = kind.split(';').map(str::trim);
            parts.next().is_some_and(|name| name.eq_ignore_ascii_case(TOOL_RESULT))
                && !parts.any(|part| part.strip_prefix("q=").is_some_and(|q| q.parse::<f32>() == Ok(0.0)))
        })
    })
}
