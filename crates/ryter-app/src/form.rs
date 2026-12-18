//! The question card's form, as both screens edit it (0.79.0): an MCP
//! server's elicitation, or the model's `ask_user` with fields. The fields
//! are [`ryter_core::form::Form`]'s (text, number, yes/no, choice); this is
//! what a screen keeps while the user fills them in, the words it shows,
//! and the reply it sends. The TUI drives a [`FormState`] key by key; the
//! window draws [`FormState::card`] and sends its values back through
//! [`reply_from_values`]. Both check the same way.

use serde_json::{Map, Value, json};

pub use ryter_core::form::{Field, FieldKind, Form, FormReply};

/// The button that sends the form.
pub const SEND: &str = "Send";
/// The button that says no to giving it.
pub const DECLINE: &str = "Decline";
/// The button that closes it without an answer.
pub const CANCEL: &str = "Cancel";

/// One field's value while it is filled in.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    /// Text, or a number as typed.
    Typed(String),
    /// Yes, no, or not answered.
    Flag(Option<bool>),
    /// The index of the option chosen, if any.
    Chosen(Option<usize>),
}

/// A form being filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct FormState {
    /// Who asks (`github asks`); `None` is the model.
    pub title: Option<String>,
    /// What it asks.
    pub message: String,
    /// The fields.
    pub form: Form,
    values: Vec<FieldValue>,
    /// The field the cursor is on.
    pub focus: usize,
    /// What was wrong at the last send: `(field title, why)`.
    pub errors: Vec<(String, String)>,
}

impl FormState {
    /// A form with each field at its default.
    pub fn new(title: Option<String>, message: String, form: Form) -> Self {
        let values = form.fields.iter().map(initial).collect();
        Self {
            title,
            message,
            form,
            values,
            focus: 0,
            errors: Vec::new(),
        }
    }

    /// The card's title: who asks, or `question` for the model.
    pub fn heading(&self) -> String {
        self.title.clone().unwrap_or_else(|| "question".into())
    }

    /// How many fields.
    pub fn len(&self) -> usize {
        self.form.fields.len()
    }

    /// No fields.
    pub fn is_empty(&self) -> bool {
        self.form.fields.is_empty()
    }

    /// Field `i`.
    pub fn field(&self, i: usize) -> Option<&Field> {
        self.form.fields.get(i)
    }

    /// Field `i`'s value.
    pub fn value(&self, i: usize) -> Option<&FieldValue> {
        self.values.get(i)
    }

    /// Move the cursor by `step` fields, wrapping.
    pub fn step(&mut self, step: isize) {
        let n = self.len();
        if n == 0 {
            return;
        }
        let at = self.focus as isize + step;
        self.focus = at.rem_euclid(n as isize) as usize;
    }

    /// Type `c` into the focused field, when it takes typing. A yes/no
    /// field takes `y` and `n`.
    pub fn type_char(&mut self, c: char) {
        match self.values.get_mut(self.focus) {
            Some(FieldValue::Typed(s)) => s.push(c),
            Some(FieldValue::Flag(f)) => match c.to_ascii_lowercase() {
                'y' => *f = Some(true),
                'n' => *f = Some(false),
                _ => {}
            },
            _ => {}
        }
    }

    /// Delete the focused field's last character, or clear a choice.
    pub fn backspace(&mut self) {
        match self.values.get_mut(self.focus) {
            Some(FieldValue::Typed(s)) => {
                s.pop();
            }
            Some(FieldValue::Flag(f)) => *f = None,
            Some(FieldValue::Chosen(c)) => *c = None,
            None => {}
        }
    }

    /// Set field `i`'s text (the window's input, a paste).
    pub fn set_text(&mut self, i: usize, text: &str) {
        if let Some(FieldValue::Typed(s)) = self.values.get_mut(i) {
            *s = text.to_string();
        }
    }

    /// Flip a yes/no field, or move a choice by `step` options (wrapping).
    /// Space and the arrow keys in the TUI.
    pub fn cycle(&mut self, step: isize) {
        let Some(field) = self.form.fields.get(self.focus) else {
            return;
        };
        let options = match &field.kind {
            FieldKind::Choice { options, .. } => options.len(),
            _ => 0,
        };
        match self.values.get_mut(self.focus) {
            Some(FieldValue::Flag(f)) => *f = Some(!f.unwrap_or(false)),
            Some(FieldValue::Chosen(c)) if options > 0 => {
                let at = match *c {
                    None if step < 0 => options as isize - 1,
                    None => 0,
                    Some(i) => (i as isize + step).rem_euclid(options as isize),
                };
                *c = Some(at as usize);
            }
            _ => {}
        }
    }

