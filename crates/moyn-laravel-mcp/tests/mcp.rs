use laravel::auth::{Authenticatable, Authenticate, Authenticated, RequestGuard, policy};
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::http::middleware::LimitBody;
use laravel::testing::prelude::*;
use laravel::validation::ValidRequest;
use moyn_laravel_mcp::{
    JsonSchema, LARGEST_MESSAGE, McpServiceProvider, NoInput, Tool, ToolResult, asks_for_tool_result,
};

/// Who the test's guard lets in: the name in `Authorization: Bearer <name>`.
#[derive(Clone, Debug)]
struct Caller {
    name: String,
}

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

#[derive(Default)]
struct HeaderGuard;

impl RequestGuard for HeaderGuard {
    type User = Caller;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<Caller>> {
        Ok(request.bearer_token().map(|name| Caller { name: name.to_owned() }))
    }
}

struct NotePolicy;

#[policy]
impl NotePolicy {
    fn write(caller: &Caller) -> bool {
        caller.name == "ada"
    }
}

/// A note to keep in a folder.
#[laravel::input]
#[derive(JsonSchema)]
#[validate(authenticated)]
struct NewNote {
    /// What the note says.
    #[validate(required, max_length(20))]
    title: String,
    pinned: Option<bool>,
}

/// A long text, kept by a route that reads bodies of up to 4 MiB.
#[laravel::input]
#[derive(JsonSchema)]
#[validate(authenticated)]
struct Paste {
    #[validate(required)]
    text: String,
}

async fn paste(input: ValidRequest<Paste>) -> Json<serde_json::Value> {
    let (paste, _) = input.into_parts();
    Json(json!({ "length": paste.text.len() }))
}

/// A kept note, as `store` answers it.
#[derive(serde::Serialize, JsonSchema)]
struct StoredNote {
    folder: String,
    title: String,
    /// Left out when the note says nothing of it: serde writes it so, and the output schema says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<bool>,
}

/// What a picture's words name.
#[derive(serde::Serialize, JsonSchema)]
struct PictureWords {
    note: String,
}

/// One answer of two shapes, untagged: its schema names no type of its own.
#[derive(serde::Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum Either {
    Short { id: i64 },
    Full { id: i64, title: String },
}

/// The titles, as a list: no object, though the tool says it answers one.
async fn titles(_caller: Authenticated<Caller>) -> Json<serde_json::Value> {
    Json(json!(["Milk", "Eggs"]))
}

#[laravel::query]
#[derive(JsonSchema)]
struct NoteFilter {
    starts_with: Option<String>,
}

async fn store(caller: Authenticated<Caller>, input: ValidRequest<NewNote>) -> laravel::Result<Response> {
    caller.authorize(NotePolicy::write, ()).await?;
    let (note, request) = input.into_parts();
    let folder = request.route("folder").unwrap_or_default().to_owned();

    Ok(Response::new(Json(StoredNote {
        folder,
        title: note.title,
        pinned: note.pinned,
    }))
    .with_status(201))
}

async fn index(_caller: Authenticated<Caller>, Query(filter): Query<NoteFilter>) -> Json<serde_json::Value> {
    Json(json!({ "starts_with": filter.starts_with }))
}

async fn update(_caller: Authenticated<Caller>, input: ValidRequest<NewNote>) -> Json<serde_json::Value> {
    let (note, request) = input.into_parts();

    Json(json!({ "method": request.method().as_str(), "note": request.route("note"), "title": note.title }))
}

async fn destroy(_caller: Authenticated<Caller>, request: Request) -> Json<serde_json::Value> {
    Json(json!({ "method": request.method().as_str(), "note": request.route("note") }))
}

/// A picture of a note, with its words: JSON for most clients, content blocks for the MCP endpoint.
async fn picture(_caller: Authenticated<Caller>, request: Request) -> Response {
    let words = json!({ "note": request.route("note") });
    if asks_for_tool_result(&request) {
        return ToolResult::new()
            .image(b"\x89PNG", "image/png")
            .text(words.to_string())
            .structured(words)
            .into_response();
    }
    Json(words).into_response()
}

