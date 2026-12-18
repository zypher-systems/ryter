//! A saved session as a front end shows it again: what it has cost, and
//! how each of its tool calls ended. The TUI and the window both read a
//! session back from its files, and must agree on both.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

use ryter_core::session::Meta;
use ryter_core::{AgentEvent, Message};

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
    /// Its result came back and was not an error.
    Ok,
    /// Its result came back as an error, a refusal or a failed command.
    Failed,
    /// It never ran: no result was saved, or only the stand-in Ryter
    /// answers a call with when the turn stopped before it.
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
    /// The transcript row of its result, if one was saved.
    pub result: Option<usize>,
    pub id: String,
    pub name: String,
    /// As the model sent them (JSON text).
    pub arguments: String,
    pub outcome: Outcome,
    /// What it returned; empty when nothing came back.
    pub output: String,
    /// Its whole output's file and size, when the result was cut for the
    /// model and kept (`AgentEvent::ToolOutputSaved`): this call's own,
    /// even when its id was reused.
    pub saved: Option<(String, u64)>,
    /// How many secret values its result had masked
    /// (`AgentEvent::ToolMasked`, 0.80.0).
    pub masked: usize,
}

/// A tool result as the session's event log has it: with the flag the
/// live screen went by, which the transcript does not keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub id: String,
    pub output: String,
    pub is_error: bool,
    /// The file its whole output was saved to and its size: the
    /// `ToolOutputSaved` of its id that came just before it.
    pub saved: Option<(String, u64)>,
    /// The values masked in it: the `ToolMasked` of its id just before it.
    pub masked: usize,
}

/// Every tool result in a session's event log (`events.jsonl` in its
/// folder), in order. A missing or unreadable log is no results: the
/// outcomes are then read from the text alone.
pub fn logged(dir: &Path) -> Vec<Logged> {
    let Ok(file) = std::fs::File::open(dir.join(ryter_core::session::EVENTS_FILE)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // A saved output is logged just before its call's result: it goes with
    // the next result of its id, never with an earlier call that reused it.
    let mut pending: HashMap<String, (String, u64)> = HashMap::new();
    let mut masked: HashMap<String, usize> = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        // Most of a log is streamed text: skip what cannot be a result
        // before parsing. The kind is read from the parsed line, wherever
        // its key sits, never from how the line happens to start.
        if !line.contains("\"tool_result\"")
            && !line.contains("\"tool_output_saved\"")
            && !line.contains("\"tool_masked\"")
        {
            continue;
        }
        match serde_json::from_str(&line) {
            Ok(AgentEvent::ToolResult {
                id,
                output,
                is_error,
                ..
            }) => {
                let saved = pending.remove(&id);
                let masked = masked.remove(&id).unwrap_or(0);
                out.push(Logged {
                    id,
                    output,
                    is_error,
                    saved,
                    masked,
                });
            }
            Ok(AgentEvent::ToolOutputSaved { id, path, bytes }) => {
                pending.insert(id, (path, bytes));
            }
            Ok(AgentEvent::ToolMasked { id, values }) => {
                masked.insert(id, values);
            }
            _ => {}
        }
    }
    out
}

/// Whether a saved tool result reads as a failure, for a result the event
/// log has no record of. Goes by how the tools word their errors: a
/// leading `error` or `denied`, a first line `read_file failed: …` or
/// `hook denied: …`, a command's last `[exit N]` other than 0, or a JSON
/// object with an `error` key.
pub fn failed(output: &str) -> bool {
    let c = output.trim_start();
    if c.starts_with("error") || c.starts_with("denied") || c.starts_with("unknown tool ") {
        return true;
    }
    // Arguments that were not JSON, as older sessions worded the refusal.
    if ryter_core::session::bad_arguments_refusal(c) {
        return true;
    }
    // `<tool> failed: <why>` from the tool layer, `hook denied: <why>`
    // from a hook: one word, then the verdict.
    let first = c.lines().next().unwrap_or("");
    if let Some((word, _)) = first
        .split_once(" failed: ")
        .or_else(|| first.split_once(" denied: "))
    {
        if !word.is_empty() && !word.contains(char::is_whitespace) {
            return true;
        }
    }
    // A command says how it ended on its own line, after its output; one
    // printed by the command itself mid-output is not that.
    if let Some(last) = output.lines().rev().find(|l| !l.trim().is_empty()) {
        let last = last.trim();
        if last == "[killed by a signal]" {
            return true;
        }
        if let Some(code) = last
            .strip_prefix("[exit ")
            .and_then(|r| r.strip_suffix(']'))
            .and_then(|n| n.parse::<i64>().ok())
        {
            return code != 0;
        }
    }
    // A tool that answers in JSON says `{"error": …}`; a file that merely
    // mentions "error" in quotes is not a failure.
    c.starts_with('{')
        && serde_json::from_str::<serde_json::Value>(c)
            .is_ok_and(|v| v.as_object().is_some_and(|o| o.contains_key("error")))
}

