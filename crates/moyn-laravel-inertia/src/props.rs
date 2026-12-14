//! The fields of a props struct that are worked out only when the response includes them.
//!
//! A `Prop` of the framework does not serialize, so a serde struct cannot hold one. A lazy field instead writes a
//! stand-in while its struct turns into JSON and hands its `Prop` over through a thread-local; [`into_props`] puts
//! the prop in the stand-in's place. Serde serializes a struct on one thread, in one call; outside `into_props` a lazy
//! field refuses to serialize.

use std::future::Future;
use std::marker::PhantomData;

use laravel::inertia::{self, Prop, Props};

/// A prop of a page struct whose value is worked out only when the response includes it: on a full visit, and on a
/// partial reload that asks for it. Typed as the value it gives.
pub struct Lazy<T> {
    prop: Held,
    of: PhantomData<fn() -> T>,
}

/// A prop of a page struct that the first response leaves out: deferred, so the page asks for it right after it
/// shows, or optional, so only a partial reload that names it gets it. Typed `T | undefined`.
pub struct Later<T> {
    prop: Held,
    of: PhantomData<fn() -> T>,
}

/// A prop computed only when the response includes it.
pub fn lazy<T, F, Fut>(work: F) -> Lazy<T>
where
    T: serde::Serialize,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = laravel::Result<T>> + Send + 'static,
{
    Lazy::new(inertia::try_lazy(work))
}

/// A prop computed once per `key`: the browser keeps it and names the key on later visits, of any page, and then it is
/// not computed again. The key names what the value turns on, such as `people.groups:{school}:{day}`: the browser
/// keeps one value per key, so two pages that share a key share the value.
pub fn once<T, F, Fut>(key: impl Into<String>, work: F) -> Lazy<T>
where
    T: serde::Serialize,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = laravel::Result<T>> + Send + 'static,
{
    Lazy::new(inertia::try_lazy(work).once_as(key))
}

/// A page of a list that `<InfiniteScroll>` grows: the paginator `work` gives, its items under `data`. Inertia lists its
/// cursors in the page's `scrollProps` and merges each next page into the rows the browser holds. Like [`lazy`], the
/// work runs only when the response includes the prop. A reload for the next page skips the page's other lazy fields;
/// its plain fields are still built, so make them lazy too where they cost.
pub fn scroll<T, F, Fut>(work: F) -> Lazy<T>
where
    T: serde::Serialize + inertia::ProvidesScrollMetadata,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = laravel::Result<T>> + Send + 'static,
{
    Lazy::new(inertia::scroll_with(work))
}

/// A prop the page asks for right after it shows, for a slow panel under `<Deferred>`.
pub fn defer<T, F, Fut>(work: F) -> Later<T>
where
    T: serde::Serialize,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = laravel::Result<T>> + Send + 'static,
{
    Later::new(inertia::try_lazy(work).deferred())
}

/// A prop sent only to a partial reload that names it, such as search results.
pub fn optional<T, F, Fut>(work: F) -> Later<T>
where
    T: serde::Serialize,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = laravel::Result<T>> + Send + 'static,
{
    Later::new(inertia::try_lazy(work).optional())
}

impl<T> Lazy<T> {
    fn new(prop: Prop) -> Self {
        Self {
            prop: Held::new(prop),
            of: PhantomData,
        }
    }

    /// The prop reloads when one of these broadcasts reaches the page: `.live(inertia::on(&event)?)`. The page lists
    /// the listeners; the app's live transport (`moyn-laravel-relay`) carries the events.
    #[must_use]
    pub fn live(self, listeners: impl IntoIterator<Item = inertia::LiveListener>) -> Self {
        match self.prop.take() {
            Some(prop) => Self::new(prop.live(listeners)),
            None => self,
        }
    }
}

impl<T> Later<T> {
    fn new(prop: Prop) -> Self {
        Self {
            prop: Held::new(prop),
            of: PhantomData,
        }
    }

    /// The prop reloads when one of these broadcasts reaches the page: `.live(inertia::on(&event)?)`. The page lists
    /// the listeners; the app's live transport (`moyn-laravel-relay`) carries the events.
    #[must_use]
    pub fn live(self, listeners: impl IntoIterator<Item = inertia::LiveListener>) -> Self {
        match self.prop.take() {
            Some(prop) => Self::new(prop.live(listeners)),
            None => self,
        }
    }
}

/// The prop of a field, until the render takes it.
struct Held(std::sync::Mutex<Option<Prop>>);

impl Held {
    fn new(prop: Prop) -> Self {
        Self(std::sync::Mutex::new(Some(prop)))
    }

    fn take(&self) -> Option<Prop> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }
}

impl<T> std::fmt::Debug for Lazy<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lazy")
    }
}

impl<T> std::fmt::Debug for Later<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Later")
    }
}