fn configure() -> ApplicationBuilder {
    configure_reading(None)
}

/// The test app, its endpoint set to read messages of up to `largest_message` bytes when given.
fn configure_reading(largest_message: Option<usize>) -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(move |providers| {
            let server = McpServiceProvider::new("notes", "0.1.0");
            let server = match largest_message {
                Some(bytes) => server.largest_message(bytes),
                None => server,
            };
            providers.add(
                server
                    .tool(
                        Tool::post::<NewNote>("note_store", "/api/folders/{folder}/notes")
                            .describe("Keep a note in a folder.")
                            .param::<String>("folder")
                            .answers::<StoredNote>(),
                    )
                    .tool(Tool::get::<NoteFilter>("note_index", "/api/notes"))
                    .tool(Tool::patch::<NewNote>("note_update", "/api/notes/{note}").param::<i64>("note"))
                    .tool(Tool::delete::<NoInput>("note_destroy", "/api/notes/{note}").param::<i64>("note"))
                    .tool(
                        Tool::get::<NoInput>("note_picture", "/api/notes/{note}/picture")
                            .param::<i64>("note")
                            .answers::<PictureWords>(),
                    )
                    .tool(Tool::post::<Paste>("paste_store", "/api/pastes"))
                    .tool(
                        Tool::post::<NewNote>("note_keep", "/api/folders/{folder}/notes")
                            .describe("Keep a note in a folder, the caller's own when none is named.")
                            .param_or::<String>("folder", "-"),
                    )
                    .tool(Tool::get::<NoInput>("note_titles", "/api/titles").answers::<Either>()),
            );
        })
        .with_services(|services| {
            services.instance(HeaderGuard);
        })
        .with_routing(|routing, _| {
            routing.api(|route| {
                route.middleware(Authenticate::via::<HeaderGuard>()).group(|route| {
                    route.post("/folders/{folder}/notes", store);
                    route.get("/notes", index);
                    route.patch("/notes/{note}", update);
                    route.delete("/notes/{note}", destroy);
                    route.get("/notes/{note}/picture", picture);
                    route.get("/titles", titles);
                    route.post("/pastes", paste).middleware(LimitBody::megabytes(4));
                });
            });
        })
}

fn create() -> Application {
    configure().create()
}

/// The endpoint set to read messages of up to 4 MiB.
fn create_wide() -> Application {
    configure_reading(Some(4 << 20)).create()
}

/// A `ping` whose body is `size` bytes, padded in its params.
fn ping_of(size: usize) -> String {
    let bare = json!({ "jsonrpc": "2.0", "id": 9, "method": "ping", "params": { "pad": "" } }).to_string();
    json!({ "jsonrpc": "2.0", "id": 9, "method": "ping", "params": { "pad": "a".repeat(size - bare.len()) } })
        .to_string()
}

fn call(name: &str, arguments: serde_json::Value) -> serde_json::Value {
    json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": arguments } })
}

#[laravel::test(app = create)]
async fn tools_are_listed_with_schemas_derived_from_the_input_structs(app: Application) {
    let response = app
        .post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await;

    response
        .assert_ok()
        .assert_json_path("result.tools.0.name", "note_store")
        .assert_json_path("result.tools.0.description", "Keep a note in a folder.")
        .assert_json_path("result.tools.0.inputSchema.type", "object")
        .assert_json_path("result.tools.0.inputSchema.properties.title.type", "string")
        .assert_json_path(
            "result.tools.0.inputSchema.properties.title.description",
            "What the note says.",
        )
        .assert_json_path("result.tools.0.inputSchema.properties.folder.type", "string")
        .assert_json_path("result.tools.0.inputSchema.required", json!(["title", "folder"]))
        .assert_json_path(
            "result.tools.1.inputSchema.properties.starts_with.type",
            json!(["string", "null"]),
        );
}

