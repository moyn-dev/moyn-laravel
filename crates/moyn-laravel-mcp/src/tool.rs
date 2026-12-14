//! A tool: a route, the input struct it validates, and the answer it gives.

use laravel::http::Method;
use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, SchemaGenerator};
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
    /// The schema of what the route answers on success, when the tool declares it.
    pub(crate) output_schema: Option<Value>,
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

    /// The route answers `R` on success, as serde writes it: `tools/list` gives its schema as the tool's
    /// `outputSchema`, and a successful call's `structuredContent` is the route's JSON answer, or the structured value
    /// of its [`ToolResult`](crate::ToolResult). Give the type the route itself answers, such as the `R` of its
    /// `Json<R>`, so the schema can't drift from the answer.
    ///
    /// MCP's protocol versions up to `2025-11-25` want an object here; an enum whose every variant serde writes as
    /// an object, such as an untagged enum of structs, counts as one and is listed with `type: "object"` beside its
    /// branches. A failed call of such a tool carries no `structuredContent`, since
    /// its error doesn't match the schema; and a successful one whose route answers no JSON object is marked as an
    /// error.
    ///
    /// # Panics
    ///
    /// When serde may write `R` as something other than a JSON object, such as a list, a string, an `Option` or an
    /// enum with a unit variant: a mistake in code.
    #[must_use]
    pub fn answers<R: JsonSchema>(mut self) -> Self {
        let generator = SchemaGenerator::new(SchemaSettings::draft2020_12().for_serialize());
        let mut schema = plain(serde_json::to_value(generator.into_root_schema_for::<R>()).unwrap_or_default());
        let defs = schema.get("$defs").cloned().unwrap_or_default();
        assert!(
            writes_an_object(&schema, &defs, 0),
            "The tool `{}` answers a type serde may write as something other than a JSON object; MCP wants a tool's \
             structured answer to be an object.",
            self.name
        );
        if let Some(object) = schema.as_object_mut() {
            object.entry("type").or_insert_with(|| json!("object"));
        }
        self.output_schema = Some(schema);
        self
    }

    /// The tool's name, as clients call it.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The schema of the tool's arguments, as `tools/list` gives it: the input struct's fields and the route
    /// parameters.
    #[must_use]
    pub const fn input_schema(&self) -> &Value {
        &self.input_schema
    }

    /// The schema of the tool's answer, as `tools/list` gives it, when it declares one with
    /// [`answers`](Self::answers).
    #[must_use]
    pub const fn output_schema(&self) -> Option<&Value> {
        self.output_schema.as_ref()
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
            output_schema: None,
        }
    }

    pub(crate) fn listing(&self) -> Value {
        let mut listing =
            json!({ "name": self.name, "description": self.description, "inputSchema": self.input_schema });
        if let Some(output_schema) = &self.output_schema {
            listing["outputSchema"] = output_schema.clone();
        }
        listing
    }
}

/// Whether every value `schema` allows is a JSON object: its type says so, or each branch of its `anyOf` or `oneOf`
/// is one, or one part of its `allOf`, following `$ref`s into `defs`.
fn writes_an_object(schema: &Value, defs: &Value, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let Some(schema) = schema.as_object() else {
        return false;
    };
    if let Some(kind) = schema.get("type") {
        return kind == "object";
    }
    if let Some(Value::String(reference)) = schema.get("$ref") {
        return reference
            .strip_prefix("#/$defs/")
            .and_then(|name| defs.get(name))
            .is_some_and(|target| writes_an_object(target, defs, depth + 1));
    }
    let every = |key: &str| {
        schema.get(key).and_then(Value::as_array).is_some_and(|branches| {
            !branches.is_empty() && branches.iter().all(|branch| writes_an_object(branch, defs, depth + 1))
        })
    };
    if schema.contains_key("anyOf") || schema.contains_key("oneOf") {
        return (!schema.contains_key("anyOf") || every("anyOf")) && (!schema.contains_key("oneOf") || every("oneOf"));
    }
    schema
        .get("allOf")
        .and_then(Value::as_array)
        .is_some_and(|parts| parts.iter().any(|part| writes_an_object(part, defs, depth + 1)))
}

/// A schema without the keys that only name it.
fn plain(mut schema: Value) -> Value {
    if let Some(object) = schema.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    schema
}
