//! The endpoint: JSON-RPC in, one route call per tool call, JSON-RPC out.

use std::sync::Arc;

use http_body_util::LengthLimitError;
use laravel::axum::body::{Body, to_bytes};
use laravel::axum::extract::OriginalUri;
use laravel::http::header::{ACCEPT, ALLOW, CONTENT_TYPE, ORIGIN, WWW_AUTHENTICATE};
use laravel::http::{HeaderValue, Method, Middleware, Next, StatusCode};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::resource::{Resource, Through, Verdict};
use crate::{PROTOCOL_VERSIONS, Server, TOOL_RESULT, Tool};

/// The largest answer of a route the endpoint passes on.
const LARGEST_ANSWER: usize = 8 << 20;

/// The caller's headers a tool's request keeps: who calls and through which proxy. Not cookies, so a session never
/// rides along, and nothing about the outer body, such as its encoding or length.
const CARRIED: &[&str] = &[
    "authorization",
    "user-agent",
    "accept-language",
    "x-request-id",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "host",
];

/// What a tool's request accepts: a route's own content blocks first, else JSON.
const ASKED: &str = "application/vnd.moyn.mcp-tool-result+json, application/json;q=0.9";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// A server error of JSON-RPC's own range: the message is larger than the endpoint reads.
const TOO_LARGE: i64 = -32000;
/// A server error of JSON-RPC's own range: the caller is not signed in.
const UNAUTHENTICATED: i64 = -32001;

pub(crate) struct Endpoint {
    pub(crate) server: Arc<Server>,
    pub(crate) resource: Arc<Resource>,
    /// Whether the endpoint is a protected resource: it serves its metadata and challenges every `401`.
    pub(crate) protected: bool,
}

impl Middleware for Endpoint {
    async fn handle(&self, mut request: Request, next: Next) -> laravel::Result<Response> {
        if self.protected && self.resource.is_metadata(request.path()) {
            return Ok(self.resource.document(request.method()));
        }
        if request.path() != self.server.path {
            return Ok(next.run(request).await);
        }
        if request.method() != Method::POST {
            return Ok(Response::new(StatusCode::METHOD_NOT_ALLOWED).with_header(ALLOW, "POST"));
        }
        // A page elsewhere may not post here: a JSON body needs a preflight, and a browser's Origin must be ours...
        if !request
            .header(CONTENT_TYPE)
            .is_some_and(|kind| kind.starts_with("application/json"))
        {
            return Ok(Response::new(StatusCode::UNSUPPORTED_MEDIA_TYPE));
        }
        if request.header(ORIGIN).is_some_and(|origin| origin != request.origin()) {
            return Ok(Response::new(StatusCode::FORBIDDEN));
        }

        // The mark comes first, so the guard below sees a request that came through the endpoint...
        request.extensions_mut().insert(Through(self.resource.address.clone()));
        let token_sent = request.bearer_token().is_some();
        if let Some(check) = self.server.guard
            && let Verdict::Refuse = check(&mut request).await?
        {
            return Ok(self
                .resource
                .refuse(rpc_error(Value::Null, UNAUTHENTICATED, "Unauthenticated."), token_sent));
        }

        let (mut parts, body) = request.into_http().into_parts();
        let largest = self.server.largest_message;
        let bytes = match to_bytes(body, largest).await {
            Ok(bytes) => bytes,
            Err(error) if std::error::Error::source(&error).is_some_and(|inner| inner.is::<LengthLimitError>()) => {
                let reason = format!("The message is larger than this endpoint reads: {largest} bytes at most.");
                return Ok(rpc_error(Value::Null, TOO_LARGE, &reason).with_status(StatusCode::PAYLOAD_TOO_LARGE));
            }
            Err(_) => {
                return Ok(
                    rpc_error(Value::Null, PARSE_ERROR, "The message broke off.").with_status(StatusCode::BAD_REQUEST)
                );
            }
        };
        let Ok(message) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(rpc_error(Value::Null, PARSE_ERROR, "Parse error."));
        };
        let id = message.get("id").cloned();
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || id.as_ref().is_some_and(|id| !(id.is_string() || id.is_number()))
        {
            return Ok(rpc_error(Value::Null, INVALID_REQUEST, "Invalid request."));
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A client's answer to a request of ours; this endpoint asks none, so there is nothing to do...
            if id.is_some() && (message.get("result").is_some() || message.get("error").is_some()) {
                return Ok(Response::new(StatusCode::ACCEPTED));
            }
            return Ok(rpc_error(
                id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid request.",
            ));
        };
        let Some(id) = id else {
            // A notification, such as `notifications/initialized`, gets no answer...
            return Ok(Response::new(StatusCode::ACCEPTED));
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);