#[laravel::test(app = create)]
async fn a_call_goes_through_the_route_and_its_policy(app: Application) {
    app.post("/mcp")
        .token("ada")
        .json(call("note_store", json!({ "folder": "inbox", "title": "Milk" })))
        .await
        .assert_ok()
        .assert_json_path("id", 7)
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.structuredContent",
            json!({ "folder": "inbox", "title": "Milk" }),
        );

    app.post("/mcp")
        .token("bob")
        .json(call("note_store", json!({ "folder": "inbox", "title": "Milk" })))
        .await
        .assert_ok()
        .assert_json_path("result.isError", true);

    app.post("/mcp")
        .json(call("note_store", json!({ "folder": "inbox", "title": "Milk" })))
        .await
        .assert_unauthorized()
        .assert_json_path("error.code", -32001);
}

#[laravel::test(app = create)]
async fn an_optional_route_parameter_takes_its_stand_in_when_left_out(app: Application) {
    let listed = app
        .post("/mcp")
        .token("ada")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await
        .json();
    let keep = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "note_keep")
        .unwrap()
        .clone();
    assert_eq!(keep["inputSchema"]["properties"]["folder"]["type"], "string");
    assert!(
        !keep["inputSchema"]["required"].to_string().contains("folder"),
        "{keep}"
    );

    app.post("/mcp")
        .token("ada")
        .json(call("note_keep", json!({ "title": "Milk" })))
        .await
        .assert_json_path("result.structuredContent.folder", "-");
    app.post("/mcp")
        .token("ada")
        .json(call("note_keep", json!({ "folder": "work", "title": "Milk" })))
        .await
        .assert_json_path("result.structuredContent.folder", "work");
}

#[laravel::test(app = create)]
async fn the_routes_validation_answers_a_call(app: Application) {
    app.post("/mcp")
        .token("ada")
        .json(call(
            "note_keep",
            json!({ "folder": "inbox", "title": "a title longer than twenty" }),
        ))
        .await
        .assert_ok()
        .assert_json_path("result.isError", true)
        .assert_json_path_where("result.structuredContent.errors.title.0", |message: String| {
            !message.is_empty()
        });
}

#[laravel::test(app = create)]
async fn a_get_tool_sends_its_arguments_as_the_query(app: Application) {
    app.post("/mcp")
        .token("bob")
        .json(call("note_index", json!({ "starts_with": "M & S" })))
        .await
        .assert_ok()
        .assert_json_path("result.structuredContent.starts_with", "M & S");
}

#[laravel::test(app = create)]
async fn patch_and_delete_tools_send_their_method(app: Application) {
    app.post("/mcp")
        .token("bob")
        .json(call("note_update", json!({ "note": 4, "title": "Eggs" })))
        .await
        .assert_ok()
        .assert_json_path(
            "result.structuredContent",
            json!({ "method": "PATCH", "note": "4", "title": "Eggs" }),
        );
    app.post("/mcp")
        .token("bob")
        .json(call("note_destroy", json!({ "note": 4 })))
        .await
        .assert_ok()
        .assert_json_path("result.structuredContent", json!({ "method": "DELETE", "note": "4" }));
}

#[laravel::test(app = create)]
async fn a_route_may_answer_content_blocks_such_as_an_image(app: Application) {
    app.post("/mcp")
        .token("bob")
        .json(call("note_picture", json!({ "note": 4 })))
        .await
        .assert_ok()
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.content",
            json!([
                { "type": "image", "data": "iVBORw==", "mimeType": "image/png" },
                { "type": "text", "text": "{\"note\":\"4\"}" },
            ]),
        )
        .assert_json_path("result.structuredContent", json!({ "note": "4" }));

    app.get("/api/notes/4/picture")
        .token("bob")
        .await
        .assert_ok()
        .assert_header("content-type", "application/json")
        .assert_exact_json(json!({ "note": "4" }));
}

