//! The endpoint as an OAuth protected resource: its documents, its guard and its challenge.

use laravel::auth::{Authenticatable, Authenticate, Authenticated, RequestGuard};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::http::Method;
use laravel::http::header::WWW_AUTHENTICATE;
use laravel::testing::prelude::*;
use moyn_laravel_mcp::{McpServiceProvider, NoInput, Tool, through};

const APP_URL: &str = "https://notes.example";
const CHALLENGE: &str =
    r#"Bearer resource_metadata="https://notes.example/.well-known/oauth-protected-resource/mcp", scope="mcp""#;
const INVALID: &str = r#"Bearer resource_metadata="https://notes.example/.well-known/oauth-protected-resource/mcp", scope="mcp", error="invalid_token""#;

#[derive(Clone, Debug)]
struct Caller;

impl Authenticatable for Caller {
    type Id = i64;

    fn auth_id(&self) -> i64 {
        1
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

/// A guard with the shapes a real one has: `nobody` names no one, `stale` is refused with a `401` and the bare
/// challenge a token guard writes, `down` fails as a store that is down, and `mcp-only` is a token with an audience
/// that opens only a request that came through the endpoint.
#[derive(Default)]
struct TokenGuard;

impl RequestGuard for TokenGuard {
    type User = Caller;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<Caller>> {
        match request.bearer_token() {
            None | Some("nobody") => Ok(None),
            Some("stale") => Err(laravel::abort_with(401, "Unauthenticated.")
                .with_header(WWW_AUTHENTICATE, r#"Bearer error="invalid_token""#)),
            Some("down") => Err(laravel::abort_with(503, "The store is down.")),
            Some("mcp-only") if through(request) != Some("https://notes.example/mcp") => Ok(None),
            Some(_) => Ok(Some(Caller)),
        }
    }
}

/// What the route was told about the way its request came.
async fn whence(_caller: Authenticated<Caller>, request: Request) -> Json<serde_json::Value> {
    Json(json!({ "through": through(&request) }))
}

/// A route that refuses its caller itself, with a bare challenge.
async fn locked(_caller: Authenticated<Caller>) -> laravel::Result<Json<serde_json::Value>> {
    Err(laravel::abort_with(401, "Not you.").with_header(WWW_AUTHENTICATE, "Bearer"))
}

fn configure(provider: McpServiceProvider) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("APP_URL", format!("{APP_URL}/"))
        .with_providers(move |providers| {
            providers.add(
                provider
                    .tool(Tool::get::<NoInput>("whence", "/api/whence"))
                    .tool(Tool::get::<NoInput>("locked", "/api/locked")),
            );
        })
        .with_services(|services| {
            services.instance(TokenGuard);
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.middleware(Authenticate::via::<TokenGuard>()).group(|route| {
                    route.get("/whence", whence);
                    route.get("/locked", locked);
                });
            });
        })
}

/// An endpoint behind the guard.
fn guarded() -> Application {
    configure(McpServiceProvider::new("notes", "0.1.0").guard::<TokenGuard>()).create()
}

/// An endpoint that names its authorization server but lets every message in.
fn advertised() -> Application {
    configure(McpServiceProvider::new("notes", "0.1.0").authorization_server("https://login.example")).create()
}

/// An endpoint as it was before: no guard, no authorization server.
fn open() -> Application {
    configure(McpServiceProvider::new("notes", "0.1.0")).create()
}

fn message(method: &str) -> serde_json::Value {
    match method {
        "tools/call" => json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": { "name": "whence" } }),
        "initialize" => {
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": { "protocolVersion": "2025-11-25" } })
        }
        _ => json!({ "jsonrpc": "2.0", "id": 1, "method": method }),
    }
}

const METHODS: [&str; 3] = ["initialize", "tools/list", "tools/call"];

#[laravel::test(app = guarded)]
async fn both_documents_say_where_to_sign_in(app: Application) {
    for path in [
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-protected-resource",
    ] {
        app.get(path)
            .await
            .assert_ok()
            .assert_header("access-control-allow-origin", "*")
            .assert_exact_json(json!({
                "resource": "https://notes.example/mcp",
                "authorization_servers": ["https://notes.example"],
                "scopes_supported": ["mcp"],
                "bearer_methods_supported": ["header"],
            }));
    }
    app.request(Method::OPTIONS, "/.well-known/oauth-protected-resource/mcp")
        .header("origin", "https://inspector.example")
        .header("access-control-request-method", "GET")
        .await
        .assert_status(204)
        .assert_header("access-control-allow-origin", "*");
    app.post("/.well-known/oauth-protected-resource/mcp")
        .json(json!({}))
        .await
        .assert_status(405);
}

#[laravel::test(app = guarded)]
async fn a_forged_host_changes_nothing(app: Application) {
    app.get("https://evil.example/.well-known/oauth-protected-resource/mcp")
        .header("x-forwarded-host", "evil.example")
        .await
        .assert_ok()
        .assert_json_path("resource", "https://notes.example/mcp")
        .assert_json_path("authorization_servers", json!(["https://notes.example"]));
    app.post("/mcp")
        .header("host", "evil.example")
        .header("x-forwarded-host", "evil.example")
        .json(message("initialize"))
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", CHALLENGE);
}

#[laravel::test(app = guarded)]
async fn every_message_without_a_token_is_challenged(app: Application) {
    for method in METHODS {
        app.post("/mcp")
            .json(message(method))
            .await
            .assert_unauthorized()
            .assert_header("www-authenticate", CHALLENGE)
            .assert_json_path("error.code", -32001);
    }
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await
        .assert_unauthorized();
}

#[laravel::test(app = guarded)]
async fn a_refused_token_is_called_invalid(app: Application) {
    for token in ["nobody", "stale"] {
        for method in METHODS {
            app.post("/mcp")
                .token(token)
                .json(message(method))
                .await
                .assert_unauthorized()
                .assert_header("www-authenticate", INVALID)
                .assert_json_path("error.code", -32001);
        }
    }
}

#[laravel::test(app = guarded)]
async fn a_good_token_opens_the_endpoint_and_its_route_sees_the_mark(app: Application) {
    app.post("/mcp")
        .token("ada")
        .json(message("initialize"))
        .await
        .assert_ok()
        .assert_json_path("result.serverInfo.name", "notes");
    app.post("/mcp")
        .token("ada")
        .json(message("tools/list"))
        .await
        .assert_ok()
        .assert_json_path("result.tools.0.name", "whence");
    app.post("/mcp")
        .token("ada")
        .json(message("tools/call"))
        .await
        .assert_ok()
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.through", "https://notes.example/mcp");
    app.get("/api/whence")
        .token("ada")
        .await
        .assert_ok()
        .assert_exact_json(json!({ "through": null }));
}

#[laravel::test(app = guarded)]
async fn a_token_with_an_audience_opens_only_what_came_through_the_endpoint(app: Application) {
    app.post("/mcp")
        .token("mcp-only")
        .json(message("tools/call"))
        .await
        .assert_ok()
        .assert_json_path("result.structuredContent.through", "https://notes.example/mcp");
    app.get("/api/whence")
        .token("mcp-only")
        .header("accept", "application/json")
        .await
        .assert_unauthorized();
}

#[laravel::test(app = guarded)]
async fn a_routes_401_carries_the_endpoints_challenge(app: Application) {
    app.post("/mcp")
        .token("ada")
        .json(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "locked" } }))
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", INVALID)
        .assert_json_path("id", 4)
        .assert_json_path("error.code", -32001);
}

