//! The part of JSON Schema `ryter -p --output-schema` reads: enough to hold
//! a script's answer to a shape, with no crate from outside the tree.
//!
//! Read: `type` (one or a list), `properties`, `required`,
//! `additionalProperties` (true, false or a schema), `items`, `minItems`,
//! `maxItems`, `uniqueItems`, `enum`, `const`, `minimum`, `maximum`,
//! `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`, `minLength`,
//! `maxLength`, `pattern`, `minProperties`, `maxProperties`, `anyOf`,
//! `oneOf`, `allOf` and `not`. Notes that check nothing (`title`,
//! `description`, `$schema`, `$id`, `$comment`, `default`, `examples`,
//! `format`, `deprecated`, `readOnly`, `writeOnly`) are allowed and passed
//! over. Any other keyword (`$ref`, `if`, `patternProperties`, …) is
//! refused when the schema is read, so an answer is never passed by a rule
//! Ryter did not check.

use serde_json::{Map, Value};

/// A schema that has been read, every keyword in it one Ryter checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Schema(Value);

/// Keywords that hold a schema.
const SUB: &[&str] = &["items", "not"];
/// Keywords that hold a list of schemas.
const SUBS: &[&str] = &["anyOf", "oneOf", "allOf"];
/// Keywords checked here, besides the two lists above and `properties`,
/// `additionalProperties`.
const CHECKED: &[&str] = &[
    "type",
    "required",
    "minItems",
    "maxItems",
    "uniqueItems",
    "enum",
    "const",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "minProperties",
    "maxProperties",
];
/// Notes that check nothing.
const NOTES: &[&str] = &[
    "title",
    "description",
    "$schema",
    "$id",
    "$comment",
    "default",
    "examples",
    "format",
    "deprecated",
    "readOnly",
    "writeOnly",
];
const TYPES: &[&str] = &[
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// The most problems one check names: enough for the model to fix them,
/// short enough to read.
const MAX_PROBLEMS: usize = 8;

impl Schema {
    /// Read a schema from its text. What isn't a schema, or uses a keyword
    /// Ryter doesn't check, is refused with the reason.
    pub fn parse(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        Self::from_value(v)
    }

    /// [`Self::parse`] of a value already read.
    pub fn from_value(v: Value) -> Result<Self, String> {
        vet(&v, "")?;
        Ok(Self(v))
    }

    /// The schema as it was given.
    pub fn value(&self) -> &Value {
        &self.0
    }

    /// Whether `v` matches, or what is wrong with it, each problem with
    /// where it is (`/items/0/name`).
    pub fn check(&self, v: &Value) -> Result<(), String> {
        let mut problems = Vec::new();
        check(&self.0, v, "", &mut problems);
        if problems.is_empty() {
            return Ok(());
        }
        let more = problems.len().saturating_sub(MAX_PROBLEMS);
        problems.truncate(MAX_PROBLEMS);
        let mut said = problems.join("; ");
        if more > 0 {
            said.push_str(&format!("; and {more} more"));
        }
        Err(said)
    }
}

/// The JSON in a model's final answer: the whole reply, or the one fenced
/// block it is wrapped in (```json … ```).
pub fn answer_json(text: &str) -> Result<Value, String> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Ok(v);
    }
    if let Some(inner) = fenced(t) {
        if let Ok(v) = serde_json::from_str::<Value>(inner.trim()) {
            return Ok(v);
        }
    }
    match serde_json::from_str::<Value>(t) {
        Ok(v) => Ok(v),
        Err(e) if t.is_empty() => Err(format!("the answer is empty ({e})")),
        Err(e) => Err(format!("the answer is not JSON: {e}")),
    }
}

/// The body of a reply that is one fenced block and nothing else.
fn fenced(t: &str) -> Option<&str> {
    let ticks = t.chars().take_while(|c| *c == '`').count();
    if ticks < 3 {
        return None;
    }
    let fence = &t[..ticks];
    let rest = &t[ticks..];
    let (_lang, body) = rest.split_once('\n')?;
    let body = body.trim_end();
    body.strip_suffix(fence)
}