#[laravel::test(app = create)]
async fn a_tool_that_declares_its_answer_lists_its_output_schema(app: Application) {
    let listed = app
        .post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await
        .json();
    let tool = |name: &str| {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap()
            .clone()
    };

    let store = tool("note_store");
    let output = &store["outputSchema"];
    assert_eq!(output["type"], "object", "{store}");
    assert_eq!(output["properties"]["title"]["type"], "string", "{store}");
    // As serde writes it: a field it may leave out is not required...
    assert_eq!(output["required"], json!(["folder", "title"]), "{store}");
    assert!(
        output.get("$schema").is_none() && output.get("title").is_none(),
        "{store}"
    );

    // An untagged enum of objects names no type of its own; it is taken as an object...
    let titles = tool("note_titles");
    assert_eq!(titles["outputSchema"]["type"], "object", "{titles}");
    assert!(titles["outputSchema"]["anyOf"].is_array(), "{titles}");

    assert!(tool("note_keep").get("outputSchema").is_none());
}

#[test]
fn the_tool_gives_its_schemas_to_the_application() {
    let tool = Tool::post::<NewNote>("note_store", "/api/folders/{folder}/notes")
        .param::<String>("folder")
        .answers::<StoredNote>();
    assert_eq!(tool.name(), "note_store");
    assert_eq!(tool.input_schema()["required"], json!(["title", "folder"]));
    assert_eq!(tool.output_schema().unwrap()["properties"]["folder"]["type"], "string");
    assert!(
        Tool::get::<NoInput>("note_index", "/api/notes")
            .output_schema()
            .is_none()
    );
}

/// An answer serde may write as a string or a number.
#[derive(serde::Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum Loose {
    Word(String),
    Count(i64),
}

/// An answer serde writes as a string for its unit variant.
#[derive(serde::Serialize, JsonSchema)]
#[allow(dead_code)]
enum Mixed {
    Nothing,
    Note { title: String },
}

#[test]
fn a_tool_may_not_declare_an_answer_that_may_be_no_object() {
    fn refused<R: JsonSchema>() -> bool {
        std::panic::catch_unwind(|| Tool::get::<NoInput>("note_titles", "/api/titles").answers::<R>()).is_err()
    }
    assert!(refused::<Vec<String>>());
    assert!(refused::<String>());
    assert!(refused::<Option<StoredNote>>());
    assert!(refused::<Loose>());
    assert!(refused::<Mixed>());
    assert!(refused::<serde_json::Value>());
    assert!(!refused::<StoredNote>());
    assert!(!refused::<Either>());
}

#[laravel::test(app = create)]
async fn a_declared_answer_is_structured_on_success_only(app: Application) {
    app.post("/mcp")
        .token("ada")
        .json(call(
            "note_store",
            json!({ "folder": "inbox", "title": "Milk", "pinned": true }),
        ))
        .await
        .assert_ok()
        .assert_json_path("result.isError", false)
        .assert_json_path(
            "result.structuredContent",
            json!({ "folder": "inbox", "title": "Milk", "pinned": true }),
        );

    // The policy's refusal is no stored note, so it carries no structured content...
    let refused = app
        .post("/mcp")
        .token("bob")
        .json(call("note_store", json!({ "folder": "inbox", "title": "Milk" })))
        .await
        .json();
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert!(refused["result"].get("structuredContent").is_none(), "{refused}");
    assert!(!refused["result"]["content"][0]["text"].as_str().unwrap().is_empty());

    // Nor does the route's validation...
    let invalid = app
        .post("/mcp")
        .token("ada")
        .json(call(
            "note_store",
            json!({ "folder": "inbox", "title": "a title longer than twenty" }),
        ))
        .await
        .json();
    assert_eq!(invalid["result"]["isError"], true, "{invalid}");
    assert!(invalid["result"].get("structuredContent").is_none(), "{invalid}");
}

