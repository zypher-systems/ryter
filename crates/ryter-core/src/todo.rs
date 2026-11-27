//! The model's own list of a task's steps (#128): sent whole with
//! `todo_write` each time it changes, kept with the session, shown on the
//! rail, and read back to the model after the conversation is compacted.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where a step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Not started.
    #[serde(alias = "todo", alias = "open")]
    Pending,
    /// Being worked on.
    #[serde(alias = "started", alias = "active", alias = "in progress")]
    InProgress,
    /// Finished.
    #[serde(alias = "done", alias = "complete", alias = "finished")]
    Completed,
}

/// One step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Todo {
    /// What the step is, in the model's words.
    pub content: String,
    /// Where it stands.
    pub status: Status,
}

/// The most steps one list holds.
pub const MAX_ITEMS: usize = 30;
/// The longest a step's words may be, in characters.
pub const MAX_CHARS: usize = 200;

/// The list a `todo_write` call sends, or what is wrong with it, for the
/// model. An empty list clears it.
pub fn parse(args: &Value) -> Result<Vec<Todo>, String> {
    let Some(items) = args.get("todos").and_then(Value::as_array) else {
        return Err("todos must be a list of {content, status}".into());
    };
    if items.len() > MAX_ITEMS {
        return Err(format!(
            "{} steps; at most {MAX_ITEMS}. Group the small ones",
            items.len()
        ));
    }
    let mut list = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let at = i + 1;
        let content = item
            .get("content")
            .or_else(|| item.get("text"))
            .or_else(|| item.get("title"))
            .or_else(|| item.as_str().map(|_| item))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| format!("step {at} has no content"))?;
        if content.chars().count() > MAX_CHARS {
            return Err(format!(
                "step {at} is longer than {MAX_CHARS} characters; say it in a line"
            ));
        }
        let status = match item.get("status") {
            None | Some(Value::Null) => Status::Pending,
            Some(s) => serde_json::from_value::<Status>(Value::String(
                s.as_str().unwrap_or("").trim().to_ascii_lowercase(),
            ))
            .map_err(|_| {
                format!("step {at}'s status {s} is not one of pending, in_progress, completed")
            })?,
        };
        list.push(Todo {
            content: content.to_string(),
            status,
        });
    }
    Ok(list)
}

/// A plan's steps as a todo list, for auto mode to work from (#129): its
/// checkboxes (`- [ ]`, `- [x]` done), or else the items under a heading that
/// names its steps, or else its top-level numbered items. Nothing found:
/// empty, and the model keeps its own list.
pub fn from_plan(plan: &str) -> Vec<Todo> {
    fn item(line: &str) -> Option<&str> {
        let t = line.trim_start();
        if line.len() - t.len() > 1 {
            return None; // a sub-item: part of its step
        }
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            return Some(rest);
        }
        let digits = t.chars().take_while(char::is_ascii_digit).count();
        (digits > 0)
            .then(|| &t[digits..])
            .and_then(|r| r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")))
    }
    fn step(text: &str, status: Status) -> Option<Todo> {
        let text = text.replace("**", "").replace("__", "");
        let text = text.trim();
        (!text.is_empty()).then(|| Todo {
            content: text.chars().take(MAX_CHARS).collect(),
            status,
        })
    }
    let lines: Vec<&str> = plan.lines().collect();
    let boxes: Vec<Todo> = lines
        .iter()
        .filter_map(|l| item(l))
        .filter_map(|r| {
            if let Some(rest) = r.strip_prefix("[ ]") {
                step(rest, Status::Pending)
            } else if let Some(rest) = r.strip_prefix("[x]").or_else(|| r.strip_prefix("[X]")) {
                step(rest, Status::Completed)
            } else {
                None
            }
        })
        .collect();
    let mut out = if boxes.is_empty() {
        let heading = lines.iter().position(|l| {
            l.trim_start().starts_with('#') && l.to_ascii_lowercase().contains("step")
        });
        let under: Vec<Todo> = heading
            .map(|at| {
                lines[at + 1..]
                    .iter()
                    .take_while(|l| !l.trim_start().starts_with('#'))
                    .filter_map(|l| item(l))
                    .filter_map(|r| step(r, Status::Pending))
                    .collect()
            })
            .unwrap_or_default();
        if under.is_empty() {
            lines
                .iter()
                .filter(|l| l.chars().next().is_some_and(|c| c.is_ascii_digit()))
                .filter_map(|l| item(l))
                .filter_map(|r| step(r, Status::Pending))
                .collect()
        } else {
            under
        }
    } else {
        boxes
    };
    out.truncate(MAX_ITEMS);
    out
}

/// How many steps are done, of how many.
pub fn counts(list: &[Todo]) -> (usize, usize) {
    (
        list.iter()
            .filter(|t| t.status == Status::Completed)
            .count(),
        list.len(),
    )
}

