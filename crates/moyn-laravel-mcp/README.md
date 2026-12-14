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

## A declared answer

`answers::<R>()` names the type the route answers on success, such as the `R` of its `Json<R>`. `tools/list` then
gives the tool an `outputSchema` derived from `R` as serde writes it, so a client knows the shape before it calls:

```rust
Tool::post::<NewNote>("note_store", "/api/folders/{folder}/notes")
    .param::<String>("folder")
    .answers::<StoredNote>()
```

MCP asks a server to keep that promise, so such a tool's call carries `structuredContent` only on success. A failed
call, such as a refused policy or the route's validation, gives its text alone; a successful one whose route answers
no JSON object is marked as an error. The protocol versions the endpoint speaks want an object as the answer: a type
serde may write otherwise (a list, a string, an `Option`, an enum with a unit variant) panics, and an enum whose every
variant is an object, such as an untagged enum of structs, counts as one. `name()`,
`input_schema()` and `output_schema()` give an application what `tools/list` lists, for its own checks.

## What is open and what is guarded

Without a guard, the endpoint has none of its own; each tool's route has.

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

## Signing in by OAuth

`guard::<G>()` puts a request guard of the application's before the whole endpoint, and makes it an OAuth protected
resource ([RFC 9728](https://www.rfc-editor.org/rfc/rfc9728)), as the MCP authorization spec asks:

```rust
McpServiceProvider::new("notes", env!("CARGO_PKG_VERSION"))
    .guard::<ApiTokenGuard>()                       // the application's own guard type
    .authorization_server("https://login.example")  // APP_URL unless set
```

- No message gets in unless the guard names who sends it, `initialize` and `tools/list` too: a client that gets a
  `200` on `initialize` never starts a sign-in.
- Every `401` the endpoint sends, its own or a route's, says where to learn how to sign in and the scope to ask for,
  and `error="invalid_token"` when a bearer token was sent:

  ```http
  WWW-Authenticate: Bearer resource_metadata="https://notes.example/.well-known/oauth-protected-resource/mcp", scope="mcp"
  ```

- The metadata is served at `/.well-known/oauth-protected-resource/mcp` (the path follows `path`) and at
  `/.well-known/oauth-protected-resource`, to any origin:

  ```json
  { "resource": "https://notes.example/mcp",
    "authorization_servers": ["https://login.example"],
    "scopes_supported": ["mcp"],
    "bearer_methods_supported": ["header"] }
  ```

- Every address in them is built from `APP_URL` when the application starts, never from a request's `Host`. When
  `APP_URL` has a path, the metadata address puts the well-known part before it, as RFC 9728 asks
  (`https://example.com/.well-known/oauth-protected-resource/studio/mcp` for `https://example.com/studio/mcp`), and
  the endpoint serves it at that path: a proxy in front must pass it on.
- A guard's error that is not a `401`, such as a store that is down, is the answer as it is, so a client keeps its
  tokens.
- `through(&request)` gives the endpoint's address on a request that came through it, and `None` on one that came
  straight to a route. The endpoint marks its own request before the guard runs, and every request it hands to a
  route. A guard reads it to open a token meant for the endpoint alone (an audience) only there.

`scope` sets the scope, `mcp` unless set. `authorization_server` alone serves the documents and challenges a route's
`401`, but lets every message in. The crate is not an authorization server: it issues no token.

The endpoint asks each route for `application/vnd.moyn.mcp-tool-result+json` first. That media type is a word
between the endpoint and the application's own routes, never sent to an MCP client, so it is not registered.

## Licence

MIT, see [LICENSE](LICENSE).