#[laravel::test(app = create)]
async fn a_route_that_breaks_its_declared_answer_fails_the_call(app: Application) {
    let called = app
        .post("/mcp")
        .token("ada")
        .json(call("note_titles", json!({})))
        .await
        .assert_ok()
        .json();
    assert_eq!(called["result"]["isError"], true, "{called}");
    assert!(called["result"].get("structuredContent").is_none(), "{called}");
    assert_eq!(
        called["result"]["content"][0]["text"],
        "The route answered no JSON object, which the tool's output schema promises."
    );
}

#[laravel::test(app = create)]
async fn the_endpoint_speaks_the_handshake(app: Application) {
    app.post("/mcp")
        .json(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
        )
        .await
        .assert_ok()
        .assert_json_path("result.protocolVersion", "2025-06-18")
        .assert_json_path("result.serverInfo.name", "notes");
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await
        .assert_status(202);
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" }))
        .await
        .assert_json_path("error.code", -32601);
    app.get("/mcp").await.assert_status(405);
}

#[laravel::test(app = create)]
async fn a_page_elsewhere_may_not_call(app: Application) {
    app.post("/mcp")
        .token("ada")
        .header("content-type", "text/plain")
        .body(call("note_store", json!({ "folder": "inbox", "title": "Milk" })).to_string())
        .await
        .assert_status(415);
    app.post("/mcp")
        .token("ada")
        .header("origin", "https://elsewhere.example")
        .json(call("note_store", json!({ "folder": "inbox", "title": "Milk" })))
        .await
        .assert_forbidden();
}

#[laravel::test(app = create)]
async fn calls_that_would_bend_the_route_or_the_protocol_are_refused(app: Application) {
    for folder in ["..", ".", ""] {
        app.post("/mcp")
            .token("ada")
            .json(call("note_store", json!({ "folder": folder, "title": "Milk" })))
            .await
            .assert_json_path("error.code", -32602);
    }
    app.post("/mcp")
        .json(json!({ "id": 1, "method": "ping" }))
        .await
        .assert_json_path("error.code", -32600);
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": { "no": 1 }, "method": "ping" }))
        .await
        .assert_json_path("error.code", -32600);
    app.post("/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 3, "result": {} }))
        .await
        .assert_status(202);
}

#[laravel::test(app = create)]
async fn a_message_up_to_the_limit_is_read_and_a_larger_one_refused_with_its_reason(app: Application) {
    app.post("/mcp")
        .header("content-type", "application/json")
        .body(ping_of(LARGEST_MESSAGE))
        .await
        .assert_ok()
        .assert_json_path("id", 9);
    app.post("/mcp")
        .header("content-type", "application/json")
        .body(ping_of(LARGEST_MESSAGE + 1))
        .await
        .assert_status(413)
        .assert_json_path("error.code", -32000)
        .assert_json_path_where("error.message", |message: String| {
            message.contains(&format!("{LARGEST_MESSAGE} bytes at most"))
        });
}

#[laravel::test(app = create_wide)]
async fn the_limit_is_the_endpoints_setting(app: Application) {
    app.post("/mcp")
        .header("content-type", "application/json")
        .body(ping_of(4 << 20))
        .await
        .assert_ok();
    app.post("/mcp")
        .header("content-type", "application/json")
        .body(ping_of((4 << 20) + 1))
        .await
        .assert_status(413);
    // A call of 3 MiB, over the framework's default body of 2 MB, reaches a route that reads 4 MiB whole.
    let text = "a".repeat(3 << 20);
    app.post("/mcp")
        .token("ada")
        .json(call("paste_store", json!({ "text": text })))
        .await
        .assert_ok()
        .assert_json_path("result.isError", false)
        .assert_json_path("result.structuredContent.length", 3 << 20);
}
