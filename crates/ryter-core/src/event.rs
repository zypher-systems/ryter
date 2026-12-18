//! Events the session emits to every subscriber (TUI, headless, MCP).

use serde::{Deserialize, Serialize};

use crate::role::Role;

/// One row of what fills the window: a part of the system prompt, or a
/// folder's own instruction file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextPart {
    /// What it is: one of [`crate::prompt::PART_NAMES`].
    pub name: String,
    /// Where it comes from, as the user knows it.
    #[serde(default)]
    pub path: Option<String>,
    /// The file a screen opens to show it, when there is one.
    #[serde(default)]
    pub file: Option<String>,
    /// Its size, by the gauge's own estimate.
    pub tokens: u64,
    /// Where it is when not in the system prompt, or who imported it.
    #[serde(default)]
    pub note: Option<String>,
}

/// A unit of progress from the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    /// Streamed assistant text.
    Token {
        /// UTF-8 delta.
        text: String,
    },
    /// Streamed reasoning (if the model sends it).
    Reasoning {
        /// UTF-8 delta.
        text: String,
    },
    /// A tool call started.
    ToolCall {
        /// Provider tool-call id.
        id: String,
        /// Tool name.
        name: String,
        /// JSON arguments.
        args: serde_json::Value,
        /// Who issued the call.
        role: Role,
        /// Short human label (`read Cargo.toml`), produced by the core.
        #[serde(default)]
        summary: Option<String>,
        /// The turn it belongs to, from [`AgentEvent::TurnStarted`]. `0`
        /// in a log written before the field existed.
        #[serde(default)]
        turn: u64,
        /// When it was made, milliseconds since the Unix epoch. `0` in an
        /// older log.
        #[serde(default)]
        at: u64,
    },
    /// The gate stopped a tool call and a person was asked. Written beside
    /// the call, so a session's asks can be read from its log instead of
    /// replayed through the gate.
    Asked {
        /// The tool call that asked, when one did; `None` for a question
        /// the agent itself put.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// The turn it belongs to.
        turn: u64,
        /// The card's title: the tool, or the tool and why (`write
        /// outside the project`, `switch hat`).
        tool: String,
        /// What was asked, as the card showed it.
        what: String,
        /// Only `y` would do: a deletion, a write outside the project.
        strict: bool,
        /// `allow`, `always`, `deny`, `timeout` when the wait ended with no
        /// answer, or `none` when the turn was cancelled or the screen went away.
        answer: String,
        /// How long the person took.
        waited_ms: u64,
        /// When the card opened, milliseconds since the Unix epoch.
        at: u64,
    },
    /// A tool call finished.
    ToolResult {
        /// Provider tool-call id.
        id: String,
        /// Result body (may be truncated by later layers).
        output: String,
        /// True when the tool returned an error payload.
        is_error: bool,
        /// Wall-clock duration of the call.
        #[serde(default)]
        duration_ms: Option<u64>,
        /// What an edit did to the file, with line numbers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<Box<crate::diff::FileDiff>>,
    },
    /// A tool call's result was longer than the model is sent, and the
    /// whole of it was saved: the model's copy names the file. Comes just
    /// before the call's [`AgentEvent::ToolResult`].
    ToolOutputSaved {
        /// Provider tool-call id.
        id: String,
        /// The file, absolute: `<session>/out/<call id>[-N].txt`, its own even when the
        /// id is reused. Screens pair it with the `ToolResult` that follows it.
        path: String,
        /// Its size in bytes.
        bytes: u64,
    },
    /// Secret values in a tool call's result were masked before anything
    /// saw it ([`crate::redact`], 0.80.0). Comes just before the call's
    /// [`AgentEvent::ToolResult`]; both screens say `N values masked` on
    /// its row.
    ToolMasked {
        /// Provider tool-call id.
        id: String,
        /// How many distinct values.
        values: usize,
    },
    /// Images or PDFs that went into the conversation (0.70.0): with the
    /// user's message this turn (`id` none, sent just after `TurnStarted`)
    /// or with a tool call's result (`id` the call's, just after its
    /// `ToolResult`). What they are, not their bytes: a screen that shows
    /// one finds it with [`crate::media::parts_of`] in the transcript.
    Media {
        /// The tool call whose result carried them; none for the user's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Each part, in order.
        items: Vec<crate::media::MediaInfo>,
    },
    /// Newest lines from a running `bash` (or `run_project` shell step).
    /// Ephemeral screen update: not written to `events.jsonl`.
    ToolLive {
        /// Provider tool-call id.
        id: String,
        /// Up to three newest output lines.
        tail: Vec<String>,
    },
    /// A user turn began.
    TurnStarted {
        /// Monotonic turn number within the process.
        turn: u64,
        /// The hat it runs in, which says whose conversation it is part of.
        role: Role,
        /// When it began, milliseconds since the Unix epoch. `0` in an
        /// older log.
        #[serde(default)]
        at: u64,
    },
    /// A user turn ended, however it ended.
    TurnFinished {
        /// Turn number from [`AgentEvent::TurnStarted`].
        turn: u64,
        /// Tool calls made during the turn.
        tools: u32,
        /// Wall-clock duration.
        duration_ms: u64,
    },
    /// Token and USD accounting for a completed model call.
    Spend {
        /// Connection name.
        connection: String,
        /// Model id.
        model: String,
        /// The hat it was spent in.
        role: Role,
        /// Prompt tokens.
        input_tokens: u64,
        /// Completion tokens.
        output_tokens: u64,
        /// Cached / discounted input tokens if reported.
        cached_tokens: u64,
        /// Tokens written to the cache, part of `input_tokens`.
        #[serde(default)]
        cache_write_tokens: u64,
        /// USD total for this call. `None` means unknown price (`$?.??`).
        total_usd: Option<f64>,
        /// Any reported tokens and cost are a lower bound, not a final bill.
        #[serde(default)]
        incomplete: bool,
        /// A scout's call: the hat's spend, not the hat's context size.
        #[serde(default)]
        scout: bool,
        /// The host that served the call, where a router names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// The call's kind, speed, turn, tools and cache change, as its
        /// spend row has them (0.75.0).
        #[serde(flatten)]
        detail: crate::session::CallDetail,
    },
    /// The product run_project started is up, or was stopped. While it is up the
    /// user can stop it (`/stop`), and is asked about it on quit.
    Product {
        /// Whether it is running.
        running: bool,
        /// When it was started, as the user's clock reads.
        #[serde(default)]
        at: String,
        /// Where it answers.
        #[serde(default)]
        address: Option<String>,
        /// The command that stops it.
        #[serde(default)]
        stop: Option<String>,
    },
    /// The user answered a plan on its panel: approved it or rejected it.
    /// (Asking for changes is neither; the plan comes back.)
    Planned {
        /// Whether they approved it.
        approved: bool,
    },
    /// The agent has put on the hat the user chose with Tab. Said back so
    /// the screen and the agent can't come to disagree: a Tab pressed while
    /// the agent was changing hats itself (a review, a test) is applied
    /// after it has finished, and the screen had by then been told the hat
    /// the agent went back to.
    HatSet {
        /// The hat it is in now.
        role: Role,
    },
    /// The reasoning effort chosen with `/effort` or the window's effort
    /// chip (0.77.0), over the mode's and the model's: for the next message
    /// alone, and for the rest of the session. Each is a level word
    /// ([`crate::llm::effort::Level`]) or `default` (the model's own:
    /// nothing sent); `None` is no override. Sent when either changes,
    /// and when the next message's is used up.
    Effort {
        /// The next message's.
        next: Option<String>,
        /// The session's.
        session: Option<String>,
    },
    /// The model switched hats with the user's yes (`request_hat`).
    ModeChanged {
        /// The new hat.
        role: Role,
    },
    /// Something Ryter did on the user's behalf that they should know about
    /// (it set up git in the folder). Not an error; the turn goes on.
    Notice {
        /// Human-readable message.
        message: String,
    },
    /// `/undo` or `/redo` was refused because the user changed some of its
    /// files since: the same request with force goes ahead. The message
    /// says so in words; the screens offer the force.
    UndoRefused {
        /// It was `/redo`, not `/undo`.
        #[serde(default)]
        redo: bool,
        /// What to tell the user.
        message: String,
        /// The files changed since.
        #[serde(default)]
        paths: Vec<String>,
    },
    /// A rewind ran, or was refused (0.73.0). With `done`, the screens read
    /// the conversation again from the session; refused over the user's
    /// edits (`clash` not empty), the same rewind with force goes ahead.
    Rewound {
        /// The turn rewound to.
        turn: u64,
        /// What it took back.
        scope: crate::rewind::RewindScope,
        /// What to tell the user.
        message: String,
        /// It went ahead.
        done: bool,
        /// The user's edits a rewind of files would overwrite.
        #[serde(default)]
        clash: Vec<String>,
        /// What the user typed in that turn, for edit and resend.
        #[serde(default)]
        text: String,
        /// The edited text is being sent as the turn again.
        #[serde(default)]
        resent: bool,
    },
    /// A session was forked, and the fork is the session now (0.73.0).
    /// A `Session` event and a notice that it has no checkpoints follow.
    Forked {
        /// The fork's id.
        id: String,
        /// The session it came from.
        from: String,
        /// The turn it was forked before; `None`: the whole conversation.
        turn: Option<u64>,
    },
    /// A session was exported (0.73.0), or could not be.
    Exported {
        /// The file written.
        path: Option<String>,
        /// `md` or `json`.
        format: crate::rewind::ExportFormat,
        /// Why nothing was written.
        error: Option<String>,
    },
    /// The session's turns, for the rewind picker (0.73.0).
    Turns {
        /// Oldest first; compacted ones are not rewindable.
        items: Vec<crate::rewind::TurnInfo>,
    },
    /// The session's checkpoints, newest first (0.73.0).
    Checkpoints {
        /// Each with its turn, prompt, time and files.
        items: Vec<crate::rewind::CheckpointInfo>,
    },
    /// The newest undo checkpoint changed (a build turn took one, `/undo`
    /// or a file revert used one, a session loaded). `/changes` compares the
    /// last turn against it.
    Checkpoint {
        /// Commit id, or `None` when the session has none.
        sha: Option<String>,
    },
    /// A side question (`/btw`) was answered, or could not be. For the
    /// screen that asked: it is never in the conversation or its log.
    Btw {
        /// What was asked.
        question: String,
        /// The mode that asked: its own model answered.
        mode: Role,
        /// That model.
        model: String,
        /// The answer, when there is one.
        answer: Option<String>,
        /// Why there is none, or why it stopped short.
        error: Option<String>,
        /// What it cost; `None` when it could not be priced.
        usd: Option<f64>,
    },
    /// A drafted commit message for `/commit`.
    CommitDraft {
        /// The message, when drafting worked.
        message: Option<String>,
        /// Why it didn't.
        error: Option<String>,
    },
    /// `/commit` was held before committing (0.80.0): what it would add
    /// looks like a secret. Nothing was staged or committed; the same
    /// commit with `anyway` goes ahead.
    CommitHeld {
        /// Each thing found, by file and line, never the value.
        findings: Vec<crate::secret_scan::SecretFinding>,
    },
    /// `/commit` finished.
    Committed {
        /// `<short sha> <subject>` on success.
        summary: Option<String>,
        /// What went wrong (a hook refused, no identity, …).
        error: Option<String>,
    },
    /// One file was put back from `/changes`.
    Reverted {
        /// The file.
        path: String,
        /// The one change of it that was put back (0-based), or the whole file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hunk: Option<usize>,
        /// Whether it was recorded for `/undo`: it is when a model is
        /// connected, since the record is the agent's.
        #[serde(default)]
        undoable: bool,
        /// What went wrong, if it did.
        error: Option<String>,
    },
    /// Unrecoverable session error.
    Error {
        /// Human-readable message.
        message: String,
        /// The message handed over as a turn failed with this: the turn
        /// ended, or never started. False for other work's failures (a
        /// stop, a compaction, a resume), which say nothing of a message
        /// still waiting for its turn to start: a queue must not take
        /// one of those as that turn's end.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        turn: bool,
    },
    /// `/context` snapshot.
    Context {
        /// Tokens for the gauge: provider `input_tokens` when known, else the
        /// bytes/4 estimate.
        tokens: u64,
        /// Window used for the percentage.
        window: u64,
        /// Nothing says what this model's window is: `window` is Ryter's
        /// guess, not a fact.
        #[serde(default)]
        window_assumed: bool,
        /// 0–100.
        pct: u8,
        /// Transcript length.
        messages: usize,
        /// Per-contributor token estimates (`system prompt`, `tool output`, …).
        #[serde(default)]
        breakdown: Vec<(String, u64)>,
        /// What the system prompt holds, part by part, and the folders'
        /// own instruction files (`/context`, 0.67.0).
        #[serde(default)]
        parts: Vec<ContextPart>,
    },
    /// Transcript was compacted.
    Compacted {
        /// Tokens before.
        before: u64,
        /// Tokens after.
        after: u64,
        /// Window.
        window: u64,
    },
    /// Result of `GET /models` for the model picker.
    ModelsListed {
        /// Catalog rows.
        models: Vec<crate::llm::ModelInfo>,
        /// The connections these rows speak for: each one's rows are the
        /// rows here tagged with it, even none (an account with no model
        /// that takes tools has an empty list, not its old one).
        #[serde(default)]
        covered: Vec<String>,
        /// The connections whose list didn't come and have no cached one:
        /// nothing more is coming for them, and what the picker shows for
        /// them stays.
        #[serde(default)]
        failed: Vec<String>,
    },
    /// Where the model list stands: shown from the cache while a fresh one
    /// downloads, or why the fresh one didn't come. `None` when it's current.
    ModelsNote {
        /// One line for the picker.
        note: Option<String>,
    },
    /// A model chosen in either screen was tried with one tiny request
    /// (`ryter_app::ModelChecks`): `error` is why the account can't use it, or
    /// `None` when it answered.
    ModelChecked {
        /// Whose model: `all modes`, or a mode (`plan`, `build`).
        seat: String,
        /// The connection it was tried on.
        connection: String,
        /// The model id.
        model: String,
        /// Why it can't be used, or `None`.
        #[serde(default)]
        error: Option<String>,
    },
    /// In-flight turn stopped because the user (or MCP) cancelled.
    Cancelled,
    /// Every outbound MCP server's state, whenever one changes: as they
    /// start, when one stops on its own, and as one is reconnected.
    McpStatus {
        /// Each server, in name order.
        #[serde(default)]
        servers: Vec<crate::mcp::McpServerStatus>,
    },
    /// The model's todo list, whole, as it saved it, or as the session
    /// opened with it (#128).
    Todos {
        /// The steps, in order.
        items: Vec<crate::todo::Todo>,
    },
    /// A message typed while the turn ran was handed to the model at the
    /// start of this round (#131).
    Steered {
        /// The message, as typed.
        text: String,
    },
    /// Active session changed (`/new`, `/resume`).
    Session {
        /// Session id.
        id: String,
        /// Display title.
        title: String,
    },
}

