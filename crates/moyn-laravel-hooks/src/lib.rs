//! A signed door per source, for Laravel for Rust applications.
//!
//! A source outside, such as GitHub, posts to `POST /hooks/{source}` (the prefix is
//! [`HooksServiceProvider::path`]). The door reads the raw body, up to the source's [`Source::max_bytes`], checks the
//! source's signature over those bytes before anything is parsed, compares in constant time, and hands the
//! application a [`Post`] it can trust came from the source. A post that fails is answered `404` and kept nowhere, so
//! the door tells a stranger nothing.
//!
//! The crate keeps no table and knows nothing of accounts. The application's [`Receive`] keeps the post and answers
//! whether it was new: a post is taken once by the application's own unique key on `source` and [`Post::key`]: the
//! first post of a key is answered `202`, a second `200`, and the second keeps nothing.
//!
//! # Replays
//!
//! GitHub, and sources like it, sign the body alone: not the delivery header, and no time. Whoever captures one
//! signed post can send it again, and the door can't tell that from the source's own redelivery. So by default
//! [`Post::key`] is a SHA-256 of the body ([`Dedupe::Body`]): a captured post sent again under a new delivery id is
//! answered `200` and kept nothing. This holds only while the application keeps the keys it has seen, and two real
//! posts with the very same bytes are taken as one. [`Dedupe::Delivery`] keys by the delivery header instead, which a
//! replay can change at will; choose it only for a source that signs its delivery id.

#![warn(missing_docs)]

mod signature;
#[cfg(feature = "testing")]
pub mod testing;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use laravel::config::Config;
use laravel::container::{Inject, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::middleware::{LimitBody, PreventRequestForgery, Throttle};
use laravel::http::{HeaderMap, Request, Response};
use sha2::{Digest, Sha256};

pub use signature::{HmacSha256, Signature};

/// The most bytes a post may carry unless its source sets another: 1 MiB. GitHub sends up to 25 MiB; raise it with
/// [`Source::max_bytes`] for a source whose posts run larger.
pub const MAX_BYTES: usize = 1024 * 1024;

/// Posts a minute from one address to one source unless the source sets another.
pub const PER_MINUTE: u32 = 120;

/// Where the doors lie unless [`HooksServiceProvider::path`] sets another: `/hooks/{source}`.
pub const PATH: &str = "/hooks";

/// What a post is taken once by: [`Post::key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Dedupe {
    /// A SHA-256 of the body, as `sha256:<hex>`: a captured post sent again under a new delivery id is still taken
    /// once. The default.
    #[default]
    Body,
    /// The delivery header as the source sent it. Safe only when the signature covers it.
    Delivery,
}

/// Who may post to a door: its name in the path, how it proves a post, the header that names a delivery, and its
/// limits.
#[derive(Clone)]
pub struct Source {
    name: String,
    signature: Arc<dyn Signature>,
    delivery_header: String,
    dedupe: Dedupe,
    max_bytes: usize,
    per_minute: u32,
}

impl Source {
    /// A source called `name`, whose posts carry `signature` and name their delivery in `delivery_header`.
    #[must_use]
    pub fn new(name: impl Into<String>, signature: impl Signature, delivery_header: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            signature: Arc::new(signature),
            delivery_header: delivery_header.into().to_ascii_lowercase(),
            dedupe: Dedupe::default(),
            max_bytes: MAX_BYTES,
            per_minute: PER_MINUTE,
        }
    }

    /// GitHub: `X-Hub-Signature-256` over the body under the webhook's secret, the delivery in `X-GitHub-Delivery`,
    /// taken once by the body's hash.
    #[must_use]
    pub fn github(secret: impl Into<Vec<u8>>) -> Self {
        Self::new(
            "github",
            HmacSha256::new(secret, "x-hub-signature-256", "sha256="),
            "x-github-delivery",
        )
    }

    /// The same source under another name, such as a second App of one install.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// What its posts are taken once by, [`Dedupe::Body`] unless set.
    #[must_use]
    pub fn dedupe(mut self, dedupe: Dedupe) -> Self {
        self.dedupe = dedupe;
        self
    }

    /// The most bytes one of its posts may carry, [`MAX_BYTES`] unless set. A larger post is refused `413`.
    #[must_use]
    pub fn max_bytes(mut self, bytes: usize) -> Self {
        self.max_bytes = bytes;
        self
    }

    /// Posts a minute it takes from one address, [`PER_MINUTE`] unless set. More are refused `429`.
    ///
    /// # Panics
    ///
    /// When `posts` is zero.
    #[must_use]
    pub fn per_minute(mut self, posts: u32) -> Self {
        assert!(posts > 0, "a source must take at least one post a minute");
        self.per_minute = posts;
        self
    }

    /// Its name, the last part of its door's path.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A post the door proved came from its source.
#[derive(Debug, Clone)]
pub struct Post {
    /// The name of the source it came from.
    pub source: String,
    /// The source's own id of this post, from its delivery header. Not covered by GitHub's signature: a hint for
    /// logs, not a key.
    pub delivery: String,
    /// What to take the post once by, together with `source`, as the source's [`Dedupe`] says.
    pub key: String,
    /// The headers it came with, names in lower case.
    pub headers: BTreeMap<String, String>,
    /// The body, the bytes the signature was checked over.
    pub body: Vec<u8>,
}