fn vet(v: &Value, at: &str) -> Result<(), String> {
    let here = if at.is_empty() { "the schema" } else { at };
    let obj = match v {
        // `true` takes anything, `false` nothing.
        Value::Bool(_) => return Ok(()),
        Value::Object(o) => o,
        _ => return Err(format!("{here} is not a schema (an object or true/false)")),
    };
    for (k, sub) in obj {
        let path = format!("{at}/{k}");
        match k.as_str() {
            k if NOTES.contains(&k) => {}
            "properties" => {
                let Some(props) = sub.as_object() else {
                    return Err(format!("{path} must be an object"));
                };
                for (name, s) in props {
                    vet(s, &format!("{path}/{name}"))?;
                }
            }
            "additionalProperties" => vet(sub, &path)?,
            k if SUB.contains(&k) => vet(sub, &path)?,
            k if SUBS.contains(&k) => {
                let Some(list) = sub.as_array().filter(|l| !l.is_empty()) else {
                    return Err(format!("{path} must be a list of schemas"));
                };
                for (i, s) in list.iter().enumerate() {
                    vet(s, &format!("{path}/{i}"))?;
                }
            }
            "type" => {
                let names: Vec<&Value> = match sub {
                    Value::Array(a) => a.iter().collect(),
                    one => vec![one],
                };
                for n in names {
                    if !n.as_str().is_some_and(|n| TYPES.contains(&n)) {
                        return Err(format!("{path}: {n} is not a JSON type"));
                    }
                }
            }
            "required" => {
                if !sub
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string))
                {
                    return Err(format!("{path} must be a list of names"));
                }
            }
            "enum" => {
                if !sub.is_array() {
                    return Err(format!("{path} must be a list"));
                }
            }
            "pattern" => {
                let Some(p) = sub.as_str() else {
                    return Err(format!("{path} must be a string"));
                };
                regex::Regex::new(p).map_err(|e| format!("{path}: {e}"))?;
            }
            "uniqueItems" => {
                if !sub.is_boolean() {
                    return Err(format!("{path} must be true or false"));
                }
            }
            "minItems" | "maxItems" | "minLength" | "maxLength" | "minProperties"
            | "maxProperties" => {
                if !sub.is_u64() {
                    return Err(format!("{path} must be a whole number"));
                }
            }
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "multipleOf" => {
                if !sub.is_number() {
                    return Err(format!("{path} must be a number"));
                }
            }
            "const" => {}
            other => {
                debug_assert!(!CHECKED.contains(&other));
                return Err(format!(
                    "{path}: Ryter doesn't check `{other}`, so it can't hold an answer to it. \
                     It reads type, properties, required, additionalProperties, items, enum, \
                     const, the number, length and count bounds, pattern, anyOf, oneOf, \
                     allOf and not"
                ));
            }
        }
    }
    Ok(())
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "integer" => {
            v.as_i64().is_some() || v.as_u64().is_some() || {
                v.as_f64().is_some_and(|f| f.fract() == 0.0)
            }
        }
        "number" => v.is_number(),
        other => type_of(v) == other,
    }
}

fn place(at: &str) -> &str {
    if at.is_empty() { "the answer" } else { at }
}

fn check(schema: &Value, v: &Value, at: &str, out: &mut Vec<String>) {
    let obj: &Map<String, Value> = match schema {
        Value::Bool(true) => return,
        Value::Bool(false) => {
            out.push(format!("{}: nothing is allowed here", place(at)));
            return;
        }
        Value::Object(o) => o,
        _ => return,
    };
    if let Some(t) = obj.get("type") {
        let names: Vec<&str> = match t {
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            one => one.as_str().into_iter().collect(),
        };
        if !names.iter().any(|n| is_type(v, n)) {
            out.push(format!(
                "{}: expected {}, got {}",
                place(at),
                names.join(" or "),
                type_of(v)
            ));
            // Its other rules are about a value of the right type.
            return;
        }
    }
    if let Some(list) = obj.get("enum").and_then(Value::as_array) {
        if !list.iter().any(|e| same(e, v)) {
            out.push(format!(
                "{}: {} is not one of {}",
                place(at),
                short(v),
                short(&Value::Array(list.clone()))
            ));
        }
    }
    if let Some(c) = obj.get("const") {
        if !same(c, v) {
            out.push(format!("{}: must be {}", place(at), short(c)));
        }
    }
    match v {
        Value::Object(o) => object(obj, o, at, out),
        Value::Array(a) => array(obj, a, at, out),
        Value::String(s) => string(obj, s, at, out),
        Value::Number(_) => number(obj, v, at, out),
        _ => {}
    }
    if let Some(all) = obj.get("allOf").and_then(Value::as_array) {
        for s in all {
            check(s, v, at, out);
        }
    }
    if let Some(any) = obj.get("anyOf").and_then(Value::as_array) {
        if !any.iter().any(|s| passes(s, v, at)) {
            out.push(format!(
                "{}: matches none of anyOf's {} choices",
                place(at),
                any.len()
            ));
        }
    }
    if let Some(one) = obj.get("oneOf").and_then(Value::as_array) {
        let n = one.iter().filter(|s| passes(s, v, at)).count();
        if n != 1 {
            out.push(format!(
                "{}: matches {n} of oneOf's {} choices; exactly one must",
                place(at),
                one.len()
            ));
        }
    }
    if let Some(not) = obj.get("not") {
        if passes(not, v, at) {
            out.push(format!("{}: matches what `not` rules out", place(at)));
        }
    }
}

