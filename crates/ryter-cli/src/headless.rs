//! `ryter -p`: what it reads for its prompt, what it says at the end of
//! `--json`, and the exit code it ends with.

use std::io::Read;
use std::path::Path;

use ryter_core::StopReason;
use ryter_core::stop;
use serde::Serialize;
use serde_json::Value;

/// The `schema` every `--json` line carries: what its fields are. A change
/// to them is an addition; one that is not raises this.
pub const EVENT_SCHEMA: u32 = 1;

/// The most a prompt read from stdin or a file, or piped input, may be.
pub const MAX_INPUT: usize = 1 << 20;

/// Where the prompt came from and what was piped beside it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Input {
    /// The prompt.
    pub prompt: String,
    /// What was piped into stdin, when the prompt came from elsewhere.
    pub piped: Option<String>,
}

/// How stdin is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdin {
    /// A terminal: nothing is piped.
    Terminal,
    /// A pipe or a file: read to its end.
    Piped,
    /// Closed, `/dev/null`, a socket or anything else: not read, so a
    /// caller that leaves stdin open doesn't hang the run.
    Other,
}

impl Stdin {
    /// This process's.
    pub fn here() -> Self {
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() {
            return Self::Terminal;
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsFd;
            use std::os::unix::fs::FileTypeExt;
            let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() else {
                return Self::Other;
            };
            match std::fs::File::from(fd).metadata() {
                Ok(m) if m.file_type().is_fifo() || m.is_file() => Self::Piped,
                _ => Self::Other,
            }
        }
        #[cfg(not(unix))]
        {
            Self::Piped
        }
    }
}

/// Read `r` to its end, at most [`MAX_INPUT`] bytes, as text.
fn read_capped(r: &mut dyn Read, what: &str) -> Result<String, String> {
    let mut buf = Vec::new();
    r.take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{what}: {e}"))?;
    if buf.len() > MAX_INPUT {
        return Err(format!(
            "{what} is over {} KB; give the model a path to read instead",
            MAX_INPUT / 1024
        ));
    }
    String::from_utf8(buf).map_err(|_| format!("{what} is not UTF-8 text"))
}

/// The prompt, from `-p <text>`, `-p -` (stdin) or `--prompt-file`, and
/// what was piped beside a prompt given another way.
pub fn read_prompt(
    arg: Option<&str>,
    file: Option<&Path>,
    stdin: Stdin,
    input: &mut dyn Read,
) -> Result<Input, String> {
    let prompt = match (arg, file) {
        (Some(_), Some(_)) => {
            return Err("give the prompt with -p or with --prompt-file, not both".into());
        }
        (Some("-"), None) => {
            if stdin == Stdin::Terminal {
                return Err(
                    "-p - reads the prompt from stdin, and stdin is a terminal: pipe it in \
                     (`git diff | ryter -p -`), or give it after -p"
                        .into(),
                );
            }
            let text = read_capped(input, "the prompt on stdin")?;
            if text.trim().is_empty() {
                return Err("-p -: nothing came on stdin".into());
            }
            return Ok(Input {
                prompt: text,
                piped: None,
            });
        }
        (Some(text), None) => text.to_string(),
        (None, Some(path)) => {
            let mut f = std::fs::File::open(path)
                .map_err(|e| format!("--prompt-file {}: {e}", path.display()))?;
            let text = read_capped(&mut f, &format!("--prompt-file {}", path.display()))?;
            if text.trim().is_empty() {
                return Err(format!("--prompt-file {} is empty", path.display()));
            }
            text
        }
        (None, None) => return Err("missing -p/--prompt".into()),
    };
    let piped = if stdin == Stdin::Piped {
        Some(read_capped(input, "the input on stdin")?).filter(|t| !t.trim().is_empty())
    } else {
        None
    };
    Ok(Input { prompt, piped })
}

/// The prompt with what was piped in after it, as a block of its own that
/// says what it is. The fence is longer than any run of backticks inside.
pub fn with_piped(prompt: &str, piped: &str) -> String {
    let fence = "`".repeat(longest_ticks(piped).max(2) + 1);
    format!(
        "{prompt}\n\n[Piped input: what was piped into `ryter -p` on stdin]\n{fence}\n{}\n{fence}",
        piped.trim_end_matches('\n')
    )
}