impl Post {
    /// A header by its name in lower case.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// What the application did with a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Received {
    /// Kept for the first time: `202`.
    Kept,
    /// The source sent this delivery before; nothing was written: `200`.
    Again,
    /// The application will not keep it, such as a post that names nothing it knows: `404`, as a bad signature.
    Refused,
}

/// A boxed future, as a trait object's method returns it.
pub type Pending<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// The application's side of the door: keep a proven post, once per delivery.
pub trait Receive: Send + Sync + 'static {
    /// Keep `post` if its [`Post::key`] is new for its source, and say what was done. Use a unique key on
    /// `(source, key)` so two posts at once can't both be kept.
    fn receive(&self, post: Post) -> Pending<'_, Received>;
}

/// The door's sources and its receiver, as the container holds them.
pub struct Hooks {
    path: String,
    sources: BTreeMap<String, Source>,
    receiver: Arc<dyn Receive>,
}

/// Adds `POST /hooks/{source}` for the sources given: a route of its own for each, with the source's limits.
pub struct HooksServiceProvider {
    path: String,
    sources: Vec<Source>,
    from_config: Option<Box<SourcesFromConfig>>,
    receiver: Arc<dyn Receive>,
}

/// Sources an install turns on in its settings, read once its configuration is loaded.
type SourcesFromConfig = dyn Fn(&Config) -> Vec<Source> + Send + Sync;

impl HooksServiceProvider {
    /// A door with no source yet, whose proven posts go to `receiver`.
    #[must_use]
    pub fn new(receiver: impl Receive) -> Self {
        Self {
            path: PATH.to_owned(),
            sources: Vec::new(),
            from_config: None,
            receiver: Arc::new(receiver),
        }
    }

    /// Where the doors lie, [`PATH`] unless set: each source's at `{path}/{name}`. A missing leading `/` is added
    /// and a trailing one dropped.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = format!("/{}", path.into().trim_matches('/'));
        self
    }

    /// Opens a door for `source`. A source not added has none: its path answers `404`.
    #[must_use]
    pub fn source(mut self, source: Source) -> Self {
        self.sources.push(source);
        self
    }

    /// Opens a door for each source the install's settings turn on, with the secrets and limits they hold.
    #[must_use]
    pub fn sources(mut self, from_config: impl Fn(&Config) -> Vec<Source> + Send + Sync + 'static) -> Self {
        self.from_config = Some(Box::new(from_config));
        self
    }
}

impl ServiceProvider for HooksServiceProvider {
    fn register(&self, app: &mut Registrar) {
        let configured = self
            .from_config
            .as_ref()
            .map(|from_config| from_config(app.config()))
            .unwrap_or_default();
        let sources: BTreeMap<String, Source> = self
            .sources
            .iter()
            .cloned()
            .chain(configured)
            .map(|source| (source.name.clone(), source))
            .collect();
        let routes: Vec<(String, usize, u32)> = sources
            .values()
            .map(|source| (source.name.clone(), source.max_bytes, source.per_minute))
            .collect();
        let path = self.path.clone();
        app.instance(Hooks {
            path: path.clone(),
            sources,
            receiver: Arc::clone(&self.receiver),
        });
        app.routing().web(move |route| {
            for (name, max_bytes, per_minute) in &routes {
                route
                    .post(&format!("{path}/{name}"), door)
                    .middleware(LimitBody::bytes(*max_bytes))
                    .middleware(Throttle::per_minute(*per_minute).bucket(format!("hooks:{name}")))
                    .without_middleware::<PreventRequestForgery>();
            }
        });
    }
}

/// `POST /hooks/{source}`: `202` for a post kept, `200` for one taken before, `404` for anything else.
///
/// # Errors
///
/// `404` for a post that isn't proven or that the receiver refuses; whatever the receiver fails with.
pub async fn door(hooks: Inject<Hooks>, request: Request) -> laravel::Result<Response> {
    let Some(post) = proven(&hooks, &request) else {
        return Err(laravel::abort(404));
    };

    match hooks.receiver.receive(post).await? {
        Received::Kept => Ok(Response::new(()).with_status(202)),
        Received::Again => Ok(Response::new(())),
        Received::Refused => Err(laravel::abort(404)),
    }
}

fn proven(hooks: &Hooks, request: &Request) -> Option<Post> {
    let name = request.path().strip_prefix(hooks.path.as_str())?.strip_prefix('/')?;
    let source = hooks.sources.get(name)?;
    let body = request.content().map(|bytes| bytes.to_vec()).unwrap_or_default();
    if !source.signature.holds(request.headers(), &body) {
        return None;
    }
    let delivery = request.header(source.delivery_header.as_str())?.trim();
    if delivery.is_empty() || delivery.len() > 200 {
        return None;
    }
    let key = match source.dedupe {
        Dedupe::Body => format!("sha256:{}", hex::encode(Sha256::digest(&body))),
        Dedupe::Delivery => delivery.to_owned(),
    };

    Some(Post {
        source: source.name.clone(),
        delivery: delivery.to_owned(),
        key,
        headers: plain(request.headers()),
        body,
    })
}

fn plain(headers: &HeaderMap) -> BTreeMap<String, String> {
    headers
        .iter()
        .filter_map(|(name, value)| Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned())))
        .collect()
}
