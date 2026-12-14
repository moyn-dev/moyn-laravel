//! The page's route helpers, written from the router: a file per module under `resources/js/routes/`, each route a
//! helper named by its handler's path (`app::notices::handlers::write::store` is `write.store` in `notices.ts`). A
//! helper takes the route's parameters and gives the `{ url, method }` Inertia's `<Link>`, `<Form>` and `router`
//! take; the client's `route.ts` (in this crate's `client/`) makes them. `routes:ts` writes them;
//! [`check::routes`](crate::check::routes) fails a test when the committed files are not what it writes.
//!
//! Only the app's own handlers get a helper: their path starts with `app::`, the library's name in every Laravel for
//! Rust app. A closure, a function under `app::routes`, the built assets and the framework's routes get none. The
//! words `http` and `handlers` leave the name.

use std::collections::BTreeMap;

use laravel::Application;
use laravel::console::{Console, command};
use laravel::routing::RouteTable;

/// Where the helpers lie, from the app's root.
pub(crate) const FOLDER: &str = "resources/js/routes";

const HEADER: &str =
    "// Written by `cargo run -- routes:ts` from the router: do not edit.\n\nimport { route } from '@/lib/route';\n";

/// A name's helpers: a route, or the names under it.
enum Node {
    Route { method: String, uri: String },
    Names(BTreeMap<String, Node>),
}

/// Each file's name (`notices.ts`) and text. Fails on a route it cannot name: a handler on two routes, a route on two
/// methods, an exported name that strict code cannot declare or that is `route`, a name that is both a route and the
/// names under it, a method a page cannot send.
pub fn typescript(routes: &RouteTable) -> Result<BTreeMap<String, String>, String> {
    let mut files: BTreeMap<String, BTreeMap<String, Node>> = BTreeMap::new();
    for info in routes.iter() {
        // Ours only, and only a handler of ours: a closure, the built assets and the framework's routes have no name
        // a page could link to.
        let Some(path) = info.handler.strip_prefix("app::") else {
            continue;
        };
        if path.starts_with("routes::") || path.contains(['{', ' ']) {
            continue;
        }
        let mut names: Vec<&str> = path
            .split("::")
            .filter(|s| !matches!(*s, "http" | "handlers"))
            .collect();
        if names.len() < 2 {
            return Err(format!("{}: a handler's path needs a module and a name", info.handler));
        }
        let mut methods = info
            .methods
            .iter()
            .map(|m| m.to_ascii_lowercase())
            .filter(|m| m != "head");
        let method = methods.next().ok_or_else(|| format!("{}: no method", info.handler))?;
        if let Some(other) = methods.next() {
            return Err(format!(
                "{}: one route answers {method} and {other}: give each method its own handler",
                info.handler
            ));
        }
        if !matches!(method.as_str(), "get" | "post" | "put" | "patch" | "delete") {
            return Err(format!("{}: a page cannot send {method}", info.handler));
        }
        let file = names.remove(0);
        // The first name is exported as a constant beside the imported `route`; a name under it is a key, where any
        // word may stand.
        if names[0] == "route" || RESERVED.contains(&names[0]) {
            return Err(format!("{}: `{}` cannot be exported", info.handler, names[0]));
        }
        let leaf = names.pop().expect("a name");
        let mut level = files.entry(file.to_owned()).or_default();
        for name in names {
            let node = level
                .entry(name.to_owned())
                .or_insert_with(|| Node::Names(BTreeMap::new()));
            level = match node {
                Node::Names(under) => under,
                Node::Route { .. } => return Err(format!("{}: `{name}` is a route and a name", info.handler)),
            };
        }
        match level.get(leaf) {
            None => {
                level.insert(
                    leaf.to_owned(),
                    Node::Route {
                        method,
                        uri: info.uri.clone(),
                    },
                );
            }
            Some(Node::Route { method: m, uri }) if *m == method && *uri == info.uri => {}
            Some(Node::Route { method: m, uri }) => {
                return Err(format!(
                    "{}: on two routes, {m} {uri} and {method} {}: give each its own handler",
                    info.handler, info.uri
                ));
            }
            Some(Node::Names(_)) => return Err(format!("{}: `{leaf}` is a route and a name", info.handler)),
        }
    }
    Ok(files
        .into_iter()
        .map(|(file, names)| {
            let mut text = String::from(HEADER);
            for (name, node) in &names {
                text.push_str(&format!("\nexport const {name} = {};\n", render(node, 0)));
            }
            (format!("{file}.ts"), text)
        })
        .collect())
}

/// Write the page's route helpers to `resources/js/routes/`, one file per module, from the router, after emptying it.
/// Run it on a local install (`APP_ENV=local`), whose router holds the routes registered only there.
#[command("routes:ts")]
async fn write(app: &Application, console: &mut Console) -> laravel::Result<u8> {
    if !laravel::config().app.env.is_local() {
        console
            .error("Run this on a local install (APP_ENV=local): its router is the one the helpers are written from.");
        return Ok(1);
    }
    let files = match typescript(app.routes()) {
        Ok(files) => files,
        Err(why) => {
            console.error(why);
            return Ok(1);
        }
    };
    let folder = laravel::config().app.base_path.join(FOLDER);
    if folder.exists() {
        std::fs::remove_dir_all(&folder)?;
    }
    std::fs::create_dir_all(&folder)?;
    for (name, text) in &files {
        std::fs::write(folder.join(name), text)?;
    }
    console.info(format!("Wrote {} files to {FOLDER}.", files.len()));
    Ok(0)
}

fn render(node: &Node, depth: usize) -> String {
    match node {
        Node::Route { method, uri } => format!("route('{method}', '{uri}')"),
        Node::Names(names) => {
            let inner = "    ".repeat(depth + 1);
            let mut text = String::from("{\n");
            for (name, node) in names {
                text.push_str(&format!("{inner}{name}: {},\n", render(node, depth + 1)));
            }
            text.push_str(&"    ".repeat(depth));
            text.push('}');
            text
        }
    }
}

/// The words a module's strict code cannot declare.
const RESERVED: &[&str] = &[
    "arguments",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
