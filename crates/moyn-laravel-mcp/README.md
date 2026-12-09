# moyn-laravel-mcp

A stateless [MCP](https://modelcontextprotocol.io) endpoint for Laravel for Rust applications (`laravel-rust` 0.3),
whose tools are the application's own routes. JSON-RPC over HTTP POST; no sessions, no server-sent events.

Each tool names a route and the input struct the route validates. The tool's JSON schema is derived from that
struct with `schemars`, never written by hand. A call becomes a request to the route and goes through the real
router, so the route's middleware, guard and policies run as they do for any other client.

## Adding it to an application

```rust
use laravel::Application;
use moyn_laravel_mcp::{JsonSchema, McpServiceProvider, NoInput, Tool};

/// A note to keep in a folder.
#[laravel::input]
#[derive(JsonSchema)]
struct NewNote {
    /// What the note says.
    #[validate(required, max_length(200))]
    title: String,
}

Application::configure()
    .with_providers(|providers| {
        providers.add(
            McpServiceProvider::new("notes", env!("CARGO_PKG_VERSION"))
                .tool(
                    Tool::post::<NewNote>("note_store", "/api/folders/{folder}/notes")
                        .describe("Keep a note in a folder.")
                        .param::<String>("folder"),
                )
                .tool(Tool::delete::<NoInput>("note_destroy", "/api/notes/{note}").param::<i64>("note")),
        );
    })
```

The endpoint serves `/mcp` unless `path` sets another, and reads messages of up to 1 MiB unless `largest_message`
sets another. A route answers JSON, which becomes the call's text and structured content; or, when
`asks_for_tool_result` says the caller wants it, a `ToolResult` of MCP's own blocks, such as an image beside its text.

## What is open and what is guarded

The endpoint has no guard of its own; each tool's route has.

- `initialize`, `ping` and `tools/list` answer anyone who can reach the path, signed in or not: the server's name
  and version, and every tool with its description and input schema. Put nothing in a description you would not
  show a stranger.
- `tools/call` runs the route with the caller's `Authorization` header and no cookie, so a session never rides
  along. A route that answers `401` makes the whole call answer `401` with the route's `WWW-Authenticate`, so a
  client can sign in.
- A message must be `Content-Type: application/json`, which a web page elsewhere can't send without a CORS
  preflight, and a request with an `Origin` header must come from the endpoint's own origin. That stops a page in a
  browser from driving the endpoint (the MCP spec asks this against DNS rebinding). It stops no client outside a
  browser, which may send any `Origin` or none: there the token is the only wall.

The endpoint asks each route for `application/vnd.moyn.mcp-tool-result+json` first. That media type is a word
between the endpoint and the application's own routes, never sent to an MCP client, so it is not registered.

## Licence

MIT, see [LICENSE](LICENSE).
