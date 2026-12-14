//! The one way to render a page, and the list of what is registered.

use laravel::inertia::{self, Props};

use crate::props::into_props;

/// A props struct that is a whole page. Implemented by [`page!`](crate::page!).
pub trait Page: serde::Serialize + ts_rs::TS + Send + 'static {
    const COMPONENT: &'static str;
}

/// The props every page receives, from the Inertia middleware's `share`. Implemented by
/// [`shared!`](crate::shared!).
pub trait Shared: serde::Serialize + ts_rs::TS + Send + 'static {}

/// What a registered struct is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A page's props, with the page's component.
    Page(&'static str),
    /// The shared props.
    Shared,
    /// A type a page receives outside its props struct, such as a flash struct: only its TypeScript is written.
    Type,
}

/// A struct that `page!`, `shared!` or `page_type!` registered.
#[derive(Debug)]
pub struct Registered {
    props: &'static str,
    kind: Kind,
    export: fn(&ts_rs::Config) -> Result<(), ts_rs::ExportError>,
}

impl Registered {
    #[doc(hidden)]
    pub const fn new(
        props: &'static str,
        kind: Kind,
        export: fn(&ts_rs::Config) -> Result<(), ts_rs::ExportError>,
    ) -> Self {
        Self { props, kind, export }
    }

    /// The struct's name, as the macro was given it; its TypeScript type has the same name.
    #[must_use]
    pub const fn props(&self) -> &'static str {
        self.props
    }

    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    /// The page's component, for a page.
    #[must_use]
    pub const fn component(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Page(component) => Some(component),
            Kind::Shared | Kind::Type => None,
        }
    }

    /// Writes the struct's TypeScript type and every type it holds under the config's folder.
    ///
    /// # Errors
    ///
    /// When ts-rs cannot write a file.
    pub fn export(&self, config: &ts_rs::Config) -> Result<(), ts_rs::ExportError> {
        (self.export)(config)
    }
}

inventory::collect!(Registered);

/// Everything registered, in no fixed order.
pub fn registered() -> impl Iterator<Item = &'static Registered> {
    inventory::iter::<Registered>.into_iter()
}

/// Ties a props struct to its page component, and registers it.
///
/// ```ignore
/// moyn_laravel_inertia::page!(PeopleIndex, "People/Index");
/// ```
#[macro_export]
macro_rules! page {
    ($props:ident, $component:literal) => {
        impl $crate::Page for $props {
            const COMPONENT: &'static str = $component;
        }

        $crate::__private::inventory::submit! {
            $crate::Registered::new(
                stringify!($props),
                $crate::Kind::Page($component),
                <$props as $crate::__private::ts_rs::TS>::export_all,
            )
        }
    };
}

/// Marks the struct of the shared props, and registers it.
#[macro_export]
macro_rules! shared {
    ($props:ident) => {
        impl $crate::Shared for $props {}

        $crate::__private::inventory::submit! {
            $crate::Registered::new(
                stringify!($props),
                $crate::Kind::Shared,
                <$props as $crate::__private::ts_rs::TS>::export_all,
            )
        }
    };
}

/// Registers a type a page receives outside its props struct, such as a flash struct, so `pages:ts` writes it.
#[macro_export]
macro_rules! page_type {
    ($ty:ty) => {
        $crate::__private::inventory::submit! {
            $crate::Registered::new(
                stringify!($ty),
                $crate::Kind::Type,
                <$ty as $crate::__private::ts_rs::TS>::export_all,
            )
        }
    };
}

/// Renders a page from its props struct. A field that is a [`Lazy`](crate::Lazy) or a [`Later`](crate::Later) goes
/// out as the prop it holds, so its work runs only when the response includes it.
pub fn render<P: Page>(props: P) -> inertia::Page {
    match into_props(props) {
        Ok(props) => inertia::render(P::COMPONENT, props),
        Err(error) => inertia::render(P::COMPONENT, Failed(error)),
    }
}

/// Turns the shared props struct into the props the middleware's `share` returns. It may hold lazy fields too.
///
/// # Errors
///
/// When the struct does not turn into a JSON object, or holds a lazy field below its own fields.
pub fn share<S: Shared>(props: S) -> laravel::Result<Props> {
    into_props(props).map_err(laravel::Error::msg)
}

/// Flashes a flash struct to the next page: each field that holds a value, under its name. Register the struct with
/// [`page_type!`](crate::page_type!) and add it to the client's `Flash`, so the page reads `usePage().flash` typed.
///
/// # Errors
///
/// When the struct is not an object, or on a route without Inertia's middleware.
pub fn flash(flash: impl serde::Serialize) -> laravel::Result<()> {
    let serde_json::Value::Object(fields) =
        serde_json::to_value(flash).map_err(|error| laravel::Error::msg(error.to_string()))?
    else {
        return Err(laravel::Error::msg("a flash struct must serialize to an object"));
    };
    for (key, value) in fields {
        if !value.is_null() {
            inertia::flash(key, value)?;
        }
    }
    Ok(())
}

/// Props that failed to turn into JSON: rendering them fails the response with the reason.
struct Failed(String);

impl serde::Serialize for Failed {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom(&self.0))
    }
}
