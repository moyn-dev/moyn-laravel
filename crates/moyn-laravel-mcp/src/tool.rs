//! A tool: a route, and the input struct it validates.

use laravel::http::Method;
use schemars::JsonSchema;
use serde_json::{Map, Value, json};

/// A tool the endpoint offers: calling it sends a request to `uri`, with `{name}` parts filled from the call's
/// arguments and the rest sent as the route's body (or query string, for `GET`).
#[derive(Debug, Clone)]
pub struct Tool {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) method: Method,
    pub(crate) uri: String,
    pub(crate) params: Vec<String>,
    /// What fills an optional route parameter the call leaves out, by its name.
    pub(crate) stand_ins: Vec<(String, String)>,
    pub(crate) input_schema: Value,
}

/// The input of a tool whose route takes none besides its route parameters.
#[derive(Debug, JsonSchema)]
pub struct NoInput {}

impl Tool {
    /// A tool that posts `T`, the route's `Valid<T>` input, as JSON to `uri`.
    #[must_use]
    pub fn post<T: JsonSchema>(name: impl Into<String>, uri: impl Into<String>) -> Self {
        Self::new::<T>(Method::POST, name.into(), uri.into())
    }

    /// A tool that changes what `uri` names, sending `T`, the route's `Valid<T>` input, as JSON.
    #[must_use]
    pub fn patch<T: JsonSchema>(name: impl Into<String>, uri: impl Into<String>) -> Self {
        Self::new::<T>(Method::PATCH, name.into(), uri.into())
    }

    /// A tool that sends `DELETE` to `uri`, with `T`, the route's `Valid<T>` input, as JSON.
    #[must_use]
    pub fn delete<T: JsonSchema>(name: impl Into<String>, uri: impl Into<String>) -> Self {
        Self::new::<T>(Method::DELETE, name.into(), uri.into())
    }

    /// A tool that reads `uri`, sending `T`, the route's `Query<T>`, as its query string.
    #[must_use]
    pub fn get<T: JsonSchema>(name: impl Into<String>, uri: impl Into<String>) -> Self {
        Self::new::<T>(Method::GET, name.into(), uri.into())
    }

    /// What the tool does, as a client's model reads it. Anyone who reaches the endpoint can read it.
    #[must_use]
    pub fn describe(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// The route parameter `name`, such as `channel` in `/api/channels/{channel}/lines`, typed as `P`.
    ///
    /// # Panics
    ///
    /// When the route has no such parameter: a tool that can't fill its route is a mistake in code.
    #[must_use]
    pub fn param<P: JsonSchema>(self, name: &str) -> Self {
        self.route_param::<P>(name, true)
    }

    /// The route parameter `name`, typed as `P`, which a call may leave out: the route then takes `stand_in` in its
    /// place, such as `-` for "the caller's default", which the route resolves itself.
    ///
    /// # Panics
    ///
    /// As for [`param`](Self::param).
    #[must_use]
    pub fn param_or<P: JsonSchema>(self, name: &str, stand_in: &str) -> Self {
        let mut tool = self.route_param::<P>(name, false);
        tool.stand_ins.push((name.to_owned(), stand_in.to_owned()));
        tool
    }

    fn route_param<P: JsonSchema>(mut self, name: &str, required: bool) -> Self {
        assert!(
            self.uri.contains(&format!("{{{name}}}")),
            "The route `{}` of the tool `{}` has no parameter `{name}`.",
            self.uri,
            self.name
        );
        assert!(
            !self.params.iter().any(|known| known == name)
                && self.input_schema.pointer(&format!("/properties/{name}")).is_none(),
            "The tool `{}` names `{name}` twice: as a route parameter and as an input field, or as two parameters.",
            self.name
        );
        let schema = plain(serde_json::to_value(schemars::schema_for!(P)).unwrap_or_default());
        let object = self
            .input_schema
            .as_object_mut()
            .expect("a tool's input schema is an object");
        object
            .entry("properties")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .expect("properties are an object")
            .insert(name.to_owned(), schema);
        if required {
            let required = object.entry("required").or_insert_with(|| json!([]));
            if let Some(required) = required.as_array_mut() {
                required.push(Value::String(name.to_owned()));
            }
        }
        self.params.push(name.to_owned());
        self
    }

    fn new<T: JsonSchema>(method: Method, name: String, uri: String) -> Self {
        let mut input_schema = plain(serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default());
        if let Some(object) = input_schema.as_object_mut() {
            object.insert("type".to_owned(), json!("object"));
            object.entry("properties").or_insert_with(|| json!({}));
        }

        Self {
            description: name.clone(),
            name,
            method,
            uri,
            params: Vec::new(),
            stand_ins: Vec::new(),
            input_schema,
        }
    }

    pub(crate) fn listing(&self) -> Value {
        json!({ "name": self.name, "description": self.description, "inputSchema": self.input_schema })
    }
}

/// A schema without the keys that only name it.
fn plain(mut schema: Value) -> Value {
    if let Some(object) = schema.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    schema
}
