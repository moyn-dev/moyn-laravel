# moyn-laravel-inertia

Inertia pages from typed structs for a Laravel for Rust app. Each page is one props struct with a generated
TypeScript type; a prop may be worked out only when the response includes it; each route gets a typed helper written
from the router. Both generated folders are committed and checked by one test each.

```rust
use moyn_laravel_inertia::{self as pages, Lazy, Later};

#[derive(Serialize, TS)]
pub struct NoticesIndex {
    pub school: String,
    /// Worked out on a full visit, and on a partial reload that names it. Typed `Array<Notice>`.
    pub notices: Lazy<Vec<Notice>>,
    /// Asked for right after the page shows. Typed `number | undefined`.
    pub unread: Later<u32>,
}
moyn_laravel_inertia::page!(NoticesIndex, "Notices/Index");

pub async fn index(caller: Caller) -> laravel::Result<inertia::Page> {
    let (a, b) = (caller.clone(), caller.clone());
    Ok(pages::render(NoticesIndex {
        school: caller.school().handle.clone(),
        notices: pages::lazy(async move || notices(&a).await),
        unread: pages::defer(async move || unread(&b).await),
    }))
}

// The props every page receives; it may hold lazy fields too.
#[derive(Serialize, TS)]
pub struct SharedProps { pub locale: String }
moyn_laravel_inertia::shared!(SharedProps);
// In `inertia::Middleware::share`: pages::share(SharedProps { locale: "de".into() })
```

`pages::once(key, work)` is a `Lazy` the browser keeps by `key` across pages; `pages::optional(work)` is a `Later`
sent only to a reload that names it. `pages::scroll(work)` is a `Lazy` holding a paginator for `<InfiniteScroll>`:
Inertia lists its cursors and merges each next page into the rows the browser holds. A lazy field must be a field of the struct itself. `page_type!(Flash)`
registers a struct a page gets outside its props, such as a flash struct for `pages::flash(…)`.

Add `InertiaServiceProvider` to the app's providers for the two commands, and check what they write in one test file:

```sh
cargo run -- pages:ts    # every registered struct's type, to TS_RS_EXPORT_DIR (resources/js/types)
cargo run -- routes:ts   # a helper per handler, to resources/js/routes/<module>.ts; on a local install
```

```rust
// tests/generated.rs
const ROOT: &str = env!("CARGO_MANIFEST_DIR");

#[laravel::test]
async fn the_generated_files_are_committed(app: Application) {
    moyn_laravel_inertia::check::types(ROOT);
    moyn_laravel_inertia::check::routes(ROOT, app.routes());
}
```

A helper is named by its handler's path without `app`, `http` and `handlers`: `app::notices::handlers::write::store`
is `write.store` in `notices.ts`. `routes:ts` refuses a handler on two routes, a first name strict code cannot declare
(or `route`), and a method a page cannot send. On the page, `notices.write.store({ school })` is Inertia's
`{ url, method }`, and `notices.reading.show.url({ school, notice })` the address alone.

## The client

`client/route.ts` makes the helpers, and `client/inertia.ts` types `usePage()` from the shared props and the flash
structs. Copy both to `resources/js/lib/` from this crate at the tag or `rev` the app takes, here from a clone beside the app:

```sh
git -C ../moyn-laravel show <tag>:crates/moyn-laravel-inertia/client/route.ts > resources/js/lib/route.ts
git -C ../moyn-laravel show <tag>:crates/moyn-laravel-inertia/client/inertia.ts > resources/js/lib/inertia.ts
```

`route.ts` is the other half of `routes:ts`: take it again when you raise the `rev`. `inertia.ts` is the app's once
copied: add its own `InertiaConfig` fields there. Set `TS_RS_EXPORT_DIR = "resources/js/types"` in `.cargo/config.toml`
`[env]`, keep the shared struct named `SharedProps`, and leave the two folders to the commands (no formatter).
