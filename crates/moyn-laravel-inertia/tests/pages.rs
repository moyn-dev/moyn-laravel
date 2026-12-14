//! A page struct with lazy fields, rendered as Inertia's client asks for it.

use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::foundation::ApplicationBuilder;
use laravel::inertia::{self, Props};
use laravel::prelude::Request;
use laravel::testing::prelude::*;
use moyn_laravel_inertia::{InertiaServiceProvider, Later, Lazy, defer, lazy, once, optional, render, scroll, share};
use serde::Serialize;
use ts_rs::TS;

#[derive(Serialize, TS)]
struct Board {
    title: String,
    groups: Lazy<Vec<String>>,
    panel: Later<String>,
    found: Later<u32>,
}

moyn_laravel_inertia::page!(Board, "Board");

/// A page of its own, so no other test works its field out.
#[derive(Serialize, TS)]
struct Tally {
    title: String,
    /// Worked out each time it is sent; counted by `COUNTED`.
    counted: Lazy<usize>,
}

moyn_laravel_inertia::page!(Tally, "Tally");

#[derive(Serialize, TS)]
struct Common {
    app: String,
    user: Lazy<String>,
}

moyn_laravel_inertia::shared!(Common);

#[derive(Serialize, TS)]
struct Deep {
    inner: Inner,
}

#[derive(Serialize, TS)]
struct Inner {
    counted: Lazy<u32>,
}

moyn_laravel_inertia::page!(Deep, "Deep");

/// A page whose props reload when `FeedChanged` reaches it.
#[derive(Serialize, TS)]
struct Feed {
    items: Lazy<u32>,
    unread: Later<u32>,
}

moyn_laravel_inertia::page!(Feed, "Feed");

/// A list that grows a page at a time.
#[derive(Serialize, TS)]
struct Posts {
    title: String,
    posts: Lazy<Shelf>,
}

moyn_laravel_inertia::page!(Posts, "Posts");

/// A page of a list, as a paginator gives it.
#[derive(Serialize, TS)]
struct Shelf {
    data: Vec<u32>,
    #[serde(skip)]
    #[ts(skip)]
    page: u64,
}

#[laravel::query]
struct At {
    page: Option<u64>,
}

impl inertia::ProvidesScrollMetadata for Shelf {
    fn scroll_metadata(&self) -> inertia::ScrollMetadata {
        inertia::ScrollMetadata::pages("page", self.page, 2)
    }
}

#[derive(laravel::event::Event)]
#[event(broadcast(private = "feed.{owner}", name = "feed.changed"))]
struct FeedChanged {
    owner: u64,
}

static COUNTED: AtomicUsize = AtomicUsize::new(0);

struct Middleware;

impl inertia::Middleware for Middleware {
    async fn share(&self, _request: &Request) -> laravel::Result<Props> {
        share(Common {
            app: "sample".to_owned(),
            user: lazy(async || Ok("Ada".to_owned())),
        })
    }
}

fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(InertiaServiceProvider);
        })
        .with_middleware(|middleware, _| {
            middleware.web(|web| {
                web.append(inertia::middleware(Middleware));
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/board", async || {
                    render(Board {
                        title: "Week".to_owned(),
                        groups: once("groups:7", async || Ok(vec!["7a".to_owned()])),
                        panel: defer(async || Ok("slow".to_owned())),
                        found: optional(async || Ok(3)),
                    })
                });
                route.get("/tally", async || {
                    render(Tally {
                        title: "Week".to_owned(),
                        counted: lazy(async || Ok(COUNTED.fetch_add(1, Ordering::SeqCst))),
                    })
                });
                route.get("/feed", async || -> laravel::Result<_> {
                    let changed = inertia::on(&FeedChanged { owner: 7 })?;
                    Ok(render(Feed {
                        items: lazy(async || Ok(2)).live(changed.clone()),
                        unread: optional(async || Ok(1)).live(changed),
                    }))
                });
                route.get(
                    "/posts",
                    async |laravel::prelude::Query(at): laravel::prelude::Query<At>| {
                        let page = at.page.unwrap_or(1);
                        render(Posts {
                            title: "Posts".to_owned(),
                            posts: scroll(async move || {
                                Ok(Shelf {
                                    data: vec![u32::try_from(page).unwrap_or(0)],
                                    page,
                                })
                            }),
                        })
                    },
                );
                route.get("/deep", async || {
                    render(Deep {
                        inner: Inner {
                            counted: lazy(async || Ok(1)),
                        },
                    })
                });
            });
        })
}

