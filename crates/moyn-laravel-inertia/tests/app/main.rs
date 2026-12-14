//! The route helpers written from a sample router. This test target is named `app`, as an app's library is, so its
//! handlers' paths start with `app::` as an app's do.

use laravel::foundation::ApplicationBuilder;
use laravel::http::Method;
use laravel::routing::Router;
use laravel::testing::prelude::*;
use moyn_laravel_inertia::routes::typescript;

mod notices {
    pub mod handlers {
        pub async fn index() -> &'static str {
            ""
        }

        pub mod reading {
            pub async fn show() -> &'static str {
                ""
            }
        }

        pub mod write {
            pub async fn store() -> &'static str {
                ""
            }
        }
    }
}

mod people {
    pub mod http {
        pub mod handlers {
            pub async fn show() -> &'static str {
                ""
            }
        }
    }
}

mod chat {
    pub mod handlers {
        pub async fn new() -> &'static str {
            ""
        }
    }
}

mod files {
    pub async fn route() -> &'static str {
        ""
    }

    pub async fn fetch() -> &'static str {
        ""
    }
}

fn app(routes: fn(&mut Router)) -> Application {
    let builder: ApplicationBuilder = Application::configure().for_testing(env!("CARGO_MANIFEST_DIR"));
    builder
        .with_routing(move |routing, _| {
            routing.web(routes);
        })
        .create()
}

fn sample(route: &mut Router) {
    route.get("/{school}/notices", notices::handlers::index);
    route.get("/{school}/notices/{notice}", notices::handlers::reading::show);
    route.post("/{school}/notices", notices::handlers::write::store);
    route.get("/people/{person?}", people::http::handlers::show);
    route.get("/up", async || "up");
}

#[laravel::test]
async fn a_helper_is_named_by_its_handler_in_a_file_per_module() {
    let files = typescript(app(sample).routes()).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(files.keys().collect::<Vec<_>>(), ["notices.ts", "people.ts"]);
    assert_eq!(
        files["notices.ts"],
        "// Written by `cargo run -- routes:ts` from the router: do not edit.

import { route } from '@/lib/route';

export const index = route('get', '/{school}/notices');

export const reading = {
    show: route('get', '/{school}/notices/{notice}'),
};

export const write = {
    store: route('post', '/{school}/notices'),
};
"
    );
    assert_eq!(
        files["people.ts"],
        "// Written by `cargo run -- routes:ts` from the router: do not edit.

import { route } from '@/lib/route';

export const show = route('get', '/people/{person?}');
"
    );
}

#[laravel::test]
async fn a_handler_on_two_routes_is_refused() {
    let why = typescript(
        app(|route| {
            route.get("/{school}/notices", notices::handlers::index);
            route.get("/{school}/notices/all", notices::handlers::index);
        })
        .routes(),
    )
    .expect_err("two routes, one handler");
    assert!(why.contains("on two routes"), "{why}");
}

#[laravel::test]
async fn a_name_strict_code_cannot_declare_is_refused() {
    let why = typescript(
        app(|route| {
            route.get("/chat/new", chat::handlers::new);
        })
        .routes(),
    )
    .expect_err("`new` cannot be exported");
    assert!(why.contains("`new` cannot be exported"), "{why}");

    let why = typescript(
        app(|route| {
            route.get("/files/route", files::route);
        })
        .routes(),
    )
    .expect_err("`route` is the import");
    assert!(why.contains("`route` cannot be exported"), "{why}");
}

#[laravel::test]
async fn a_method_a_page_cannot_send_is_refused() {
    let why = typescript(
        app(|route| {
            route.options("/files", files::fetch);
        })
        .routes(),
    )
    .expect_err("a page cannot send OPTIONS");
    assert!(why.contains("a page cannot send options"), "{why}");
}

#[laravel::test]
async fn a_route_on_two_methods_is_refused() {
    let why = typescript(
        app(|route| {
            route.on(&[Method::GET, Method::POST], "/files", files::fetch);
        })
        .routes(),
    )
    .expect_err("one helper has one method");
    assert!(why.contains("give each method its own handler"), "{why}");
}

#[laravel::test]
async fn the_committed_helpers_are_checked() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/app");
    moyn_laravel_inertia::check::routes(&root, app(sample).routes());
}