fn passes(schema: &Value, v: &Value, at: &str) -> bool {
    let mut p = Vec::new();
    check(schema, v, at, &mut p);
    p.is_empty()
}

fn object(s: &Map<String, Value>, o: &Map<String, Value>, at: &str, out: &mut Vec<String>) {
    if let Some(req) = s.get("required").and_then(Value::as_array) {
        for name in req.iter().filter_map(Value::as_str) {
            if !o.contains_key(name) {
                out.push(format!("{}: `{name}` is missing", place(at)));
            }
        }
    }
    let props = s.get("properties").and_then(Value::as_object);
    for (k, val) in o {
        let path = format!("{at}/{k}");
        match props.and_then(|p| p.get(k)) {
            Some(sub) => check(sub, val, &path, out),
            None => match s.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    out.push(format!("{}: `{k}` is not allowed", place(at)));
                }
                Some(extra) => check(extra, val, &path, out),
                None => {}
            },
        }
    }
    count(
        s,
        "minProperties",
        "maxProperties",
        o.len(),
        "properties",
        at,
        out,
    );
}

fn array(s: &Map<String, Value>, a: &[Value], at: &str, out: &mut Vec<String>) {
    if let Some(items) = s.get("items") {
        for (i, val) in a.iter().enumerate() {
            check(items, val, &format!("{at}/{i}"), out);
        }
    }
    count(s, "minItems", "maxItems", a.len(), "items", at, out);
    if s.get("uniqueItems") == Some(&Value::Bool(true)) {
        for (i, x) in a.iter().enumerate() {
            if a[..i].iter().any(|y| same(x, y)) {
                out.push(format!("{}: item {i} is a repeat", place(at)));
                break;
            }
        }
    }
}

fn string(s: &Map<String, Value>, text: &str, at: &str, out: &mut Vec<String>) {
    count(
        s,
        "minLength",
        "maxLength",
        text.chars().count(),
        "characters",
        at,
        out,
    );
    if let Some(p) = s.get("pattern").and_then(Value::as_str) {
        if let Ok(re) = regex::Regex::new(p) {
            if !re.is_match(text) {
                out.push(format!("{}: does not match /{p}/", place(at)));
            }
        }
    }
}

fn number(s: &Map<String, Value>, v: &Value, at: &str, out: &mut Vec<String>) {
    let Some(n) = v.as_f64() else { return };
    let bound = |k: &str| s.get(k).and_then(Value::as_f64);
    if let Some(m) = bound("minimum").filter(|m| n < *m) {
        out.push(format!("{}: {n} is below the minimum {m}", place(at)));
    }
    if let Some(m) = bound("maximum").filter(|m| n > *m) {
        out.push(format!("{}: {n} is above the maximum {m}", place(at)));
    }
    if let Some(m) = bound("exclusiveMinimum").filter(|m| n <= *m) {
        out.push(format!("{}: {n} must be above {m}", place(at)));
    }
    if let Some(m) = bound("exclusiveMaximum").filter(|m| n >= *m) {
        out.push(format!("{}: {n} must be below {m}", place(at)));
    }
    if let Some(m) = bound("multipleOf").filter(|m| *m > 0.0) {
        let q = n / m;
        if (q - q.round()).abs() > 1e-9 {
            out.push(format!("{}: {n} is not a multiple of {m}", place(at)));
        }
    }
}