fn longest_ticks(s: &str) -> usize {
    let (mut best, mut run) = (0, 0);
    for c in s.chars() {
        if c == '`' {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

/// What follows the prompt when the answer must match a schema.
pub fn with_schema(prompt: &str, schema: &Value) -> String {
    let pretty = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    format!(
        "{prompt}\n\n[Ryter: the answer's format] Your final answer must be one JSON value that \
         matches this JSON Schema, and nothing else: no words before or after it, no code \
         fence.\n{pretty}"
    )
}

/// What the model is told when its answer did not match.
pub fn schema_retry(problem: &str) -> String {
    format!(
        "[Ryter] Your answer does not match the JSON Schema given with the request: \
         {problem}. Reply again with only the JSON value, matching that schema. Do no more \
         work: answer from what you have."
    )
}

/// How a run ended, for its exit code and its `result` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The turn stopped this way (completed included).
    Stopped(StopReason),
    /// Something the run needed a person's yes for was refused: nobody was
    /// there to give it.
    Refused,
    /// The answer did not match `--output-schema` after one retry.
    SchemaMismatch,
    /// The run failed.
    Error,
}

impl Outcome {
    /// From the turn's stop, whether anything went unanswered, and whether
    /// the answer failed its schema. A stop by the user wins; then a
    /// question nobody could answer, which is likely why the work is not
    /// done, whatever the turn did after it; then how the turn stopped;
    /// then the schema.
    pub fn of(stop: &StopReason, unanswered: bool, schema_failed: bool) -> Self {
        match stop {
            StopReason::Cancelled => Self::Stopped(StopReason::Cancelled),
            _ if unanswered => Self::Refused,
            StopReason::Completed if schema_failed => Self::SchemaMismatch,
            other => Self::Stopped(other.clone()),
        }
    }

    /// The word for it in the `result` record.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Stopped(r) => r.key(),
            Self::Refused => "refused",
            Self::SchemaMismatch => "schema_mismatch",
            Self::Error => "error",
        }
    }

    /// The process's exit code.
    pub fn code(&self) -> u8 {
        match self {
            Self::Stopped(r) => r.exit_code(),
            Self::Refused => stop::EXIT_REFUSED,
            Self::SchemaMismatch => stop::EXIT_SCHEMA,
            Self::Error => stop::EXIT_ERROR,
        }
    }
}

/// What a run spent.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spend {
    /// This run's calls, those that could be priced.
    pub usd: f64,
    /// The session's total, earlier runs of it included; `None` when
    /// nothing in it could be priced.
    pub session_usd: Option<f64>,
    /// Some call could not be priced: the figures are a lower bound.
    pub unknown: bool,
}

/// The `result` record's body.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    /// How it ended: completed, round_cap, stuck, cut_off, cancelled,
    /// refused, schema_mismatch or error.
    pub reason: String,
    /// The exit code the process ends with.
    pub exit_code: u8,
    /// The model's final answer (its last reply's text).
    pub text: String,
    /// The answer as JSON, when `--output-schema` was given and it matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    /// What went wrong: the error, or what the answer got wrong of its schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The session's id, for `--resume`; `None` when the run failed before
    /// it had one.
    pub session: Option<String>,
    /// What it spent.
    pub spend: Spend,
    /// The project's files Ryter's edits changed this run.
    pub files_changed: Vec<String>,
    /// How the project's check (or a whole test run) came out this run:
    /// `passed`, `failed`, or `None` when none ran.
    pub check: Option<&'static str>,
    /// What needed a person's yes and was refused for want of one.
    pub unanswered: Vec<String>,
}

/// The closing line of `--json`: `{"kind":"result","schema":1,"result":{…}}`.
#[derive(Serialize)]
struct Record<'a> {
    kind: &'static str,
    schema: u32,
    result: &'a Summary,
}

/// [`Summary`] as the last `--json` line.
pub fn result_line(summary: &Summary) -> String {
    serde_json::to_string(&Record {
        kind: "result",
        schema: EVENT_SCHEMA,
        result: summary,
    })
    .unwrap_or_default()
}