/// The key of the stand-in a lazy field writes while its struct turns into JSON; nothing else writes it.
const STAND_IN: &str = "\u{0}pages::lazy";

thread_local! {
    /// The props the lazy fields handed over during one `into_props`, by the number in their stand-in; `None` outside
    /// it, where a lazy field refuses to serialize.
    static HANDED: std::cell::RefCell<Option<Vec<Option<Prop>>>> = const { std::cell::RefCell::new(None) };
}

/// Opens the hand-over for one `into_props`, and closes it however that ends.
struct Handing;

impl Handing {
    fn open() -> Self {
        HANDED.set(Some(Vec::new()));
        Self
    }

    fn take(&self) -> Vec<Option<Prop>> {
        HANDED.take().unwrap_or_default()
    }
}

impl Drop for Handing {
    fn drop(&mut self) {
        HANDED.set(None);
    }
}

fn hand_over<S: serde::Serializer>(held: &Held, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::{Error as _, SerializeMap as _};
    let index = HANDED.with_borrow_mut(|handed| -> Result<usize, &str> {
        let handed = handed
            .as_mut()
            .ok_or("a struct with a lazy field turns into JSON only through render or share")?;
        let prop = held.take().ok_or("a lazy prop was rendered twice")?;
        handed.push(Some(prop));
        Ok(handed.len() - 1)
    });
    let index = index.map_err(S::Error::custom)?;
    let mut map = serializer.serialize_map(Some(1))?;
    map.serialize_entry(STAND_IN, &index)?;
    map.end()
}

impl<T> serde::Serialize for Lazy<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        hand_over(&self.prop, serializer)
    }
}

impl<T> serde::Serialize for Later<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        hand_over(&self.prop, serializer)
    }
}

/// Turns a props struct into props: each field under its name, a lazy field as the prop it holds.
pub(crate) fn into_props(props: impl serde::Serialize) -> Result<Props, String> {
    let handing = Handing::open();
    let value = serde_json::to_value(props).map_err(|error| error.to_string());
    let mut handed = handing.take();
    drop(handing);
    let serde_json::Value::Object(fields) = value? else {
        return Err("a props struct must serialize to an object".to_owned());
    };
    let mut props = Props::new();
    for (name, value) in fields {
        match stand_in(&value).and_then(|index| handed.get_mut(index)?.take()) {
            Some(prop) => props.insert(name, prop),
            None => props.insert(name, value),
        };
    }
    if handed.iter().any(Option::is_some) {
        return Err("a lazy prop must be a field of the props struct itself, not of a struct it holds".to_owned());
    }
    Ok(props)
}

fn stand_in(value: &serde_json::Value) -> Option<usize> {
    let serde_json::Value::Object(map) = value else {
        return None;
    };
    if map.len() != 1 {
        return None;
    }
    usize::try_from(map.get(STAND_IN)?.as_u64()?).ok()
}

/// A lazy field is typed as the value it gives.
impl<T: ts_rs::TS> ts_rs::TS for Lazy<T> {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;

    fn name(cfg: &ts_rs::Config) -> String {
        T::name(cfg)
    }

    fn inline(cfg: &ts_rs::Config) -> String {
        T::inline(cfg)
    }

    fn visit_dependencies(v: &mut impl ts_rs::TypeVisitor)
    where
        Self: 'static,
    {
        T::visit_dependencies(v);
    }

    fn visit_generics(v: &mut impl ts_rs::TypeVisitor)
    where
        Self: 'static,
    {
        T::visit_generics(v);
        v.visit::<T>();
    }

    fn decl(_: &ts_rs::Config) -> String {
        unreachable!("a lazy prop is a field, never a declared type")
    }

    fn decl_concrete(_: &ts_rs::Config) -> String {
        unreachable!("a lazy prop is a field, never a declared type")
    }
}

/// A field the first response leaves out is typed `T | undefined`: the page meets it missing.
impl<T: ts_rs::TS> ts_rs::TS for Later<T> {
    type WithoutGenerics = Self;
    type OptionInnerType = Self;

    fn name(cfg: &ts_rs::Config) -> String {
        format!("{} | undefined", T::name(cfg))
    }

    fn inline(cfg: &ts_rs::Config) -> String {
        format!("{} | undefined", T::inline(cfg))
    }

    fn visit_dependencies(v: &mut impl ts_rs::TypeVisitor)
    where
        Self: 'static,
    {
        T::visit_dependencies(v);
    }

    fn visit_generics(v: &mut impl ts_rs::TypeVisitor)
    where
        Self: 'static,
    {
        T::visit_generics(v);
        v.visit::<T>();
    }

    fn decl(_: &ts_rs::Config) -> String {
        unreachable!("a later prop is a field, never a declared type")
    }

    fn decl_concrete(_: &ts_rs::Config) -> String {
        unreachable!("a later prop is a field, never a declared type")
    }
}