    /// Choose option `i` of the focused choice.
    pub fn choose(&mut self, i: usize) {
        let ok = matches!(
            self.form.fields.get(self.focus).map(|f| &f.kind),
            Some(FieldKind::Choice { options, .. }) if i < options.len()
        );
        if let (true, Some(FieldValue::Chosen(c))) = (ok, self.values.get_mut(self.focus)) {
            *c = Some(i);
        }
    }

    /// Field `i`'s value as the card shows it: what was typed, `yes`/`no`,
    /// the option's label; empty when unanswered.
    pub fn shown(&self, i: usize) -> String {
        match (self.form.fields.get(i).map(|f| &f.kind), self.values.get(i)) {
            (_, Some(FieldValue::Typed(s))) => s.clone(),
            (_, Some(FieldValue::Flag(Some(true)))) => "yes".into(),
            (_, Some(FieldValue::Flag(Some(false)))) => "no".into(),
            (Some(FieldKind::Choice { labels, .. }), Some(FieldValue::Chosen(Some(c)))) => {
                labels.get(*c).cloned().unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    /// The values as the answer carries them, before checking.
    pub fn values(&self) -> Map<String, Value> {
        let mut out = Map::new();
        for (f, v) in self.form.fields.iter().zip(&self.values) {
            let v = match (v, &f.kind) {
                (FieldValue::Typed(s), _) if s.trim().is_empty() => continue,
                (FieldValue::Typed(s), _) => Value::String(s.clone()),
                (FieldValue::Flag(Some(b)), _) => Value::Bool(*b),
                (FieldValue::Chosen(Some(i)), FieldKind::Choice { options, .. }) => {
                    match options.get(*i) {
                        Some(o) => Value::String(o.clone()),
                        None => continue,
                    }
                }
                _ => continue,
            };
            out.insert(f.name.clone(), v);
        }
        out
    }

    /// Send: the reply when every field checks, else `None` with
    /// [`Self::errors`] set and the cursor on the first field that is wrong.
    pub fn submit(&mut self) -> Option<FormReply> {
        match self.form.check(&self.values()) {
            Ok(values) => {
                self.errors.clear();
                Some(FormReply::Accept(values))
            }
            Err(wrong) => {
                if let Some(i) = wrong
                    .first()
                    .and_then(|(t, _)| self.form.fields.iter().position(|f| f.title == *t))
                {
                    self.focus = i;
                }
                self.errors = wrong;
                None
            }
        }
    }

    /// What was wrong at the last send, in a line: `Colour needs an
    /// answer · count is at most 5`. Empty when nothing was.
    pub fn errors_line(&self) -> String {
        errors_line(&self.errors)
    }

    /// The card as the window draws it: its title, message, buttons, and
    /// each field with its kind, words, choices and starting value.
    pub fn card(&self) -> Value {
        let fields: Vec<Value> = self
            .form
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let (options, labels) = match &f.kind {
                    FieldKind::Choice {
                        options, labels, ..
                    } => (options.clone(), labels.clone()),
                    _ => (Vec::new(), Vec::new()),
                };
                let value = match self.values.get(i) {
                    Some(FieldValue::Typed(s)) => json!(s),
                    Some(FieldValue::Flag(b)) => json!(b),
                    Some(FieldValue::Chosen(Some(c))) => json!(options.get(*c)),
                    _ => Value::Null,
                };
                json!({
                    "name": f.name,
                    "title": f.title,
                    "description": f.description,
                    "required": f.required,
                    "kind": kind_name(&f.kind),
                    "words": kind_words(&f.kind),
                    "options": options,
                    "labels": labels,
                    "value": value,
                })
            })
            .collect();
        json!({
            "kind": "form",
            "title": self.heading(),
            "message": self.message,
            "fields": fields,
            "send": SEND,
            "decline": DECLINE,
            "cancel": CANCEL,
        })
    }
}

/// The reply for the values a screen sent back (the window's form):
/// accepted when they check, else what is wrong.
pub fn reply_from_values(form: &Form, values: &Value) -> Result<FormReply, String> {
    let empty = Map::new();
    let values = values.as_object().unwrap_or(&empty);
    form.check(values)
        .map(FormReply::Accept)
        .map_err(|wrong| errors_line(&wrong))
}

/// `Colour needs an answer · count is at most 5`.
pub fn errors_line(errors: &[(String, String)]) -> String {
    errors
        .iter()
        .map(|(t, why)| format!("{t} {why}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `text`, `number`, `integer`, `boolean`, `choice`: the window's kinds.
pub fn kind_name(kind: &FieldKind) -> &'static str {
    match kind {
        FieldKind::Text { .. } => "text",
        FieldKind::Number { integer: true, .. } => "integer",
        FieldKind::Number { .. } => "number",
        FieldKind::Boolean { .. } => "boolean",
        FieldKind::Choice { .. } => "choice",
    }
}

/// What a field takes, in words both screens show beside it: `a whole
/// number from 1 to 5`, `yes or no`.
pub fn kind_words(kind: &FieldKind) -> String {
    match kind {
        FieldKind::Text { format, .. } => match format.as_deref() {
            Some("email") => "an email address".into(),
            Some("uri") => "an address (URI)".into(),
            Some("date") => "a date (YYYY-MM-DD)".into(),
            Some("date-time") => "a date and time".into(),
            _ => "text".into(),
        },
        FieldKind::Number {
            integer,
            minimum,
            maximum,
            ..
        } => {
            let what = if *integer {
                "a whole number"
            } else {
                "a number"
            };
            match (minimum, maximum) {
                (Some(a), Some(b)) => format!("{what} from {} to {}", num(*a), num(*b)),
                (Some(a), None) => format!("{what}, at least {}", num(*a)),
                (None, Some(b)) => format!("{what}, at most {}", num(*b)),
                (None, None) => what.into(),
            }
        }
        FieldKind::Boolean { .. } => "yes or no".into(),
        FieldKind::Choice { .. } => "one of the choices".into(),
    }
}

fn num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

fn initial(f: &Field) -> FieldValue {
    match &f.kind {
        FieldKind::Text { default, .. } => FieldValue::Typed(default.clone().unwrap_or_default()),
        FieldKind::Number { default, .. } => {
            FieldValue::Typed(default.map(num).unwrap_or_default())
        }
        FieldKind::Boolean { default } => FieldValue::Flag(*default),
        FieldKind::Choice {
            options, default, ..
        } => FieldValue::Chosen(
            default
                .as_ref()
                .and_then(|d| options.iter().position(|o| o == d)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Form {
        Form::from_fields(&json!([
            {"name": "colour", "type": "choice", "options": ["red", "green", "blue"], "required": true},
            {"name": "count", "type": "integer", "minimum": 1, "maximum": 5},
            {"name": "sure", "type": "boolean"},
            {"name": "note", "type": "text", "title": "Note"}
        ]))
        .unwrap()
    }

    /// Filled in key by key, as the TUI does: a choice cycles, a yes/no
    /// flips, a number is typed, and a wrong one is said and focused.
    #[test]
    fn a_form_is_filled_in_and_checked() {
        let mut f = FormState::new(Some("github asks".into()), "Pick".into(), form());
        assert_eq!(f.heading(), "github asks");
        assert_eq!(f.submit(), None);
        assert_eq!(f.errors_line(), "colour needs an answer");
        assert_eq!(f.focus, 0);
        f.cycle(-1);
        assert_eq!(f.shown(0), "blue");
        f.cycle(1);
        assert_eq!(f.shown(0), "red");
        f.step(1);
        for c in "9".chars() {
            f.type_char(c);
        }
        f.step(1);
        f.cycle(1);
        assert_eq!(f.shown(2), "yes");
        f.type_char('n');
        assert_eq!(f.shown(2), "no");
        assert_eq!(f.submit(), None);
        assert_eq!(f.errors_line(), "count is at most 5");
        assert_eq!(f.focus, 1);
        f.backspace();
        f.type_char('3');
        let Some(FormReply::Accept(v)) = f.submit() else {
            panic!("{:?}", f.errors)
        };
        assert_eq!(
            Value::Object(v),
            json!({"colour": "red", "count": 3, "sure": false})
        );
    }

    /// The window's card and the values it sends back.
    #[test]
    fn the_windows_card_and_its_answer() {
        let f = FormState::new(None, "Pick".into(), form());
        let card = f.card();
        assert_eq!(card["kind"], "form");
        assert_eq!(card["title"], "question");
        assert_eq!(card["fields"][0]["kind"], "choice");
        assert_eq!(card["fields"][1]["words"], "a whole number from 1 to 5");
        assert_eq!(card["fields"][2]["words"], "yes or no");
        assert_eq!(
            reply_from_values(
                &f.form,
                &json!({"colour": "green", "count": "2", "sure": true})
            ),
            Ok(FormReply::Accept(
                json!({"colour": "green", "count": 2, "sure": true})
                    .as_object()
                    .unwrap()
                    .clone()
            ))
        );
        assert_eq!(
            reply_from_values(&f.form, &json!({})),
            Err("colour needs an answer".into())
        );
    }
}