fn count(
    s: &Map<String, Value>,
    min: &str,
    max: &str,
    n: usize,
    what: &str,
    at: &str,
    out: &mut Vec<String>,
) {
    let n = n as u64;
    if let Some(m) = s.get(min).and_then(Value::as_u64).filter(|m| n < *m) {
        out.push(format!("{}: {n} {what}, at least {m} needed", place(at)));
    }
    if let Some(m) = s.get(max).and_then(Value::as_u64).filter(|m| n > *m) {
        out.push(format!("{}: {n} {what}, at most {m} allowed", place(at)));
    }
}

/// JSON equality, with `1` and `1.0` the same number.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, p)| y.get(k).is_some_and(|q| same(p, q)))
        }
        _ => a == b,
    }
}

/// A value as it is quoted in a problem: short.
fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() <= 60 {
        s
    } else {
        format!("{}…", s.chars().take(60).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema(v: Value) -> Schema {
        Schema::from_value(v).unwrap()
    }

    #[test]
    fn an_answer_of_the_right_shape_passes() {
        let s = schema(json!({
            "type": "object",
            "required": ["verdict", "files"],
            "additionalProperties": false,
            "properties": {
                "verdict": {"type": "string", "enum": ["ok", "bad"]},
                "files": {"type": "array", "items": {"type": "string", "minLength": 1}, "maxItems": 3},
                "score": {"type": "integer", "minimum": 0, "maximum": 10},
                "note": {"type": ["string", "null"], "pattern": "^[a-z ]*$"}
            }
        }));
        assert_eq!(
            s.check(&json!({"verdict": "ok", "files": ["a.rs"], "score": 3, "note": null})),
            Ok(())
        );
        let e = s
            .check(&json!({"verdict": "meh", "files": ["", "b", "c", "d"], "score": 11, "x": 1}))
            .unwrap_err();
        for want in [
            "/verdict: \"meh\" is not one of",
            "/files/0: 0 characters, at least 1",
            "/files: 4 items, at most 3",
            "/score: 11 is above the maximum 10",
            "the answer: `x` is not allowed",
        ] {
            assert!(e.contains(want), "{want} in {e}");
        }
        let e = s.check(&json!({"verdict": "ok"})).unwrap_err();
        assert!(e.contains("`files` is missing"), "{e}");
        let e = s.check(&json!([1])).unwrap_err();
        assert_eq!(e, "the answer: expected object, got array");
    }

    #[test]
    fn combinators_and_numbers() {
        let s = schema(json!({"oneOf": [{"type": "integer"}, {"type": "string"}]}));
        assert!(s.check(&json!(2)).is_ok());
        assert!(s.check(&json!(2.0)).is_ok(), "2.0 is an integer");
        assert!(s.check(&json!(2.5)).is_err());
        let s = schema(json!({"anyOf": [{"const": 1}, {"const": "one"}], "not": {"const": "one"}}));
        assert!(s.check(&json!(1.0)).is_ok());
        assert!(s.check(&json!("one")).unwrap_err().contains("`not`"));
        let s = schema(json!({"type": "array", "uniqueItems": true}));
        assert!(s.check(&json!([1, 2, 1])).unwrap_err().contains("repeat"));
    }

    #[test]
    fn a_keyword_ryter_does_not_check_is_refused_when_read() {
        for bad in [
            json!({"$ref": "#/$defs/x"}),
            json!({"properties": {"a": {"if": {}}}}),
            json!({"type": "thing"}),
            json!({"pattern": "("}),
            json!(3),
        ] {
            assert!(Schema::from_value(bad.clone()).is_err(), "{bad}");
        }
        assert!(Schema::parse("{\"title\": \"t\", \"format\": \"date\"}").is_ok());
        assert!(
            Schema::parse("not json")
                .unwrap_err()
                .starts_with("not JSON")
        );
    }

    #[test]
    fn the_answer_may_come_fenced() {
        assert_eq!(answer_json(" {\"a\":1} \n").unwrap(), json!({"a": 1}));
        assert_eq!(
            answer_json("```json\n{\"a\":1}\n```").unwrap(),
            json!({"a": 1})
        );
        assert_eq!(answer_json("```\n[1]\n```").unwrap(), json!([1]));
        assert!(answer_json("Here it is: {\"a\":1}").is_err());
        assert!(answer_json("").unwrap_err().contains("empty"));
    }
}
