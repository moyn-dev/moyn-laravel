# moyn-laravel-hooks

A signed door per source for Laravel for Rust applications (`laravel-rust` 0.3): a source outside, such as GitHub,
posts to `POST /hooks/{source}`, and the application gets only posts the source proved it sent.

The door reads the raw body, checks the source's signature over those bytes before anything is parsed, compares in
constant time, and hands the application a `Post`. A post that fails, or comes to a source not set up, is answered
`404` and kept nowhere, so the door tells a stranger nothing. The crate keeps no table and knows nothing of
accounts.

## Adding it to an application

The application keeps posts, once each, through its own `Receive`:

```rust
use laravel::Application;
use moyn_laravel_hooks::{HooksServiceProvider, Pending, Post, Receive, Received, Source};

struct Deliveries;

impl Receive for Deliveries {
    fn receive(&self, post: Post) -> Pending<'_, Received> {
        Box::pin(async move {
            // Insert with a unique key on (post.source, post.key): a row already there means "again".
            Ok(Received::Kept)
        })
    }
}

Application::configure()
    .with_providers(|providers| {
        providers.add(
            HooksServiceProvider::new(Deliveries)
                .sources(|_config| vec![Source::github(std::env::var("GITHUB_WEBHOOK_SECRET").unwrap_or_default())]),
        );
    })
```

`Received::Kept` answers `202`, `Received::Again` `200` (nothing written), and `Received::Refused` `404`, as a bad
signature does. A source with an empty secret takes nothing.

## Settings

| Setting | Default | Where |
| --- | --- | --- |
| Where the doors lie | `/hooks`, so `/hooks/{name}` | `HooksServiceProvider::path` |
| Largest body | 1 MiB; larger is refused `413` | `Source::max_bytes` |
| Posts a minute from one address | 120; more are refused `429` | `Source::per_minute` |
| What a post is taken once by | a SHA-256 of its body | `Source::dedupe` |

GitHub sends up to 25 MiB; raise `max_bytes` for a source whose posts run large. The rate limit counts by the
client's address: behind a proxy, set the framework's trusted proxies, or every post looks like the proxy's.

## Replays

GitHub, and sources like it, sign the body alone: not the `X-GitHub-Delivery` header, and no time. Whoever captures
one signed post can send it again, and the door can't tell that from GitHub's own redelivery.

So by default `Post::key` is `sha256:<hex>` of the body (`Dedupe::Body`): a captured post sent again under a new
delivery id is answered `200` and keeps nothing. Two limits stand:

- It holds only while the application keeps the keys it has seen. Drop old keys and an old post can come back.
- Two real posts with the very same bytes are taken as one.

`Dedupe::Delivery` keys by the delivery header instead. A replay can set that header to anything, so choose it only
for a source that signs its delivery id. `Post::delivery` is still there for logs.

## Testing an application

The `testing` feature signs posts and replays recorded ones; leave it off in production builds:

```toml
[dev-dependencies]
moyn-laravel-hooks = { git = "https://github.com/moyn-dev/moyn-laravel", tag = "v0.1.1", features = ["testing"] }
```

```rust
use moyn_laravel_hooks::testing::Delivery;

let delivery = Delivery::github("test-secret", "ping", "d-1", &json!({ "zen": "hi" }));
let recorded = Delivery::replay_github("tests/fixtures/github-push.json", "test-secret");
```

## Licence

MIT, see [LICENSE](LICENSE).