        let result = match method {
            "initialize" => self.initialize(&params),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": self.server.tools.iter().map(Tool::listing).collect::<Vec<_>>() }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
                let Some(tool) = self.server.tools.iter().find(|tool| tool.name == name) else {
                    return Ok(rpc_error(id, INVALID_PARAMS, &format!("Unknown tool: {name}")));
                };
                let arguments = match params.get("arguments") {
                    Some(Value::Object(arguments)) => arguments.clone(),
                    None | Some(Value::Null) => Map::new(),
                    Some(_) => return Ok(rpc_error(id, INVALID_PARAMS, "The arguments must be an object.")),
                };
                let Some(call) = route_request(tool, arguments) else {
                    return Ok(rpc_error(
                        id,
                        INVALID_PARAMS,
                        "The arguments don't fill the tool's route.",
                    ));
                };
                let (call_parts, call_body) = call.into_parts();
                parts.method = call_parts.method;
                parts.uri = call_parts.uri;
                // The framework reads the URI the client sent from Axum's `OriginalUri`, which still says `/mcp`...
                parts.extensions.insert(OriginalUri(parts.uri.clone()));
                parts.headers = carried(&parts.headers);
                if parts.method != Method::GET {
                    parts
                        .headers
                        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                }
                parts.headers.insert(ACCEPT, HeaderValue::from_static(ASKED));

                let response = next
                    .run(Request::from_http(laravel::axum::http::Request::from_parts(
                        parts, call_body,
                    )))
                    .await;
                match tool_result(response, tool.output_schema.is_some()).await {
                    Ok(result) => result,
                    Err(refused) => {
                        let response = rpc_error(id, UNAUTHENTICATED, "Unauthenticated.");
                        return Ok(if self.protected {
                            self.resource.refuse(response, token_sent)
                        } else {
                            refused.answer(response)
                        });
                    }
                }
            }
            _ => return Ok(rpc_error(id, METHOD_NOT_FOUND, &format!("Method not found: {method}"))),
        };

        Ok(Response::new(Json(
            json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        )))
    }
}

impl Endpoint {
    fn initialize(&self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let version = asked
            .filter(|asked| PROTOCOL_VERSIONS.contains(asked))
            .unwrap_or(PROTOCOL_VERSIONS[0]);

        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": self.server.name, "version": self.server.version },
        })
    }
}

/// The request a call makes of the tool's route, or `None` when the arguments don't fill its parameters.
fn route_request(tool: &Tool, mut arguments: Map<String, Value>) -> Option<laravel::axum::http::Request<Body>> {
    let mut uri = tool.uri.clone();
    for param in &tool.params {
        let given = arguments.remove(param).filter(|value| !value.is_null());
        let value = match given {
            Some(value) => scalar(&value)?,
            None => tool
                .stand_ins
                .iter()
                .find(|(name, _)| name == param)
                .map(|(_, stand_in)| stand_in.clone())?,
        };
        if value.is_empty() || value == "." || value == ".." {
            return None;
        }
        uri = uri.replace(&format!("{{{param}}}"), &encode(&value));
    }

    let body = if tool.method == Method::GET {
        let mut query = Vec::new();
        for (name, value) in &arguments {
            if value.is_null() {
                continue;
            }
            query.push(format!("{}={}", encode(name), encode(&scalar(value)?)));
        }
        if !query.is_empty() {
            let joint = if uri.contains('?') { '&' } else { '?' };
            uri = format!("{uri}{joint}{}", query.join("&"));
        }
        Body::empty()
    } else {
        Body::from(Value::Object(arguments).to_string())
    };

    laravel::axum::http::Request::builder()
        .method(tool.method.clone())
        .uri(uri)
        .body(body)
        .ok()
}