fn create() -> Application {
    configure().create()
}

#[laravel::test(app = create)]
async fn a_lazy_field_is_worked_out_only_when_sent(app: Application) {
    let page = app.get("/tally").header("X-Inertia", "true").await.assert_inertia();
    page.equals("title", "Week").equals("counted", 0);
    let after_visit = COUNTED.load(Ordering::SeqCst);
    assert_eq!(after_visit, 1, "a full visit works the lazy field out");

    page.reload_only(&["title"]).await.has("title").missing("counted");
    assert_eq!(
        COUNTED.load(Ordering::SeqCst),
        after_visit,
        "a partial reload that leaves the field out must not work it out"
    );

    page.reload_only(&["counted"]).await.has("counted").missing("title");
    assert_eq!(COUNTED.load(Ordering::SeqCst), after_visit + 1);
}

#[laravel::test(app = create)]
async fn a_shared_struct_may_hold_a_lazy_field(app: Application) {
    let page = app.get("/board").header("X-Inertia", "true").await.assert_inertia();
    page.equals("app", "sample").equals("user", "Ada");
    page.reload_only(&["title"]).await.missing("user").missing("app");
}

#[laravel::test(app = create)]
async fn a_deferred_field_comes_after_the_page(app: Application) {
    let page = app.get("/board").header("X-Inertia", "true").await.assert_inertia();
    page.missing("panel").deferred("default", &["panel"]);
    page.load_deferred_props().await.equals("panel", "slow");
}

#[laravel::test(app = create)]
async fn an_optional_field_comes_only_when_named(app: Application) {
    let page = app.get("/board").header("X-Inertia", "true").await.assert_inertia();
    page.missing("found");
    page.reload_only(&["found"]).await.equals("found", 3);
}

#[laravel::test(app = create)]
async fn a_once_field_is_listed_by_its_key_and_skipped_when_the_browser_holds_it(app: Application) {
    let page = app.get("/board").header("X-Inertia", "true").await.assert_inertia();
    page.equals("groups", ["7a"]);
    assert_eq!(
        page.page()
            .metadata
            .once_props
            .get("groups:7")
            .map(|once| once.prop.as_str()),
        Some("groups"),
    );
    app.get("/board")
        .header("X-Inertia", "true")
        .header("X-Inertia-Except-Once-Props", "groups:7")
        .await
        .assert_inertia()
        .has("title")
        .missing("groups");
}

#[laravel::test(app = create)]
async fn a_lazy_field_below_the_struct_fails_the_response(app: Application) {
    app.get("/deep").header("X-Inertia", "true").await.assert_server_error();
}

#[test]
fn a_lazy_field_refuses_to_serialize_outside_render() {
    let tally = Tally {
        title: "Week".to_owned(),
        counted: lazy(async || Ok(0)),
    };
    let why = serde_json::to_string(&tally).expect_err("only render and share may serialize it");
    assert!(why.to_string().contains("only through render or share"), "{why}");
}

#[laravel::test(app = create)]
async fn a_live_field_lists_what_it_listens_for(app: Application) {
    let page = app.get("/feed").header("X-Inertia", "true").await.assert_inertia();
    page.equals("items", 2).missing("unread");
    let live = &page.page().metadata.live_props;
    for prop in ["items", "unread"] {
        let listeners = serde_json::to_value(&live[prop]).unwrap();
        assert_eq!(
            listeners["listeners"][0]["channel"],
            serde_json::json!({ "name": "feed.7", "type": "private" }),
            "{prop} listens on the owner's channel"
        );
        assert_eq!(listeners["listeners"][0]["events"], serde_json::json!(["feed.changed"]));
    }
}

#[laravel::test(app = create)]
async fn a_scroll_field_lists_its_pages_and_merges_the_next(app: Application) {
    let page = app.get("/posts").header("X-Inertia", "true").await.assert_inertia();
    page.equals("posts.data", [1]);
    let scroll = &page.page().metadata.scroll_props["posts"];
    assert_eq!(scroll.metadata.next_page, Some(serde_json::json!(2)));

    let next = app
        .get("/posts?page=2")
        .header("X-Inertia", "true")
        .header("X-Inertia-Partial-Component", "Posts")
        .header("X-Inertia-Partial-Data", "posts")
        .await
        .assert_inertia();
    next.equals("posts.data", [2]).missing("title");
    assert!(
        next.page()
            .metadata
            .merge_props
            .iter()
            .any(|prop| prop.starts_with("posts")),
        "{:?}",
        next.page().metadata.merge_props
    );
}