#[laravel::test(app = guarded)]
async fn a_guard_that_fails_is_not_a_401(app: Application) {
    app.post("/mcp")
        .token("down")
        .json(message("initialize"))
        .await
        .assert_status(503);
}

#[laravel::test(app = advertised)]
async fn an_authorization_server_alone_serves_the_documents_and_lets_messages_in(app: Application) {
    app.get("/.well-known/oauth-protected-resource/mcp")
        .await
        .assert_ok()
        .assert_json_path("resource", "https://notes.example/mcp")
        .assert_json_path("authorization_servers", json!(["https://login.example"]));
    app.post("/mcp").json(message("tools/list")).await.assert_ok();
    app.post("/mcp")
        .json(message("tools/call"))
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", CHALLENGE);
    app.post("/mcp")
        .token("nobody")
        .json(message("tools/call"))
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", INVALID);
}

#[laravel::test(app = open)]
async fn without_either_the_endpoint_is_as_before(app: Application) {
    app.get("/.well-known/oauth-protected-resource/mcp")
        .await
        .assert_not_found();
    app.post("/mcp").json(message("initialize")).await.assert_ok();
    app.post("/mcp")
        .token("ada")
        .json(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "locked" } }))
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", "Bearer");
    app.post("/mcp")
        .token("ada")
        .json(message("tools/call"))
        .await
        .assert_json_path("result.structuredContent.through", "https://notes.example/mcp");
}
