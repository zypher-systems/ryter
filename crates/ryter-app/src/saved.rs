//! A saved session as a front end shows it again: what it has cost, and
//! how each of its tool calls ended. The TUI and the window both read a
//! session back from its files, and must agree on both.

use ryter_core::Message;
use ryter_core::session::Meta;

/// What a session has cost, as its own files say: the TUI's rail and the
/// window's chip start from this on resume and at startup, and a new
/// session starts from the default (nothing spent, nothing unknown).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spend {
    /// Known USD, `None` before anything was priced.
    pub usd: Option<f64>,
    /// Some call had no price: the total is a floor.
    pub unknown: bool,
}

/// The session's own spend, never the one shown before it: a resumed
/// session carries its saved total and its unknown-price mark.
pub fn spend(meta: &Meta) -> Spend {
    Spend {
        usd: meta.spend_usd_total,
        unknown: meta.spend_unknown,
    }
}

/// How a saved tool call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Its result came back and read as done.
    Ok,
    /// Its result came back and read as an error, a refusal or a failed
    /// command.
    Failed,
    /// No result was saved: the turn stopped, or Ryter did, before it came.
    Interrupted,
}

impl Outcome {
    /// The word the window's history uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}

/// One saved tool call with what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// The transcript row of the assistant message that made it.
    pub message: usize,
    pub id: String,
    pub name: String,
    /// As the model sent them (JSON text).
    pub arguments: String,
    pub outcome: Outcome,
    /// What it returned; empty when nothing came back.
    pub output: String,
}

/// Whether a saved tool result reads as a failure. The transcript keeps
/// only the text the model was given, not the live event's flag, so this
/// goes by what errors, refusals and failed commands begin or end with.
pub fn failed(output: &str) -> bool {
    let c = output.trim_start();
    c.starts_with("error")
        || c.starts_with("denied")
        || output.contains("[exit ")
        || output.contains("\"error\"")
}

/// Every tool call in a saved conversation, in order, paired with its
/// result. A result is matched to the latest call of its id still waiting
/// for one, so a provider that reuses ids turn after turn pairs each with
/// its own.
pub fn calls(messages: &[Message]) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "assistant" => {
                for c in m.tool_calls.iter().flatten() {
                    out.push(Call {
                        message: i,
                        id: c.id.clone(),
                        name: c.name.clone(),
                        arguments: c.arguments.clone(),
                        outcome: Outcome::Interrupted,
                        output: String::new(),
                    });
                }
            }
            "tool" => {
                let Some(id) = &m.tool_call_id else { continue };
                if let Some(call) = out
                    .iter_mut()
                    .rev()
                    .find(|c| &c.id == id && c.outcome == Outcome::Interrupted)
                {
                    call.outcome = if failed(&m.content) {
                        Outcome::Failed
                    } else {
                        Outcome::Ok
                    };
                    call.output = m.content.clone();
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ryter_core::AssistantToolCall;

    fn msg(role: &str, content: &str) -> Message {
        Message {
            role: role.into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: None,
            messages_blocks: None,
            reasoning_details: None,
        }
    }

    fn asks(ids: &[(&str, &str)]) -> Message {
        let mut m = msg("assistant", "");
        m.tool_calls = Some(
            ids.iter()
                .map(|(id, name)| AssistantToolCall {
                    id: (*id).into(),
                    name: (*name).into(),
                    arguments: "{}".into(),
                })
                .collect(),
        );
        m
    }

    fn result(id: &str, content: &str) -> Message {
        let mut m = msg("tool", content);
        m.tool_call_id = Some(id.into());
        m
    }

    /// A call that worked, one that failed, and one whose result never
    /// came: each keeps its own ending.
    #[test]
    fn calls_are_paired_with_how_they_ended() {
        let messages = [
            msg("user", "fix it"),
            asks(&[("a", "read_file"), ("b", "bash"), ("c", "bash")]),
            result("a", "fn main() {}"),
            result("b", "error[E0425]: cannot find value\n[exit 101]"),
        ];
        let calls = calls(&messages);
        let seen: Vec<(&str, Outcome, &str)> = calls
            .iter()
            .map(|c| (c.id.as_str(), c.outcome, c.output.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("a", Outcome::Ok, "fn main() {}"),
                (
                    "b",
                    Outcome::Failed,
                    "error[E0425]: cannot find value\n[exit 101]"
                ),
                ("c", Outcome::Interrupted, ""),
            ]
        );
        assert!(calls.iter().all(|c| c.message == 1));
    }

    /// Ids a provider reuses each turn pair with their own call, not the
    /// first one of the name.
    #[test]
    fn a_reused_id_pairs_with_its_own_call() {
        let messages = [
            asks(&[("0", "bash")]),
            result("0", "denied by user"),
            asks(&[("0", "bash")]),
            result("0", "ok"),
            asks(&[("0", "bash")]),
        ];
        let got: Vec<(usize, Outcome)> = calls(&messages)
            .iter()
            .map(|c| (c.message, c.outcome))
            .collect();
        assert_eq!(
            got,
            [
                (0, Outcome::Failed),
                (2, Outcome::Ok),
                (4, Outcome::Interrupted)
            ]
        );
    }

    #[test]
    fn spend_is_the_sessions_own() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut s =
            ryter_core::Session::create(dir.path(), dir.path(), "c".into(), "m".into()).unwrap();
        assert_eq!(spend(&s.meta), Spend::default());
        s.meta.spend_usd_total = Some(3.0);
        s.meta.spend_unknown = true;
        assert_eq!(
            spend(&s.meta),
            Spend {
                usd: Some(3.0),
                unknown: true
            }
        );
    }
}