/// How a call with this saved result ended. A stand-in for a call that
/// never ran says so whatever the log's flag (those are logged as errors);
/// otherwise the log's flag is the truth when there is one, and the text
/// is read only when there is not.
pub fn outcome(output: &str, is_error: Option<bool>) -> Outcome {
    if ryter_core::session::never_ran(output) {
        return Outcome::Interrupted;
    }
    match is_error {
        Some(true) => Outcome::Failed,
        Some(false) => Outcome::Ok,
        None if failed(output) => Outcome::Failed,
        None => Outcome::Ok,
    }
}

/// Every tool call in a saved conversation, in order, paired with its
/// result. A result is matched to the latest call of its id still waiting
/// for one, so a provider that reuses ids turn after turn pairs each with
/// its own.
///
/// `log` is the session's event log ([`logged`]). Each result is matched to
/// a logged one by id and text, from the end, so the reused ids pair with
/// their own and a compacted transcript, missing the log's oldest rows,
/// still pairs with the newest. Compaction also shortens older results in
/// the transcript while the log keeps them whole: a result that matches no
/// logged text exactly pairs with a logged one of its id that compaction
/// would shorten to it.
pub fn calls(messages: &[Message], log: &[Logged]) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "assistant" => {
                for c in m.tool_calls.iter().flatten() {
                    out.push(Call {
                        message: i,
                        result: None,
                        id: c.id.clone(),
                        name: c.name.clone(),
                        arguments: c.arguments.clone(),
                        outcome: Outcome::Interrupted,
                        output: String::new(),
                        saved: None,
                        masked: 0,
                    });
                }
            }
            "tool" => {
                let Some(id) = &m.tool_call_id else { continue };
                if let Some(call) = out
                    .iter_mut()
                    .rev()
                    .find(|c| &c.id == id && c.result.is_none())
                {
                    call.result = Some(i);
                    call.output = m.content.clone();
                }
            }
            _ => {}
        }
    }
    // Pair from the end: the log and the transcript end together, while a
    // compaction may have dropped the transcript's start.
    let mut left: HashMap<&str, Vec<&Logged>> = HashMap::new();
    for l in log {
        left.entry(l.id.as_str()).or_default().push(l);
    }
    let mut flags: Vec<Option<bool>> = vec![None; out.len()];
    let mut saved: Vec<Option<(String, u64)>> = vec![None; out.len()];
    let mut masked: Vec<usize> = vec![0; out.len()];
    let mut answered: Vec<(usize, usize)> = out
        .iter()
        .enumerate()
        .filter_map(|(k, c)| c.result.map(|r| (r, k)))
        .collect();
    answered.sort_unstable();
    for &(_, k) in answered.iter().rev() {
        let c = &out[k];
        if let Some(same) = left.get_mut(c.id.as_str()) {
            let at = same.iter().rposition(|l| l.output == c.output).or_else(|| {
                same.iter().rposition(|l| {
                    ryter_core::compact::shortened_output(&l.output).as_deref()
                        == Some(c.output.as_str())
                })
            });
            if let Some(at) = at {
                let l = same.remove(at);
                flags[k] = Some(l.is_error);
                saved[k] = l.saved.clone();
                masked[k] = l.masked;
            }
        }
    }
    for (((c, flag), saved), masked) in out.iter_mut().zip(flags).zip(saved).zip(masked) {
        if c.result.is_some() {
            c.outcome = outcome(&c.output, flag);
            c.saved = saved;
            c.masked = masked;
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
            parts: Vec::new(),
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
        let calls = calls(&messages, &[]);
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
        let got: Vec<(usize, Outcome)> = calls(&messages, &[])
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

    fn log(id: &str, output: &str, is_error: bool) -> Logged {
        Logged {
            id: id.into(),
            output: output.into(),
            is_error,
            saved: None,
            masked: 0,
        }
    }

    /// What `with_hooks` saves when a tool's own call fails.
    const MISSING: &str = "read_file failed: No such file or directory (os error 2)";

    /// #205: the log's flag is the truth. A tool's failure is saved as
    /// `<tool> failed: …`, which the old reading took for done.
    #[test]
    fn the_logs_flag_says_a_call_failed() {
        let messages = [asks(&[("a", "read_file")]), result("a", MISSING)];
        let got = calls(&messages, &[log("a", MISSING, true)]);
        assert_eq!(got[0].outcome, Outcome::Failed);
        assert_eq!(got[0].result, Some(1));
        // And a flag that says it worked wins over text that looks bad.
        let messages = [asks(&[("a", "bash")]), result("a", "error: none found\n")];
        let got = calls(&messages, &[log("a", "error: none found\n", false)]);
        assert_eq!(got[0].outcome, Outcome::Ok);
    }

    /// Without a log (an old session, or one copied without it) the text
    /// is read, and the tool layer's wording reads as failed.
    #[test]
    fn without_a_log_the_text_says_a_call_failed() {
        let messages = [asks(&[("a", "read_file")]), result("a", MISSING)];
        assert_eq!(calls(&messages, &[])[0].outcome, Outcome::Failed);
        let dir = tempfile::TempDir::new().unwrap();
        assert!(logged(dir.path()).is_empty());
        assert!(failed("hook denied: not on this branch"));
        assert!(failed("unknown tool fly"));
        assert!(failed("denied by user"));
        assert!(failed("error: no such file"));
    }

    /// The stand-ins Ryter answers a call with when the turn stopped
    /// before it ran read as stopped, not failed, though the log flags
    /// them as errors.
    #[test]
    fn a_call_that_never_ran_reads_as_interrupted() {
        use ryter_core::session::{CANCELLED, NOT_RUN, UNANSWERED};
        let stopped = format!("{NOT_RUN} the turn was stopped");
        for stand_in in [CANCELLED, UNANSWERED, stopped.as_str()] {
            let messages = [asks(&[("a", "bash")]), result("a", stand_in)];
            for log in [vec![], vec![log("a", stand_in, true)]] {
                let got = calls(&messages, &log);
                assert_eq!(got[0].outcome, Outcome::Interrupted, "{stand_in}");
                assert_eq!(got[0].output, stand_in);
            }
        }
    }

    /// A file that mentions "error" in quotes was still read; only a
    /// whole JSON answer with an `error` key is a failure.
    #[test]
    fn quoted_error_in_output_is_not_a_failure() {
        let read = "fn parse() {\n    log(\"error\", msg);\n}";
        let messages = [asks(&[("a", "read_file")]), result("a", read)];
        assert_eq!(calls(&messages, &[])[0].outcome, Outcome::Ok);
        assert!(!failed("{\"ok\": true, \"note\": \"error\"}"));
        assert!(failed("{\"error\": \"rate limited\"}"));
        assert!(!failed("[1, \"error\"]"));
    }

    /// A command's own `[exit N]` line: 0 worked, anything else failed.
    #[test]
    fn a_commands_exit_line_says_how_it_ended() {
        assert!(!failed("all good\n[exit 0]"));
        assert!(failed("1 test failed\n[exit 1]"));
        assert!(failed("sleeping\n[killed by a signal]"));
        // One printed mid-output by the command itself is not its ending.
        assert!(!failed("echo says [exit 1]\ndone"));
    }

    /// Ids reused turn after turn and a compacted transcript, missing the
    /// log's first rows, still pair each result with its own flag.
    #[test]
    fn the_log_pairs_by_id_and_text_from_the_end() {
        let log = [
            log("0", "gone in compaction", true),
            log("0", "same text", true),
            log("0", "same text", false),
        ];
        let messages = [
            asks(&[("0", "bash")]),
            result("0", "same text"),
            asks(&[("0", "bash")]),
            result("0", "same text"),
        ];
        let got: Vec<Outcome> = calls(&messages, &log).iter().map(|c| c.outcome).collect();
        assert_eq!(got, [Outcome::Failed, Outcome::Ok]);
    }

    /// The log is read from the session's folder, results only.
    #[test]
    fn the_log_is_read_from_the_sessions_folder() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut s =
            ryter_core::Session::create(dir.path(), dir.path(), "c".into(), "m".into()).unwrap();
        s.emit(&AgentEvent::Token { text: "hi".into() }).unwrap();
        s.emit(&AgentEvent::ToolResult {
            id: "a".into(),
            output: MISSING.into(),
            is_error: true,
            duration_ms: Some(1),
            diff: None,
        })
        .unwrap();
        assert_eq!(logged(&s.dir), [log("a", MISSING, true)]);
    }

    fn logged_line(id: &str, output: &str, is_error: bool) -> String {
        serde_json::to_string(&AgentEvent::ToolResult {
            id: id.into(),
            output: output.into(),
            is_error,
            duration_ms: Some(1),
            diff: None,
        })
        .unwrap()
    }

    /// #205: the log is read as JSON, whatever order its keys are in, and
    /// where it and the text disagree the log wins both ways.
    #[test]
    fn the_log_wins_where_it_and_the_text_disagree() {
        let dir = tempfile::TempDir::new().unwrap();
        let sorted = serde_json::json!({
            "diff": null,
            "duration_ms": 1,
            "id": "c",
            "is_error": true,
            "kind": "tool_result",
            "output": "fine",
        });
        let lines = [
            serde_json::to_string(&AgentEvent::Token {
                text: "tool_result".into(),
            })
            .unwrap(),
            logged_line("a", "error: none found\n", false),
            logged_line("b", "all good", true),
            sorted.to_string(),
        ];
        std::fs::write(
            dir.path().join(ryter_core::session::EVENTS_FILE),
            lines.join("\n") + "\n",
        )
        .unwrap();
        let read = logged(dir.path());
        assert_eq!(
            read,
            [
                log("a", "error: none found\n", false),
                log("b", "all good", true),
                log("c", "fine", true),
            ]
        );
        let messages = [
            asks(&[("a", "bash"), ("b", "bash"), ("c", "read_file")]),
            result("a", "error: none found\n"),
            result("b", "all good"),
            result("c", "fine"),
        ];
        // The text alone reads the other way each time.
        let guessed: Vec<Outcome> = calls(&messages, &[]).iter().map(|c| c.outcome).collect();
        assert_eq!(guessed, [Outcome::Failed, Outcome::Ok, Outcome::Ok]);
        let got: Vec<Outcome> = calls(&messages, &read).iter().map(|c| c.outcome).collect();
        assert_eq!(got, [Outcome::Ok, Outcome::Failed, Outcome::Failed]);
    }

    /// #205: compaction shortens an older result in the transcript while
    /// the log keeps it whole; it still pairs with its logged flag.
    #[test]
    fn a_result_shortened_by_compaction_keeps_its_logged_flag() {
        // Plain text that reads as done; the log says it failed.
        let long: String = (0..400).map(|n| format!("line {n}\n")).collect();
        let messages = vec![
            msg("user", "fix it"),
            asks(&[("a", "bash")]),
            result("a", &long),
            asks(&[("b", "read_file")]),
            result("b", "fn main() {}"),
        ];
        let compacted = ryter_core::compact::compact(&messages, "", 1, 10_000);
        let short = &compacted[2].content;
        assert_ne!(short, &long, "compaction left the result whole");
        assert!(short.contains("[earlier tool output shortened"), "{short}");
        let saved = [log("a", &long, true), log("b", "fn main() {}", false)];
        let got = calls(&compacted, &saved);
        assert_eq!(got[0].outcome, Outcome::Failed);
        assert_eq!(got[1].outcome, Outcome::Ok);
        // Without the log it would have read as done.
        assert_eq!(calls(&compacted, &[])[0].outcome, Outcome::Ok);
    }

    /// #205: arguments that were not JSON are the model's failure, not a
    /// call the turn stopped before, in either wording.
    #[test]
    fn arguments_that_were_not_json_read_as_failed() {
        let new = ryter_core::session::bad_arguments("EOF while parsing");
        let old = "not run: the arguments were not valid JSON (EOF while parsing). Send the \
                   call again with the arguments as one JSON object.";
        for refused in [new.as_str(), old] {
            let messages = [asks(&[("a", "bash")]), result("a", refused)];
            for saved in [vec![], vec![log("a", refused, true)]] {
                assert_eq!(
                    calls(&messages, &saved)[0].outcome,
                    Outcome::Failed,
                    "{refused}"
                );
            }
        }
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