/// Now, as the log stamps it: milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session's asks are in its log. The first real run on 0.19.0 had
    /// some two dozen asks, and the log held none of them: they had to
    /// be reconstructed by replaying its commands through the gate.
    #[test]
    fn an_ask_is_an_event_with_its_answer_and_its_wait() {
        let ev = AgentEvent::Asked {
            id: Some("c1".into()),
            turn: 3,
            tool: "bash".into(),
            what: "rm -f /tmp/cookies.txt".into(),
            strict: true,
            answer: "allow".into(),
            waited_ms: 1200,
            at: 1_700_000_000_000,
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["kind"], "asked");
        assert_eq!(v["id"], "c1");
        assert_eq!(v["turn"], 3);
        assert_eq!(v["answer"], "allow");
        assert_eq!(v["waited_ms"], 1200);
        let back: AgentEvent = serde_json::from_value(v).unwrap();
        assert_eq!(back, ev);
        // The audit offer is a question with no tool call behind it.
        let v = serde_json::to_value(AgentEvent::Asked {
            id: None,
            turn: 1,
            tool: "audit".into(),
            what: "run the audit".into(),
            strict: false,
            answer: "deny".into(),
            waited_ms: 0,
            at: 0,
        })
        .unwrap();
        assert!(v.get("id").is_none());
    }

    /// A tool call says which turn it was made in and when, so a log
    /// reads in order without counting turn markers.
    #[test]
    fn a_tool_call_carries_its_turn_and_its_time() {
        let v = serde_json::to_value(AgentEvent::ToolCall {
            id: "c1".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "ls"}),
            role: Role::Build,
            summary: None,
            turn: 4,
            at: 5,
        })
        .unwrap();
        assert_eq!(v["turn"], 4);
        assert_eq!(v["at"], 5);
        let v = serde_json::to_value(AgentEvent::TurnStarted {
            turn: 4,
            role: Role::Build,
            at: 6,
        })
        .unwrap();
        assert_eq!(v["at"], 6);
        assert!(now_ms() > 1_600_000_000_000);
    }

    #[test]
    fn json_tag_is_snake_case() {
        let ev = AgentEvent::ModeChanged { role: Role::Audit };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["kind"], "mode_changed");
        assert_eq!(v["role"], "audit");
    }

    #[test]
    fn tool_live_carries_the_call_and_its_newest_lines() {
        let ev = AgentEvent::ToolLive {
            id: "c1".into(),
            tail: vec!["test foo ... ok".into(), "test bar ... ok".into()],
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["kind"], "tool_live");
        assert_eq!(v["id"], "c1");
        assert_eq!(v["tail"].as_array().unwrap().len(), 2);
        let back: AgentEvent = serde_json::from_value(v).unwrap();
        assert_eq!(back, ev);
    }

    #[test]
    fn old_logs_without_new_fields_still_deserialize() {
        let ev: AgentEvent = serde_json::from_str(
            r#"{"kind":"tool_call","id":"c1","name":"bash","args":{},"role":"orchestrator"}"#,
        )
        .unwrap();
        assert!(matches!(
            ev,
            AgentEvent::ToolCall {
                summary: None,
                turn: 0,
                at: 0,
                ..
            }
        ));
        let ev: AgentEvent =
            serde_json::from_str(r#"{"kind":"turn_started","turn":1,"role":"build"}"#).unwrap();
        assert!(matches!(ev, AgentEvent::TurnStarted { at: 0, .. }));
        let ev: AgentEvent = serde_json::from_str(
            r#"{"kind":"tool_result","id":"c1","output":"ok","is_error":false}"#,
        )
        .unwrap();
        assert!(matches!(
            ev,
            AgentEvent::ToolResult {
                duration_ms: None,
                ..
            }
        ));
        let ev: AgentEvent = serde_json::from_str(
            r#"{"kind":"context","tokens":1,"window":2,"pct":50,"messages":3}"#,
        )
        .unwrap();
        assert!(matches!(ev, AgentEvent::Context { breakdown, .. } if breakdown.is_empty()));
        let ev: AgentEvent =
            serde_json::from_str(r#"{"kind":"turn_finished","turn":1,"tools":2,"duration_ms":3}"#)
                .unwrap();
        assert!(matches!(ev, AgentEvent::TurnFinished { tools: 2, .. }));
    }
}