/// The step being worked on: the first in progress.
pub fn current(list: &[Todo]) -> Option<&Todo> {
    list.iter().find(|t| t.status == Status::InProgress)
}

/// What the model is told when it saves its list.
pub fn summary(list: &[Todo]) -> String {
    if list.is_empty() {
        return "todo list cleared".into();
    }
    let (done, total) = counts(list);
    let mut s = format!("todo list saved: {done} of {total} done");
    match current(list) {
        Some(t) => s.push_str(&format!("; now: {}", t.content)),
        None if done < total => {
            s.push_str("; nothing in progress: mark the step you start in_progress")
        }
        None => s.push_str("; every step is done"),
    }
    s
}

/// The list as the model left it, for the note a compaction leaves: the
/// conversation it was written in is folded away, the list is not.
pub fn note(list: &[Todo]) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let mut s = String::from("Your todo list, as you last saved it (todo_write keeps it):");
    for t in list {
        let mark = match t.status {
            Status::Completed => "[x]",
            Status::InProgress => "[>]",
            Status::Pending => "[ ]",
        };
        s.push_str(&format!("\n{mark} {}", t.content));
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_list_reads_in_the_words_models_use() {
        let list = parse(&json!({"todos": [
            {"content": "read the parser", "status": "completed"},
            {"content": "  fix the off-by-one ", "status": "in_progress"},
            {"content": "add a test"},
            {"text": "run the suite", "status": "Done"},
            {"content": "write it up", "status": "todo"},
        ]}))
        .unwrap();
        assert_eq!(list[1].content, "fix the off-by-one");
        assert_eq!(
            list.iter().map(|t| t.status).collect::<Vec<_>>(),
            [
                Status::Completed,
                Status::InProgress,
                Status::Pending,
                Status::Completed,
                Status::Pending
            ]
        );
        assert_eq!(counts(&list), (2, 5));
        assert_eq!(
            summary(&list),
            "todo list saved: 2 of 5 done; now: fix the off-by-one"
        );
        let note = note(&list).unwrap();
        assert!(note.contains("[x] read the parser\n[>] fix the off-by-one\n[ ] add a test"));
        // Saved under the canonical words.
        assert_eq!(
            serde_json::to_value(&list[1]).unwrap(),
            json!({"content": "fix the off-by-one", "status": "in_progress"})
        );
    }

    /// A plan's steps, however it writes them, are the list auto mode
    /// works from.
    #[test]
    fn a_plans_steps_become_the_list() {
        let words = |list: Vec<Todo>| -> Vec<(String, Status)> {
            list.into_iter().map(|t| (t.content, t.status)).collect()
        };
        let boxes = "# Plan\n\n- [x] read it\n- [ ] **fix** it\n  - [ ] a detail\n- [ ] test it\n";
        assert_eq!(
            words(from_plan(boxes)),
            [
                ("read it".into(), Status::Completed),
                ("fix it".into(), Status::Pending),
                ("test it".into(), Status::Pending)
            ]
        );
        let steps = "## Goal\n\n1. not a step\n\n## Steps\n\n1. Read the pager\n2. Fix it\n   1. sub\n3) Test it\n\n## Risks\n\n- none\n";
        assert_eq!(
            words(from_plan(steps))
                .iter()
                .map(|(c, _)| c.as_str())
                .collect::<Vec<_>>(),
            ["Read the pager", "Fix it", "Test it"]
        );
        let numbered = "Goal: x\n\n1. one\n2. two\n- a risk\n";
        assert_eq!(from_plan(numbered).len(), 2);
        assert!(from_plan("Just do it.").is_empty());
    }

    #[test]
    fn what_is_wrong_with_a_list_is_said() {
        assert!(parse(&json!({})).unwrap_err().contains("todos must be"));
        assert!(
            parse(&json!({"todos": [{"status": "pending"}]}))
                .unwrap_err()
                .contains("step 1 has no content")
        );
        assert!(
            parse(&json!({"todos": [{"content": "x", "status": "maybe"}]}))
                .unwrap_err()
                .contains("not one of")
        );
        let many: Vec<Value> = (0..=MAX_ITEMS)
            .map(|i| json!({"content": i.to_string()}))
            .collect();
        assert!(
            parse(&json!({ "todos": many }))
                .unwrap_err()
                .contains("at most")
        );
        let empty = parse(&json!({"todos": []})).unwrap();
        assert_eq!(summary(&empty), "todo list cleared");
        assert_eq!(note(&empty), None);
        let idle = parse(&json!({"todos": [{"content": "a"}]})).unwrap();
        assert!(summary(&idle).contains("nothing in progress"));
    }
}