/// One event as a `--json` line: as `events.jsonl` has it, `kind` first,
/// with the `schema` at its end.
pub fn event_line(ev: &ryter_core::AgentEvent) -> Option<String> {
    let mut line = serde_json::to_string(ev).ok()?;
    if line.ends_with('}') {
        line.truncate(line.len() - 1);
        let sep = if line.ends_with('{') { "" } else { "," };
        line.push_str(&format!("{sep}\"schema\":{EVENT_SCHEMA}}}"));
    }
    Some(line)
}

/// A check's outcome as the record says it.
pub fn check_word(check: Option<bool>) -> Option<&'static str> {
    check.map(|ok| if ok { "passed" } else { "failed" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        arg: Option<&str>,
        file: Option<&Path>,
        stdin: Stdin,
        input: &str,
    ) -> Result<Input, String> {
        read_prompt(arg, file, stdin, &mut input.as_bytes())
    }

    #[test]
    fn the_prompt_comes_from_the_flag_stdin_or_a_file() {
        assert_eq!(
            read(Some("fix it"), None, Stdin::Other, "ignored").unwrap(),
            Input {
                prompt: "fix it".into(),
                piped: None
            }
        );
        let both = read(Some("review this"), None, Stdin::Piped, "diff --git a b\n").unwrap();
        assert_eq!(both.piped.as_deref(), Some("diff --git a b\n"));
        // Nothing piped is nothing added.
        assert_eq!(
            read(Some("x"), None, Stdin::Piped, " \n").unwrap().piped,
            None
        );
        let from_stdin = read(Some("-"), None, Stdin::Piped, "do this").unwrap();
        assert_eq!(from_stdin.prompt, "do this");
        assert_eq!(from_stdin.piped, None);
        assert!(read(Some("-"), None, Stdin::Terminal, "").is_err());
        assert!(read(Some("-"), None, Stdin::Piped, "  ").is_err());

        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("p.md");
        std::fs::write(&f, "from a file").unwrap();
        let got = read(None, Some(&f), Stdin::Piped, "context").unwrap();
        assert_eq!(got.prompt, "from a file");
        assert_eq!(got.piped.as_deref(), Some("context"));
        assert!(read(Some("x"), Some(&f), Stdin::Other, "").is_err());
        assert!(read(None, Some(&dir.path().join("none")), Stdin::Other, "").is_err());
        let big = "a".repeat(MAX_INPUT + 1);
        assert!(read(Some("-"), None, Stdin::Piped, &big).is_err());
    }

    #[test]
    fn piped_input_is_a_block_that_says_what_it_is() {
        let p = with_piped("review", "```rust\nfn x() {}\n```\n");
        assert!(p.starts_with("review\n\n[Piped input:"), "{p}");
        assert!(p.contains("\n````\n```rust"), "a longer fence: {p}");
        assert!(p.ends_with("```\n````"), "{p}");
    }

    #[test]
    fn the_outcome_picks_one_code() {
        use StopReason as R;
        assert_eq!(Outcome::of(&R::Completed, false, false).code(), 0);
        assert_eq!(Outcome::of(&R::MaxTurns, false, false).code(), 4);
        assert_eq!(Outcome::of(&R::Stuck, false, false).code(), 5);
        assert_eq!(Outcome::of(&R::Truncated, false, false).code(), 6);
        assert_eq!(Outcome::of(&R::Cancelled, true, true).code(), 7);
        assert_eq!(Outcome::of(&R::Completed, true, false).code(), 8);
        assert_eq!(Outcome::of(&R::Stuck, true, false).key(), "refused");
        assert_eq!(Outcome::of(&R::Completed, false, true).code(), 9);
        assert_eq!(Outcome::Error.code(), 1);
    }

    #[test]
    fn every_json_line_carries_the_schema() {
        let line = event_line(&ryter_core::AgentEvent::Cancelled).unwrap();
        assert_eq!(line, "{\"kind\":\"cancelled\",\"schema\":1}");
        let line = event_line(&ryter_core::AgentEvent::Token { text: "}".into() }).unwrap();
        assert_eq!(line, "{\"kind\":\"token\",\"text\":\"}\",\"schema\":1}");
        let summary = Summary {
            reason: "completed".into(),
            ..Default::default()
        };
        let line = result_line(&summary);
        assert!(
            line.starts_with(
                "{\"kind\":\"result\",\"schema\":1,\"result\":{\"reason\":\"completed\""
            ),
            "{line}"
        );
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["result"]["check"], Value::Null);
        assert!(v["result"].get("output").is_none());
    }
}