/// A route's answer as a tool's result: its JSON as structured content, or its own content blocks when it answers a
/// [`ToolResult`](crate::ToolResult); failures as results marked as errors, as MCP asks, except a refused token, which
/// the whole call answers with `401` so a client can sign in.
///
/// A tool that declares its answer (`declared`) promises structured content of that shape: a failure then carries
/// none, and a success without a JSON object is marked as an error.
async fn tool_result(response: Response, declared: bool) -> Result<Value, Refused> {
    let response = response.into_http();
    let status = response.status();
    let challenge = response.headers().get(WWW_AUTHENTICATE).cloned();
    if status == StatusCode::UNAUTHORIZED {
        return Err(Refused { challenge });
    }
    let blocks = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| {
            kind.split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(TOOL_RESULT))
        });
    let Ok(bytes) = to_bytes(response.into_body(), LARGEST_ANSWER).await else {
        return Ok(failed("The route's answer was too large or broke off."));
    };

    if blocks {
        let Ok(Value::Object(mut answer)) = serde_json::from_slice::<Value>(&bytes) else {
            return Ok(failed("The route's content blocks were not a JSON object."));
        };
        let Some(content @ Value::Array(_)) = answer.remove("content") else {
            return Ok(failed("The route's content blocks were not a list."));
        };
        let structured = answer.remove("structuredContent").filter(Value::is_object);
        return Ok(with_structured(
            json!({ "content": content }),
            status.is_success(),
            structured,
            declared,
        ));
    }

    let text = String::from_utf8_lossy(&bytes).into_owned();
    let structured = serde_json::from_str::<Value>(&text).ok().filter(Value::is_object);
    Ok(with_structured(
        json!({ "content": [{ "type": "text", "text": text }] }),
        status.is_success(),
        structured,
        declared,
    ))
}

/// A result with its `isError` and, where it belongs, its structured content. A tool that declared its answer gives
/// structured content only on success, where it must.
fn with_structured(mut result: Value, success: bool, structured: Option<Value>, declared: bool) -> Value {
    if declared && !success {
        result["isError"] = json!(true);
        return result;
    }
    if declared && structured.is_none() {
        return failed("The route answered no JSON object, which the tool's output schema promises.");
    }
    result["isError"] = json!(!success);
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

fn failed(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

struct Refused {
    challenge: Option<HeaderValue>,
}

impl Refused {
    /// The call's `401` with the route's own challenge, for an endpoint that is not a protected resource.
    fn answer(self, response: Response) -> Response {
        let response = response.with_status(StatusCode::UNAUTHORIZED);
        match self.challenge {
            Some(challenge) => response.with_header(WWW_AUTHENTICATE, challenge),
            None => response,
        }
    }
}

fn carried(headers: &laravel::http::HeaderMap) -> laravel::http::HeaderMap {
    let mut kept = laravel::http::HeaderMap::new();
    for name in CARRIED {
        for value in headers.get_all(*name) {
            if let Ok(name) = laravel::http::header::HeaderName::from_bytes(name.as_bytes()) {
                kept.append(name, value.clone());
            }
        }
    }
    kept
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    Response::new(Json(
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    ))
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn route_parts_are_percent_encoded() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("plain-text_1.~"), "plain-text_1.~");
    }
}
