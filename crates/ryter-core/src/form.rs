//! A form: the fields an MCP server's elicitation asks for (0.79.0), or
//! the model's `ask_user` when it sends a schema. Read here from the flat
//! JSON Schema MCP allows (`requestedSchema`): an object whose properties
//! are each a string, a number or integer, a boolean, or a string `enum`
//! (a choice). Both screens draw it from [`Form`]; the editing state they
//! share is `ryter_app::form::FormState`. What is sent back is checked
//! here, against the same fields ([`Form::check`]).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Most fields a form is read with: past it the schema is refused.
pub const MAX_FIELDS: usize = 24;
/// Most choices one field offers.
pub const MAX_CHOICES: usize = 64;

/// A form to fill in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Form {
    /// Its fields, in the schema's order.
    pub fields: Vec<Field>,
}

/// One field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Its key in the answer.
    pub name: String,
    /// What the screens call it: the schema's `title`, else the name.
    pub title: String,
    /// The schema's `description`, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// An answer is needed.
    #[serde(default)]
    pub required: bool,
    /// What kind of value it takes.
    #[serde(flatten)]
    pub kind: FieldKind,
}

/// What a field takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldKind {
    /// A line of text.
    Text {
        /// What it starts as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        /// Fewest characters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u64>,
        /// Most characters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u64>,
        /// `email`, `uri`, `date`, `date-time`: a hint, not checked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
    },
    /// A number.
    Number {
        /// Whole numbers only.
        #[serde(default)]
        integer: bool,
        /// What it starts as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<f64>,
        /// Smallest allowed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minimum: Option<f64>,
        /// Largest allowed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        maximum: Option<f64>,
    },
    /// Yes or no.
    Boolean {
        /// What it starts as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    /// One of a list.
    Choice {
        /// The values sent back.
        options: Vec<String>,
        /// What the screens show for each (`enumNames`), else the values.
        labels: Vec<String>,
        /// The value it starts as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
}

/// What came of a form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "content", rename_all = "snake_case")]
pub enum FormReply {
    /// Filled in and sent: each field's value by name.
    Accept(Map<String, Value>),
    /// The user said no to giving it.
    Decline,
    /// Closed without an answer (Esc, a stop, nobody there).
    Cancel,
}

impl FormReply {
    /// The elicitation result MCP expects: `{"action":"accept","content":{…}}`.
    pub fn to_mcp(&self) -> Value {
        match self {
            Self::Accept(content) => {
                serde_json::json!({ "action": "accept", "content": content })
            }
            Self::Decline => serde_json::json!({ "action": "decline" }),
            Self::Cancel => serde_json::json!({ "action": "cancel" }),
        }
    }
}

impl Form {
    /// Read a flat object schema. Refused, with why: not an object, no
    /// properties, a property that is an object or a list, more than
    /// [`MAX_FIELDS`] fields.
    pub fn from_schema(schema: &Value) -> Result<Self, String> {
        let obj = schema
            .as_object()
            .ok_or_else(|| "the form's schema is not an object".to_string())?;
        if let Some(t) = obj.get("type").and_then(Value::as_str) {
            if t != "object" {
                return Err(format!("the form's schema is of type {t}, not object"));
            }
        }
        let props = obj
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| "the form's schema has no properties".to_string())?;
        if props.is_empty() {
            return Err("the form's schema has no properties".into());
        }
        if props.len() > MAX_FIELDS {
            return Err(format!(
                "the form has {} fields; Ryter shows up to {MAX_FIELDS}",
                props.len()
            ));
        }
        let required: Vec<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut fields = Vec::new();
        for (name, p) in props {
            fields.push(field(name, p, required.contains(&name.as_str()))?);
        }
        Ok(Self { fields })
    }

    /// Read the fields the model's `ask_user` sends: a list, in the order
    /// to show them, each `{name, type, title?, description?, options?,
    /// required?, default?}` with `type` one of text, number, integer,
    /// boolean, choice (choice takes `options`).
    pub fn from_fields(fields: &Value) -> Result<Self, String> {
        let list = fields
            .as_array()
            .ok_or_else(|| "fields is a list of fields".to_string())?;
        let mut props = Map::new();
        let mut required = Vec::new();
        let mut order = Vec::new();
        for f in list {
            let name = f
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| "each field needs a name".to_string())?;
            let mut p = Map::new();
            let ty = f.get("type").and_then(Value::as_str).unwrap_or("text");
            match ty {
                "text" | "string" => {
                    p.insert("type".into(), "string".into());
                }
                "number" | "integer" | "boolean" => {
                    p.insert("type".into(), ty.into());
                }
                "choice" | "enum" => {
                    p.insert("type".into(), "string".into());
                    p.insert(
                        "enum".into(),
                        f.get("options")
                            .cloned()
                            .unwrap_or(Value::Array(Vec::new())),
                    );
                }
                other => {
                    return Err(format!(
                        "field {name} is of type {other}; use text, number, integer, boolean \
                         or choice"
                    ));
                }
            }
            for k in ["title", "description", "default", "minimum", "maximum"] {
                if let Some(v) = f.get(k) {
                    p.insert(k.into(), v.clone());
                }
            }
            if f.get("required").and_then(Value::as_bool) == Some(true) {
                required.push(Value::String(name.to_string()));
            }
            order.push(name.to_string());
            props.insert(name.to_string(), Value::Object(p));
        }
        let schema = serde_json::json!({
            "type": "object", "properties": props, "required": required
        });
        Ok(Self::from_schema(&schema)?.ordered(&order))
    }

    /// Put the fields in `order` (the schema's own, as written: Ryter's
    /// JSON maps keep keys sorted). A field `order` doesn't name goes last.
    pub fn ordered(mut self, order: &[String]) -> Self {
        self.fields.sort_by_key(|f| {
            order
                .iter()
                .position(|k| *k == f.name)
                .unwrap_or(usize::MAX)
        });
        self
    }

    /// Check what was filled in and give the answer to send: each value
    /// in its field's type, a field left empty left out. Refused, field by
    /// field, with why: `(field title, what is wrong)`.
    pub fn check(
        &self,
        values: &Map<String, Value>,
    ) -> Result<Map<String, Value>, Vec<(String, String)>> {
        let mut out = Map::new();
        let mut wrong = Vec::new();
        for f in &self.fields {
            let v = values.get(&f.name).filter(|v| !is_empty(v));
            let Some(v) = v else {
                if f.required {
                    wrong.push((f.title.clone(), "needs an answer".to_string()));
                }
                continue;
            };
            match f.kind.value(v) {
                Ok(v) => {
                    out.insert(f.name.clone(), v);
                }
                Err(why) => wrong.push((f.title.clone(), why)),
            }
        }
        if wrong.is_empty() {
            Ok(out)
        } else {
            Err(wrong)
        }
    }

    /// The form as words, for a screen or a log that shows no fields:
    /// `- Colour (choice: red, green)`.
    pub fn outline(&self) -> String {
        self.fields
            .iter()
            .map(|f| {
                let what = match &f.kind {
                    FieldKind::Text { .. } => "text".to_string(),
                    FieldKind::Number { integer: true, .. } => "whole number".to_string(),
                    FieldKind::Number { .. } => "number".to_string(),
                    FieldKind::Boolean { .. } => "yes or no".to_string(),
                    FieldKind::Choice { labels, .. } => format!("choice: {}", labels.join(", ")),
                };
                let need = if f.required { ", needed" } else { "" };
                format!("- {} ({what}{need})", f.title)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The keys of the object at `path` in the JSON text `raw`, in the order
/// they are written there; empty when `raw` has no object there. A parsed
/// [`Value`] keeps its keys sorted, and a form's fields read in the order
/// the server wrote them.
pub fn keys_in_order(raw: &str, path: &[&str]) -> Vec<String> {
    use serde::de::DeserializeSeed;
    let mut de = serde_json::Deserializer::from_str(raw);
    Descend { path }
        .deserialize(&mut de)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Walks down `path` through a JSON text, keeping the last object's keys.
struct Descend<'a> {
    path: &'a [&'a str],
}

impl<'de> serde::de::DeserializeSeed<'de> for Descend<'_> {
    type Value = Option<Vec<String>>;

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Descend<'_> {
    type Value = Option<Vec<String>>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut keys = Vec::new();
        let mut found = None;
        while let Some(key) = map.next_key::<String>()? {
            match self.path.first() {
                None => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                    keys.push(key);
                }
                Some(first) if *first == key => {
                    found = map.next_value_seed(Descend {
                        path: &self.path[1..],
                    })?;
                }
                Some(_) => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
        }
        Ok(if self.path.is_empty() {
            Some(keys)
        } else {
            found
        })
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
}

fn is_empty(v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
}

fn field(name: &str, p: &Value, required: bool) -> Result<Field, String> {
    let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let title = text("title")
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| name.to_string());
    let description = text("description").filter(|d| !d.trim().is_empty());
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("string");
    let kind = if let Some(options) = p.get("enum").and_then(Value::as_array) {
        let options: Vec<String> = options
            .iter()
            .map(|o| match o {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect();
        if options.is_empty() {
            return Err(format!("the field {name} offers no choices"));
        }
        if options.len() > MAX_CHOICES {
            return Err(format!(
                "the field {name} offers {} choices; Ryter shows up to {MAX_CHOICES}",
                options.len()
            ));
        }
        let names: Vec<String> = p
            .get("enumNames")
            .and_then(Value::as_array)
            .map(|n| {
                n.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let labels = if names.len() == options.len() {
            names
        } else {
            options.clone()
        };
        let default = text("default").filter(|d| options.contains(d));
        FieldKind::Choice {
            options,
            labels,
            default,
        }
    } else {
        match ty {
            "string" => FieldKind::Text {
                default: text("default"),
                min_length: p.get("minLength").and_then(Value::as_u64),
                max_length: p.get("maxLength").and_then(Value::as_u64),
                format: text("format"),
            },
            "number" | "integer" => FieldKind::Number {
                integer: ty == "integer",
                default: p.get("default").and_then(Value::as_f64),
                minimum: p.get("minimum").and_then(Value::as_f64),
                maximum: p.get("maximum").and_then(Value::as_f64),
            },
            "boolean" => FieldKind::Boolean {
                default: p.get("default").and_then(Value::as_bool),
            },
            other => {
                return Err(format!(
                    "the field {name} is of type {other}; a form takes text, numbers, yes or \
                     no, and choices"
                ));
            }
        }
    };
    Ok(Field {
        name: name.to_string(),
        title,
        description,
        required,
        kind,
    })
}

impl FieldKind {
    /// `v` as this field's value, or why it can't be. Text typed for a
    /// number or a yes/no is read: the screens send what was typed.
    pub fn value(&self, v: &Value) -> Result<Value, String> {
        match self {
            Self::Text {
                min_length,
                max_length,
                ..
            } => {
                let s = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let n = s.chars().count() as u64;
                if let Some(min) = min_length.filter(|m| n < *m) {
                    return Err(format!("needs at least {min} characters"));
                }
                if let Some(max) = max_length.filter(|m| n > *m) {
                    return Err(format!("takes at most {max} characters"));
                }
                Ok(Value::String(s))
            }
            Self::Number {
                integer,
                minimum,
                maximum,
                ..
            } => {
                let n = match v {
                    Value::Number(n) => n.as_f64(),
                    Value::String(s) => s.trim().parse::<f64>().ok(),
                    _ => None,
                }
                .filter(|n| n.is_finite())
                .ok_or_else(|| "needs a number".to_string())?;
                if *integer && n.fract() != 0.0 {
                    return Err("needs a whole number".into());
                }
                // A whole number is sent as one: read exactly, and refused
                // past i64 rather than clamped to its end.
                let whole = if *integer {
                    let exact = match v {
                        Value::Number(n) => n.as_i64(),
                        Value::String(s) => s.trim().parse::<i64>().ok(),
                        _ => None,
                    };
                    let in_range =
                        (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&n);
                    #[allow(clippy::cast_possible_truncation)]
                    let w = exact.or_else(|| in_range.then_some(n as i64));
                    Some(w.ok_or_else(|| "is out of range".to_string())?)
                } else {
                    None
                };
                if let Some(min) = minimum.filter(|m| n < *m) {
                    return Err(format!("is at least {}", show(min)));
                }
                if let Some(max) = maximum.filter(|m| n > *m) {
                    return Err(format!("is at most {}", show(max)));
                }
                if let Some(w) = whole {
                    return Ok(Value::from(w));
                }
                Ok(serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number))
            }
            Self::Boolean { .. } => match v {
                Value::Bool(b) => Ok(Value::Bool(*b)),
                Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                    "true" | "yes" | "y" => Ok(Value::Bool(true)),
                    "false" | "no" | "n" => Ok(Value::Bool(false)),
                    _ => Err("needs yes or no".into()),
                },
                _ => Err("needs yes or no".into()),
            },
            Self::Choice {
                options, labels, ..
            } => {
                let s = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                if options.contains(&s) {
                    return Ok(Value::String(s));
                }
                // A label sent for its value.
                match labels.iter().position(|l| *l == s) {
                    Some(i) => Ok(Value::String(options[i].clone())),
                    None => Err(format!("is one of: {}", labels.join(", "))),
                }
            }
        }
    }
}

/// `3`, `2.5`: a bound as a person writes it.
fn show(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "colour": {"type": "string", "title": "Colour", "enum": ["red", "green"], "enumNames": ["Red", "Green"], "default": "green"},
                "count": {"type": "integer", "minimum": 1, "maximum": 5, "description": "how many"},
                "ratio": {"type": "number"},
                "sure": {"type": "boolean", "default": true},
                "note": {"type": "string", "maxLength": 4}
            },
            "required": ["colour", "count"]
        })
    }

    const RAW: &str = r#"{"params":{"message":"m","requestedSchema":{"type":"object","properties":{"colour":{"type":"string","enum":["red","green"],"enumNames":["Red","Green"],"default":"green","title":"Colour"},"count":{"type":"integer","minimum":1,"maximum":5,"description":"how many"},"ratio":{"type":"number"},"sure":{"type":"boolean","default":true},"note":{"type":"string","maxLength":4}},"required":["colour","count"]}}}"#;

    #[test]
    fn a_flat_schema_reads_as_fields_in_its_order() {
        let order = keys_in_order(RAW, &["params", "requestedSchema", "properties"]);
        assert_eq!(order, ["colour", "count", "ratio", "sure", "note"]);
        assert!(keys_in_order(RAW, &["params", "nothing"]).is_empty());
        assert!(keys_in_order("not json", &[]).is_empty());
        let form = Form::from_schema(&schema()).unwrap().ordered(&order);
        let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["colour", "count", "ratio", "sure", "note"]);
        let colour = &form.fields[0];
        assert_eq!(colour.title, "Colour");
        assert!(colour.required);
        assert_eq!(
            colour.kind,
            FieldKind::Choice {
                options: vec!["red".into(), "green".into()],
                labels: vec!["Red".into(), "Green".into()],
                default: Some("green".into()),
            }
        );
        assert_eq!(form.fields[1].description.as_deref(), Some("how many"));
        assert!(matches!(
            form.fields[3].kind,
            FieldKind::Boolean {
                default: Some(true)
            }
        ));
        assert_eq!(
            form.outline(),
            "- Colour (choice: Red, Green, needed)\n- count (whole number, needed)\n- ratio \
             (number)\n- sure (yes or no)\n- note (text)"
        );
    }

    #[test]
    fn what_was_typed_is_checked_and_typed() {
        let order = keys_in_order(RAW, &["params", "requestedSchema", "properties"]);
        let form = Form::from_schema(&schema()).unwrap().ordered(&order);
        let typed =
            json!({"colour": "Red", "count": "3", "ratio": "2.5", "sure": "no", "note": ""});
        let out = form.check(typed.as_object().unwrap()).unwrap();
        assert_eq!(
            Value::Object(out),
            json!({"colour": "red", "count": 3, "ratio": 2.5, "sure": false})
        );
        let bad = json!({"count": 9, "note": "toolong", "ratio": "x"});
        let wrong = form.check(bad.as_object().unwrap()).unwrap_err();
        assert_eq!(
            wrong,
            vec![
                ("Colour".to_string(), "needs an answer".to_string()),
                ("count".to_string(), "is at most 5".to_string()),
                ("ratio".to_string(), "needs a number".to_string()),
                ("note".to_string(), "takes at most 4 characters".to_string()),
            ]
        );
        assert_eq!(
            form.check(json!({"colour": "blue", "count": 2.5}).as_object().unwrap())
                .unwrap_err(),
            vec![
                ("Colour".to_string(), "is one of: Red, Green".to_string()),
                ("count".to_string(), "needs a whole number".to_string()),
            ]
        );
    }

    /// A whole number past i64 is refused, not clamped to its end; one at
    /// the end is read exactly.
    #[test]
    fn a_whole_number_out_of_range_is_refused() {
        let form = Form::from_schema(&json!({
            "type": "object",
            "properties": {"n": {"type": "integer"}}
        }))
        .unwrap();
        let check = |v: Value| form.check(json!({ "n": v }).as_object().unwrap());
        for big in [
            json!(1e30),
            json!("1e30"),
            json!(-1e19),
            json!(u64::MAX),
            json!("99999999999999999999"),
        ] {
            assert_eq!(
                check(big.clone()).unwrap_err(),
                vec![("n".to_string(), "is out of range".to_string())],
                "{big}"
            );
        }
        let at_end = check(json!(i64::MAX.to_string())).unwrap();
        assert_eq!(at_end["n"], json!(i64::MAX));
        assert_eq!(check(json!(i64::MIN)).unwrap()["n"], json!(i64::MIN));
    }

    #[test]
    fn a_nested_schema_is_refused() {
        let err =
            Form::from_schema(&json!({"type": "object", "properties": {"a": {"type": "object"}}}))
                .unwrap_err();
        assert!(err.contains("of type object"), "{err}");
        assert!(Form::from_schema(&json!({"type": "array"})).is_err());
        assert!(Form::from_schema(&json!({"type": "object", "properties": {}})).is_err());
    }

    #[test]
    fn the_models_fields_keep_their_order() {
        let form = Form::from_fields(&json!([
            {"name": "size", "type": "choice", "options": ["s", "m"], "required": true},
            {"name": "count", "type": "integer", "minimum": 1},
            {"name": "gift", "type": "boolean"},
            {"name": "about", "title": "About you"}
        ]))
        .unwrap();
        let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["size", "count", "gift", "about"]);
        assert!(form.fields[0].required);
        assert_eq!(form.fields[3].title, "About you");
        assert!(Form::from_fields(&json!([{"name": "x", "type": "list"}])).is_err());
    }

    #[test]
    fn a_reply_reads_as_mcp_wants_it() {
        let mut m = Map::new();
        m.insert("a".into(), json!(1));
        assert_eq!(
            FormReply::Accept(m).to_mcp(),
            json!({"action": "accept", "content": {"a": 1}})
        );
        assert_eq!(FormReply::Decline.to_mcp(), json!({"action": "decline"}));
        assert_eq!(FormReply::Cancel.to_mcp(), json!({"action": "cancel"}));
    }
}
