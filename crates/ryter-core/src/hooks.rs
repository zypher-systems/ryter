//! Lifecycle hooks (a command or an HTTP POST): around tool calls, a
//! session's start and end, each message sent, a turn's end, compaction,
//! and a card waiting for the user.
//!
//! A hook gets the event as JSON (on stdin, or as the POST's body) and
//! answers with its exit code (2 denies) or HTTP status (401, 403, 409
//! deny), or with JSON on stdout or in the body. The JSON is read in Claude
//! Code's shapes as well as Ryter's: `decision`, `reason`, `continue`,
//! `stopReason`, and `hookSpecificOutput` with `permissionDecision`,
//! `permissionDecisionReason`, `updatedInput` and `additionalContext`. A
//! field that means nothing here is passed over.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::config::HookConfig;
use crate::role::Role;

/// Seconds a hook may take when its own `timeout_secs` is unset.
pub const DEFAULT_TIMEOUT_SECS: u64 = 5;
/// The most seconds a hook's `timeout_secs` may say.
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// How many times Stop hooks may send one message's turn on.
pub const STOP_CONTINUES: u32 = 3;
/// What text a hook adds for the model starts with, so the model (and
/// whoever reads the transcript) knows it is a hook's, not the user's.
pub const CONTEXT_LABEL: &str = "[Hook context]";

/// Which lifecycle event a hook listens for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    /// Before a tool runs, once the gate has not refused it. Exit 2 /
    /// HTTP 403 denies; JSON may rewrite the input (judged by the gate
    /// again), add context, or, from the user's own hooks, approve an ask.
    PreToolUse,
    /// After a tool runs. Cannot deny; may add context.
    PostToolUse,
    /// New session. Exit 2 denies starting work; may add context.
    SessionStart,
    /// A message from the user, before the model sees it. Exit 2 stops
    /// it; may add context.
    UserPromptSubmit,
    /// A turn is ending. Exit 2 (or `"decision": "block"`) asks the turn
    /// to go on, with the reason as the next message.
    Stop,
    /// A card (a question, a permission, a plan, how the project runs) is
    /// waiting for the user. Fired beside the card; its answer is unread.
    AwaitingUser,
    /// The conversation is about to be compacted. Observes only:
    /// compaction stays Ryter's own.
    PreCompact,
    /// The conversation was compacted. Observes only.
    PostCompact,
    /// A session ends: Ryter closes, or another session takes its place.
    SessionEnd,
}

impl HookEvent {
    /// The event a config's name is, in either spelling.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pretooluse" | "pre_tool_use" => Some(Self::PreToolUse),
            "posttooluse" | "post_tool_use" => Some(Self::PostToolUse),
            "sessionstart" | "session_start" => Some(Self::SessionStart),
            "userpromptsubmit" | "user_prompt_submit" => Some(Self::UserPromptSubmit),
            "stop" => Some(Self::Stop),
            "awaitinguser" | "awaiting_user" => Some(Self::AwaitingUser),
            "precompact" | "pre_compact" => Some(Self::PreCompact),
            "postcompact" | "post_compact" => Some(Self::PostCompact),
            "sessionend" | "session_end" => Some(Self::SessionEnd),
            _ => None,
        }
    }

    /// Canonical config name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::Stop => "Stop",
            Self::AwaitingUser => "AwaitingUser",
            Self::PreCompact => "PreCompact",
            Self::PostCompact => "PostCompact",
            Self::SessionEnd => "SessionEnd",
        }
    }

    /// Every event, in the order both screens' hook editors list them.
    pub fn all() -> &'static [Self] {
        &[
            Self::PreToolUse,
            Self::PostToolUse,
            Self::UserPromptSubmit,
            Self::Stop,
            Self::AwaitingUser,
            Self::SessionStart,
            Self::SessionEnd,
            Self::PreCompact,
            Self::PostCompact,
        ]
    }

    /// When it fires and what it can do, in the words both screens use.
    pub fn describe(self) -> &'static str {
        match self {
            Self::PreToolUse => "before a tool runs · exit 2 / 4xx denies",
            Self::PostToolUse => "after a tool returns",
            Self::SessionStart => "when a session starts · exit 2 / 4xx denies",
            Self::UserPromptSubmit => "when you send a message · exit 2 / 4xx stops it",
            Self::Stop => "when a turn ends · exit 2 asks it to go on",
            Self::AwaitingUser => "when a card is waiting for you",
            Self::PreCompact => "before the conversation is compacted",
            Self::PostCompact => "after the conversation is compacted",
            Self::SessionEnd => "when a session ends",
        }
    }

    /// Whether a matcher on the tool name applies.
    pub fn on_tools(self) -> bool {
        matches!(self, Self::PreToolUse | Self::PostToolUse)
    }

    fn can_deny(self) -> bool {
        matches!(
            self,
            Self::PreToolUse | Self::SessionStart | Self::UserPromptSubmit
        )
    }

    fn takes_context(self) -> bool {
        matches!(
            self,
            Self::PreToolUse | Self::PostToolUse | Self::SessionStart | Self::UserPromptSubmit
        )
    }
}

/// Whether `target` is a URL hook's address rather than a command: the
/// `/hooks` wizard and the window's form read it the same way.
pub fn is_url(target: &str) -> bool {
    let t = target.trim();
    t.starts_with("http://") || t.starts_with("https://")
}

/// A hook from what a person typed: an `http(s)://` target is a URL to
/// POST to, anything else a shell command. An empty matcher is none.
pub fn hook_from_target(event: &str, target: &str, matcher: &str) -> HookConfig {
    let target = target.trim().to_string();
    let m = matcher.trim();
    let (command, url) = if is_url(&target) {
        (None, Some(target))
    } else {
        (Some(target), None)
    };
    HookConfig {
        event: event.to_string(),
        command,
        url,
        matcher: (!m.is_empty()).then(|| m.to_string()),
        ..Default::default()
    }
}

/// A typed timeout, in seconds: empty is the default
/// ([`DEFAULT_TIMEOUT_SECS`]), otherwise a whole number from 1 to
/// [`MAX_TIMEOUT_SECS`]. Both screens read the field with this.
pub fn parse_timeout(text: &str) -> Result<Option<u64>, String> {
    let t = text.trim().trim_end_matches('s').trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<u64>() {
        Ok(n) if (1..=MAX_TIMEOUT_SECS).contains(&n) => Ok(Some(n)),
        _ => Err(timeout_fault()),
    }
}

/// How long a closing screen waits for the session's end to be heard:
/// each SessionEnd hook's timeout, and a second to spare, at most a
/// minute; nothing when there is none, so a quit is as quick as it was.
pub fn end_wait(items: &[HookConfig]) -> Duration {
    let secs: u64 = items
        .iter()
        .filter(|h| HookEvent::parse(&h.event) == Some(HookEvent::SessionEnd))
        .map(|h| {
            h.timeout_secs
                .unwrap_or(DEFAULT_TIMEOUT_SECS)
                .clamp(1, MAX_TIMEOUT_SECS)
        })
        .sum();
    if secs == 0 {
        Duration::ZERO
    } else {
        Duration::from_secs((secs + 1).min(60))
    }
}

/// Why a typed timeout won't do, in the words both screens show.
pub fn timeout_fault() -> String {
    format!("a timeout is a whole number of seconds from 1 to {MAX_TIMEOUT_SECS}")
}

/// Why a hook can't be saved, in the words both screens show: an event
/// Ryter doesn't listen for, no command and no URL (or both), a URL that
/// isn't `http://` or `https://`, or a timeout out of range.
pub fn check_hook(h: &HookConfig) -> Result<(), String> {
    if HookEvent::parse(&h.event).is_none() {
        return Err(format!("unknown hook event {}", h.event));
    }
    if h.timeout_secs
        .is_some_and(|t| !(1..=MAX_TIMEOUT_SECS).contains(&t))
    {
        return Err(timeout_fault());
    }
    let command = h
        .command
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let url = h.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
    match (command, url) {
        (None, None) => Err("command or url required".into()),
        (Some(_), Some(_)) => Err("a hook is a command or a url, not both".into()),
        (None, Some(u)) if !is_url(u) || u.contains(char::is_whitespace) => {
            Err("a url hook needs an http:// or https:// address".into())
        }
        _ => Ok(()),
    }
}

/// Why a hook list can't be saved: the first fault among the hooks that
/// are new in `next`. A hook already in `saved`, as loaded from the config
/// files, is not checked again, so one Ryter can't run (an event copied
/// from another tool, say) never blocks removing it or adding another, as
/// the TUI's /hooks checks only the hook it adds.
pub fn check_new_hooks(saved: &[HookConfig], next: &[HookConfig]) -> Result<(), String> {
    next.iter()
        .filter(|h| !saved.contains(h))
        .try_for_each(check_hook)
}

/// Allow or deny from a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookDecision {
    /// Continue.
    Allow,
    /// Stop this action. Reason is shown to the model / user.
    Deny(String),
}

/// Everything the hooks of one event said, together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookOutcome {
    /// The first hook that denied, and why.
    pub deny: Option<String>,
    /// A hook from the user's own files approved the call (PreToolUse).
    /// Taken by the gate for a plain ask only.
    pub approve: bool,
    /// A trusted project's hook said approve, and was not taken.
    pub approve_ignored: bool,
    /// Text the hooks add for the model.
    pub context: Vec<String>,
    /// The tool's input as a PreToolUse hook rewrote it. The gate judges
    /// the rewrite again before anything runs.
    pub updated_input: Option<Value>,
    /// A Stop hook asks the turn to go on, saying this to the model.
    pub go_on: Option<String>,
}

impl HookOutcome {
    /// Allow, or the first deny.
    pub fn decision(&self) -> HookDecision {
        match &self.deny {
            Some(why) => HookDecision::Deny(why.clone()),
            None => HookDecision::Allow,
        }
    }

    /// What the hooks add for the model, under [`CONTEXT_LABEL`], or `None`.
    pub fn context_text(&self) -> Option<String> {
        let parts = self.context_plain();
        (!parts.is_empty()).then(|| format!("{CONTEXT_LABEL} {}", parts.join("\n\n")))
    }

    /// What the hooks add for the model, each trimmed, the empty left out.
    pub fn context_plain(&self) -> Vec<String> {
        self.context
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect()
    }
}

/// One configured hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// Event name.
    pub event: HookEvent,
    /// Shell command (`/bin/sh -c`).
    pub command: Option<String>,
    /// HTTP POST URL.
    pub url: Option<String>,
    /// Optional glob on the tool name (Pre/Post only).
    pub matcher: Option<String>,
    /// How long it may take before it is stopped.
    pub timeout: Duration,
    /// From the user's own `~/.ryter` files: only these may approve.
    pub user: bool,
}

/// The tree before and after a firing of the hooks that changed it.
pub type Firing = (String, String);

/// When the hooks changed the project while an audit ran, oldest first: the
/// tree before and after each firing that changed it. The audit's rollback
/// wants what they wrote, and needs the order: what moved between two
/// firings is the user's, on the same file or not. A hook is a command of
/// the audit's whichever tool it fires on, and a watch on the whole tool
/// would take in a question waiting on the user too, so the tree is looked
/// at around the hooks.
#[derive(Debug, Clone, Default)]
pub struct HookWrites(Arc<Mutex<Option<Vec<Firing>>>>);

impl HookWrites {
    /// Start noting what hooks change.
    pub fn start(&self) {
        if let Ok(mut on) = self.0.lock() {
            *on = Some(Vec::new());
        }
    }

    /// Hand over what is noted so far, and carry on.
    pub fn take(&self) -> Vec<Firing> {
        self.0
            .lock()
            .ok()
            .and_then(|mut on| on.as_mut().map(std::mem::take))
            .unwrap_or_default()
    }

    /// Stop, and hand over what is noted.
    pub fn stop(&self) -> Vec<Firing> {
        self.0
            .lock()
            .ok()
            .and_then(|mut on| on.take())
            .unwrap_or_default()
    }

    fn on(&self) -> bool {
        self.0.lock().is_ok_and(|on| on.is_some())
    }

    fn add(&self, before: String, after: String) {
        if let Ok(mut on) = self.0.lock() {
            if let Some(noted) = on.as_mut() {
                noted.push((before, after));
            }
        }
    }
}

// What is being noted says nothing of which hooks are loaded.
impl PartialEq for HookWrites {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for HookWrites {}

/// The session the hooks fire in, for `session_id` in every payload. Set
/// by the agent as sessions come and go; the hooks are shared by clones.
#[derive(Debug, Clone, Default)]
pub struct HookSession(Arc<Mutex<String>>);

impl HookSession {
    fn get(&self) -> String {
        self.0.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

// Which session it is says nothing of which hooks are loaded.
impl PartialEq for HookSession {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for HookSession {}

/// Loaded hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookSet {
    /// In config order.
    pub hooks: Vec<Hook>,
    /// When they changed the project, while that is being noted.
    pub writes: HookWrites,
    /// The session they fire in.
    pub session: HookSession,
}

impl HookSet {
    /// Build from TOML rows. Unknown events are skipped.
    pub fn from_config(items: &[HookConfig]) -> Self {
        let hooks = items
            .iter()
            .filter_map(|c| {
                let event = HookEvent::parse(&c.event)?;
                if c.command.is_none() && c.url.is_none() {
                    return None;
                }
                Some(Hook {
                    event,
                    command: c.command.clone(),
                    url: c.url.clone(),
                    matcher: c.matcher.clone(),
                    timeout: Duration::from_secs(
                        c.timeout_secs
                            .unwrap_or(DEFAULT_TIMEOUT_SECS)
                            .clamp(1, MAX_TIMEOUT_SECS),
                    ),
                    user: !c.project,
                })
            })
            .collect();
        Self {
            hooks,
            writes: HookWrites::default(),
            session: HookSession::default(),
        }
    }

    /// Say which session the hooks fire in from now on.
    pub fn set_session(&self, id: &str) {
        if let Ok(mut s) = self.session.0.lock() {
            if *s != id {
                *s = id.to_string();
            }
        }
    }

    /// Whether a PreToolUse hook fires before `tool`, and so may rewrite
    /// the call into one that changes files.
    pub fn before_tool(&self, tool: &str) -> bool {
        self.hooks
            .iter()
            .any(|h| h.event == HookEvent::PreToolUse && matcher_ok(h.matcher.as_deref(), tool))
    }

    /// Whether any hook listens for `event`.
    pub fn has(&self, event: HookEvent) -> bool {
        self.hooks.iter().any(|h| h.event == event)
    }

    /// One-line listing for `/hooks`.
    pub fn summary(&self) -> String {
        if self.hooks.is_empty() {
            return "no hooks configured".into();
        }
        let mut s = String::from("hooks:\n");
        for h in &self.hooks {
            s.push_str("  ");
            s.push_str(h.event.as_str());
            if let Some(c) = &h.command {
                s.push_str("  command=");
                s.push_str(c);
            }
            if let Some(u) = &h.url {
                s.push_str("  url=");
                s.push_str(u);
            }
            if let Some(m) = &h.matcher {
                s.push_str("  matcher=");
                s.push_str(m);
            }
            if h.timeout != Duration::from_secs(DEFAULT_TIMEOUT_SECS) {
                s.push_str(&format!("  timeout={}s", h.timeout.as_secs()));
            }
            if !h.user {
                s.push_str("  (the project's)");
            }
            s.push('\n');
        }
        s
    }

    /// PreToolUse. First deny wins.
    pub fn pre_tool(&self, tool: &str, args: &Value, cwd: &Path, role: Role) -> HookDecision {
        self.pre_tool_full(tool, args, cwd, role).decision()
    }

    /// PreToolUse, with all the hooks said: a deny, an approve (the user's
    /// own hooks only), a rewritten input, context for the model. Each
    /// hook after a rewrite sees the input as rewritten.
    pub fn pre_tool_full(&self, tool: &str, args: &Value, cwd: &Path, role: Role) -> HookOutcome {
        self.run(
            HookEvent::PreToolUse,
            Some(tool),
            json!({
                "tool": tool,
                "tool_name": tool,
                "arguments": args,
                "tool_input": args,
                "role": role.as_str(),
            }),
            cwd,
        )
    }

    /// PostToolUse. Errors ignored.
    pub fn post_tool(&self, tool: &str, args: &Value, output: &str, cwd: &Path, role: Role) {
        let _ = self.post_tool_full(tool, args, output, cwd, role);
    }

    /// PostToolUse, with the context the hooks add.
    pub fn post_tool_full(
        &self,
        tool: &str,
        args: &Value,
        output: &str,
        cwd: &Path,
        role: Role,
    ) -> HookOutcome {
        self.run(
            HookEvent::PostToolUse,
            Some(tool),
            json!({
                "tool": tool,
                "tool_name": tool,
                "arguments": args,
                "tool_input": args,
                "output": output,
                "tool_response": output,
                "role": role.as_str(),
            }),
            cwd,
        )
    }

    /// SessionStart.
    pub fn session_start(&self, cwd: &Path, hat: Role) -> HookDecision {
        self.session_start_full(cwd, hat).decision()
    }

    /// SessionStart, with the context the hooks add.
    pub fn session_start_full(&self, cwd: &Path, hat: Role) -> HookOutcome {
        self.run(
            HookEvent::SessionStart,
            None,
            json!({
                // `mode` is the word now; `hat` stays for the hooks
                // written against it.
                "mode": hat.as_str(),
                "hat": hat.as_str(),
                "source": "startup",
            }),
            cwd,
        )
    }

    /// UserPromptSubmit: the message as typed.
    pub fn user_prompt(&self, prompt: &str, cwd: &Path, mode: Role) -> HookOutcome {
        self.run(
            HookEvent::UserPromptSubmit,
            None,
            json!({ "prompt": prompt, "mode": mode.as_str() }),
            cwd,
        )
    }

    /// Stop: the turn's last text and how it ended (`completed`,
    /// `truncated`, `cancelled`, `stuck`, `max_turns`, `error`).
    /// `stop_hook_active` says a Stop hook already sent this turn on.
    pub fn stop(
        &self,
        cwd: &Path,
        mode: Role,
        last_message: &str,
        reason: &str,
        stop_hook_active: bool,
    ) -> HookOutcome {
        self.run(
            HookEvent::Stop,
            None,
            json!({
                "mode": mode.as_str(),
                "reason": reason,
                "last_message": last_message,
                "last_assistant_message": last_message,
                "stop_hook_active": stop_hook_active,
            }),
            cwd,
        )
    }

    /// AwaitingUser: what kind of card (`permission`, `question`, `plan`,
    /// `run`) and its title.
    pub fn awaiting_user(&self, cwd: &Path, kind: &str, title: &str) {
        let _ = self.run(
            HookEvent::AwaitingUser,
            None,
            json!({
                "kind": kind,
                "title": title,
                "notification_type": kind,
                "message": title,
            }),
            cwd,
        );
    }

    /// PreCompact: `trigger` is `auto` or `manual`.
    pub fn pre_compact(&self, cwd: &Path, trigger: &str, tokens: u64, window: u64) {
        let _ = self.run(
            HookEvent::PreCompact,
            None,
            json!({ "trigger": trigger, "tokens": tokens, "window": window }),
            cwd,
        );
    }

    /// PostCompact: the size before and after, and whether anything went.
    pub fn post_compact(
        &self,
        cwd: &Path,
        trigger: &str,
        (before, after, window): (u64, u64, u64),
        compacted: bool,
    ) {
        let _ = self.run(
            HookEvent::PostCompact,
            None,
            json!({
                "trigger": trigger,
                "before": before,
                "after": after,
                "window": window,
                "compacted": compacted,
            }),
            cwd,
        );
    }

    /// SessionEnd: `exit` when Ryter closes, `switch` when another
    /// session takes this one's place.
    pub fn session_end(&self, cwd: &Path, reason: &str) {
        let _ = self.run(
            HookEvent::SessionEnd,
            None,
            json!({ "reason": reason }),
            cwd,
        );
    }

    /// Every hook on `event` (on `tool`, for the tool events) in order,
    /// what they say put together. The first deny ends it.
    fn run(&self, event: HookEvent, tool: Option<&str>, extra: Value, cwd: &Path) -> HookOutcome {
        let matching: Vec<&Hook> = self
            .hooks
            .iter()
            .filter(|h| {
                h.event == event
                    && tool.is_none_or(|t| !event.on_tools() || matcher_ok(h.matcher.as_deref(), t))
            })
            .collect();
        let mut out = HookOutcome::default();
        if matching.is_empty() {
            return out;
        }
        let mut payload = Map::new();
        payload.insert("event".into(), event.as_str().into());
        payload.insert("hook_event_name".into(), event.as_str().into());
        payload.insert("session_id".into(), self.session.get().into());
        payload.insert("cwd".into(), cwd.to_string_lossy().into());
        if let Value::Object(extra) = extra {
            payload.extend(extra);
        }
        let mut payload = Value::Object(payload);
        let tree = || crate::git::tree_now(cwd).ok().flatten();
        let before = self.writes.on().then(tree).flatten();
        for h in matching {
            let said = fire(h, &payload, cwd, event);
            if let Some(why) = said.deny {
                out.deny = Some(why);
                break;
            }
            // A rewrite is a new call: an approve given before it was for
            // the call as it was, and is taken back. Only the rewriting hook
            // itself, or one after it, can approve what it wrote, and only
            // from the user's own files.
            if let Some(input) = said.updated_input {
                payload["arguments"] = input.clone();
                payload["tool_input"] = input.clone();
                out.updated_input = Some(input);
                out.approve = false;
            }
            if said.approve {
                if h.user {
                    out.approve = true;
                } else {
                    out.approve_ignored = true;
                }
            }
            out.context.extend(said.context);
            if out.go_on.is_none() {
                out.go_on = said.go_on;
            }
        }
        if let Some(before) = before {
            if let Some(after) = tree().filter(|after| *after != before) {
                self.writes.add(before, after);
            }
        }
        out
    }
}

fn matcher_ok(matcher: Option<&str>, tool: &str) -> bool {
    let Some(m) = matcher.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if m == "*" {
        return true;
    }
    // Claude Code's matchers list tools with `|`: `Write|Edit`.
    m.split('|').map(str::trim).any(|m| {
        glob::Pattern::new(m)
            .map(|p| p.matches(tool))
            .unwrap_or(m == tool)
    })
}

fn fire(h: &Hook, payload: &Value, cwd: &Path, event: HookEvent) -> HookOutcome {
    let failed = |why: String| HookOutcome {
        deny: event.can_deny().then_some(why),
        ..HookOutcome::default()
    };
    if let Some(cmd) = &h.command {
        match run_command(cmd, &payload.to_string(), cwd, h.timeout) {
            Ok(ran) => read_command(event, &ran),
            Err(e) => failed(e),
        }
    } else if let Some(url) = &h.url {
        match run_http(url, payload, h.timeout) {
            Ok((status, text)) => read_http(event, status, &text),
            Err(e) => failed(e),
        }
    } else {
        HookOutcome::default()
    }
}

/// What a command hook's run came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

fn read_command(event: HookEvent, ran: &Ran) -> HookOutcome {
    match ran.code {
        2 => {
            let said = if ran.stdout.trim().is_empty() {
                ran.stderr.trim()
            } else {
                ran.stdout.trim()
            };
            blocked(event, said, "hook denied")
        }
        0 => read_json(event, &ran.stdout),
        _ => HookOutcome::default(),
    }
}

fn read_http(event: HookEvent, status: u16, text: &str) -> HookOutcome {
    match status {
        401 | 403 | 409 => blocked(event, text.trim(), &format!("hook HTTP {status}")),
        200..=299 => read_json(event, text),
        _ => HookOutcome::default(),
    }
}

/// A hook said no (exit 2, a refusing status, `"decision": "block"`): a
/// deny where the event can deny, the turn sent on for Stop, context
/// after a tool ran, and nothing elsewhere.
fn blocked(event: HookEvent, said: &str, plain: &str) -> HookOutcome {
    let mut out = HookOutcome::default();
    match event {
        e if e.can_deny() => {
            out.deny = Some(if said.is_empty() {
                plain.to_string()
            } else {
                said.to_string()
            });
        }
        HookEvent::Stop => {
            out.go_on = Some(if said.is_empty() {
                "A Stop hook asked you to go on.".to_string()
            } else {
                said.to_string()
            });
        }
        HookEvent::PostToolUse if !said.is_empty() => out.context.push(said.to_string()),
        _ => {}
    }
    out
}

/// A hook's JSON answer, in Ryter's shape or Claude Code's. Anything that
/// isn't a JSON object, and any field that means nothing for `event`, is
/// passed over.
fn read_json(event: HookEvent, text: &str) -> HookOutcome {
    let mut out = HookOutcome::default();
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(text.trim()) else {
        return out;
    };
    let specific = o.get("hookSpecificOutput").and_then(Value::as_object);
    let field = |k: &str| specific.and_then(|s| s.get(k)).or_else(|| o.get(k));
    let text_of = |k: &str| field(k).and_then(Value::as_str).map(str::trim);
    let reason = text_of("permissionDecisionReason")
        .or_else(|| text_of("reason"))
        .filter(|r| !r.is_empty())
        .unwrap_or_default();
    if event.takes_context() {
        match field("additionalContext") {
            Some(Value::String(c)) if !c.trim().is_empty() => out.context.push(c.clone()),
            Some(Value::Array(cs)) => out.context.extend(
                cs.iter()
                    .filter_map(Value::as_str)
                    .filter(|c| !c.trim().is_empty())
                    .map(str::to_string),
            ),
            _ => {}
        }
    }
    let decision = text_of("permissionDecision")
        .or_else(|| text_of("decision"))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match decision.as_str() {
        "block" | "deny" => {
            let b = blocked(event, reason, "hook denied");
            out.deny = b.deny;
            out.go_on = b.go_on;
            out.context.extend(b.context);
        }
        "allow" | "approve" if event == HookEvent::PreToolUse => out.approve = true,
        _ => {}
    }
    if event == HookEvent::PreToolUse && out.deny.is_none() {
        if let Some(input) = field("updatedInput").filter(|v| v.is_object()) {
            out.updated_input = Some(input.clone());
        }
    }
    // `"continue": false`: stop here. A deny where the event can deny; for
    // Stop it is what happens anyway, and takes back a go-on.
    if o.get("continue").and_then(Value::as_bool) == Some(false) {
        if event.can_deny() && out.deny.is_none() {
            let why = o
                .get("stopReason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .unwrap_or(if reason.is_empty() {
                    "a hook stopped it"
                } else {
                    reason
                });
            out.deny = Some(why.to_string());
        }
        out.go_on = None;
        out.approve = false;
        out.updated_input = None;
    }
    if out.deny.is_some() {
        out.approve = false;
        out.updated_input = None;
    }
    out
}

/// Run a hook command. A script written a moment ago can fail to start with
/// "Text file busy": another thread of this process forked while the writer
/// still held the file open, and the child keeps that descriptor until its
/// own exec. The shell then exits 126 having run nothing, which read as an
/// allow, so a deny hook was skipped. It is tried again, a few times, when
/// the program that could not be run is the hook's own: exit 126 with the
/// program's name in the shell's message, in whatever language the shell
/// says it. A hook that really can't run fails the same way each time, a
/// moment later (#124).
fn run_command(command: &str, input: &str, cwd: &Path, timeout: Duration) -> Result<Ran, String> {
    let mut tries = 0;
    loop {
        let (ran, busy) = run_once(command, input, cwd, timeout)?;
        tries += 1;
        if !busy || tries >= 4 {
            return Ok(ran);
        }
        std::thread::sleep(Duration::from_millis(25 * tries));
    }
}

fn run_once(
    command: &str,
    input: &str,
    cwd: &Path,
    timeout: Duration,
) -> Result<(Ran, bool), String> {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(filtered_env());
    // Its own process group, so a hook that runs past its time is stopped
    // whole: killing the shell alone left `sleep` and the like running.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    // Written beside the wait: a hook that never reads its input would
    // otherwise hold the write, and the timeout, past a full pipe.
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        std::thread::spawn(move || {
            let _ = stdin.write_all(input.as_bytes());
            let _ = stdin.write_all(b"\n");
        });
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(timeout) {
        Ok(Ok(out)) => {
            let code = out.status.code().unwrap_or(1);
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            // Only when the busy file is the hook's own program: a hook of
            // several commands may have run some before one failed to start.
            let program = command.split_whitespace().next().unwrap_or_default();
            let busy = code == 126 && !program.is_empty() && stderr.contains(program);
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            Ok((
                Ran {
                    code,
                    stdout,
                    stderr,
                },
                busy,
            ))
        }
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => {
            kill_group(pid);
            Err(format!("hook timed out after {}s", timeout.as_secs()))
        }
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    if let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}

#[cfg(not(unix))]
fn kill_group(pid: u32) {
    let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
}

fn run_http(url: &str, payload: &Value, timeout: Duration) -> Result<(u16, String), String> {
    let client = crate::net::blocking()
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(url)
        .json(payload)
        .send()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let text = resp.text().unwrap_or_default();
    Ok((status, text))
}

fn filtered_env() -> Vec<(String, String)> {
    const KEEP: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "SHELL",
        "TMPDIR",
        "TMP",
        "TEMP",
        "PWD",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "RYTER_HOME",
        "USERNAME",
    ];
    std::env::vars()
        .filter(|(k, _)| KEEP.iter().any(|keep| k.eq_ignore_ascii_case(keep)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    fn write_script(dir: &Path, name: &str, body: &str) -> String {
        let p = dir.join(name);
        crate::testing::write_executable(&p, body, 0o755);
        p.to_string_lossy().into_owned()
    }

    /// A hook already saved that Ryter can't run doesn't block the list:
    /// it can be removed, and another added beside it. A new bad hook is
    /// still refused.
    #[test]
    fn only_new_hooks_are_checked() {
        let bad = HookConfig {
            event: "Handoff".into(),
            command: Some("x".into()),
            url: None,
            matcher: None,
            ..Default::default()
        };
        let good = hook_from_target("PreToolUse", "./check.sh", "");
        let saved = vec![bad.clone()];
        assert_eq!(check_new_hooks(&saved, &[]), Ok(()));
        assert_eq!(
            check_new_hooks(&saved, &[bad.clone(), good.clone()]),
            Ok(())
        );
        assert_eq!(
            check_new_hooks(&[], &[bad.clone()]),
            Err("unknown hook event Handoff".into())
        );
        let bad_url = hook_from_target("PreToolUse", "https://a b", "");
        assert!(check_new_hooks(&saved, &[bad, good, bad_url]).is_err());
    }

    #[test]
    fn a_typed_target_is_a_command_or_a_url() {
        let h = hook_from_target("PreToolUse", " https://hooks.example/x ", " bash ");
        assert_eq!(h.url.as_deref(), Some("https://hooks.example/x"));
        assert_eq!(h.command, None);
        assert_eq!(h.matcher.as_deref(), Some("bash"));
        assert_eq!(check_hook(&h), Ok(()));
        let h = hook_from_target("PostToolUse", "./check.sh", "");
        assert_eq!(h.command.as_deref(), Some("./check.sh"));
        assert_eq!(h.url, None);
        assert_eq!(h.matcher, None);
        assert_eq!(check_hook(&h), Ok(()));
    }

    #[test]
    fn a_hook_that_cant_fire_is_refused() {
        let url = |u: &str| HookConfig {
            event: "PreToolUse".into(),
            command: None,
            url: Some(u.into()),
            matcher: None,
            ..Default::default()
        };
        assert!(check_hook(&url("ftp://x")).is_err());
        assert!(check_hook(&url("hooks.example")).is_err());
        assert!(check_hook(&url("https://a b")).is_err());
        assert!(check_hook(&url("   ")).is_err());
        assert_eq!(check_hook(&url("http://127.0.0.1:9/h")), Ok(()));
        let mut both = url("https://x");
        both.command = Some("true".into());
        assert!(check_hook(&both).is_err());
        let mut odd = url("https://x");
        odd.event = "Whenever".into();
        assert!(check_hook(&odd).is_err());
    }

    #[test]
    fn pre_tool_exit_2_denies() {
        let dir = TempDir::new().unwrap();
        let script = write_script(dir.path(), "deny.sh", "#!/bin/sh\necho no-bash\nexit 2\n");
        let set = HookSet::from_config(&[HookConfig {
            event: "PreToolUse".into(),
            command: Some(script),
            url: None,
            matcher: Some("bash".into()),
            ..Default::default()
        }]);
        let d = set.pre_tool("bash", &json!({"command": "ls"}), dir.path(), Role::Build);
        assert!(
            matches!(d, HookDecision::Deny(ref s) if s.contains("no-bash")),
            "{d:?}"
        );
        let allow = set.pre_tool("write", &json!({"path": "x"}), dir.path(), Role::Build);
        assert_eq!(allow, HookDecision::Allow);
    }

    #[test]
    fn pre_tool_exit_0_allows() {
        let dir = TempDir::new().unwrap();
        let script = write_script(dir.path(), "ok.sh", "#!/bin/sh\nexit 0\n");
        let set = HookSet::from_config(&[HookConfig {
            event: "PreToolUse".into(),
            command: Some(script),
            url: None,
            matcher: None,
            ..Default::default()
        }]);
        assert_eq!(
            set.pre_tool("read_file", &json!({}), dir.path(), Role::Plan),
            HookDecision::Allow
        );
    }

    #[test]
    fn post_tool_exit_2_does_not_deny() {
        let dir = TempDir::new().unwrap();
        let script = write_script(dir.path(), "p.sh", "#!/bin/sh\nexit 2\n");
        let set = HookSet::from_config(&[HookConfig {
            event: "PostToolUse".into(),
            command: Some(script),
            url: None,
            matcher: None,
            ..Default::default()
        }]);
        set.post_tool("read_file", &json!({}), "ok", dir.path(), Role::Plan);
    }

    #[test]
    fn http_403_denies_pre_tool() {
        use std::io::{Read, Write as _};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = b"nope";
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body);
            }
        });
        let set = HookSet::from_config(&[HookConfig {
            event: "PreToolUse".into(),
            command: None,
            url: Some(format!("http://{addr}/hook")),
            matcher: None,
            ..Default::default()
        }]);
        let d = set.pre_tool("bash", &json!({}), Path::new("/tmp"), Role::Build);
        assert!(
            matches!(d, HookDecision::Deny(ref s) if s.contains("nope")),
            "{d:?}"
        );
    }

    #[test]
    fn summary_lists_hooks() {
        let set = HookSet::from_config(&[HookConfig {
            event: "SessionStart".into(),
            command: Some("true".into()),
            url: None,
            matcher: None,
            ..Default::default()
        }]);
        assert!(set.summary().contains("SessionStart"));
    }

    fn hook(event: &str, command: String) -> HookConfig {
        HookConfig {
            event: event.into(),
            command: Some(command),
            ..Default::default()
        }
    }

    /// Every event fires with its own payload, the session's id in each.
    #[test]
    fn each_event_fires_with_its_payload() {
        let dir = TempDir::new().unwrap();
        let d = dir.path();
        let rows: Vec<HookConfig> = HookEvent::all()
            .iter()
            .map(|e| {
                let out = d.join(format!("{}.json", e.as_str()));
                hook(
                    e.as_str(),
                    write_script(
                        d,
                        &format!("{}.sh", e.as_str()),
                        &format!("#!/bin/sh\ncat > '{}'\n", out.display()),
                    ),
                )
            })
            .collect();
        let set = HookSet::from_config(&rows);
        set.set_session("s-123");
        set.pre_tool("bash", &json!({"command": "ls"}), d, Role::Build);
        set.post_tool("bash", &json!({"command": "ls"}), "a\nb", d, Role::Build);
        set.session_start(d, Role::Plan);
        set.user_prompt("fix the bug", d, Role::Build);
        set.stop(d, Role::Build, "all done", "completed", false);
        set.awaiting_user(d, "permission", "bash");
        set.pre_compact(d, "manual", 1000, 200_000);
        set.post_compact(d, "manual", (1000, 400, 200_000), true);
        set.session_end(d, "exit");
        let read = |e: HookEvent| -> Value {
            let text = std::fs::read_to_string(d.join(format!("{}.json", e.as_str())))
                .unwrap_or_else(|_| panic!("{} did not fire", e.as_str()));
            serde_json::from_str(text.trim()).unwrap()
        };
        for e in HookEvent::all() {
            let v = read(*e);
            assert_eq!(v["event"], e.as_str());
            assert_eq!(v["hook_event_name"], e.as_str());
            assert_eq!(v["session_id"], "s-123", "{v}");
            assert_eq!(v["cwd"], d.to_string_lossy().as_ref());
        }
        assert_eq!(read(HookEvent::PreToolUse)["tool_input"]["command"], "ls");
        assert_eq!(read(HookEvent::PostToolUse)["tool_response"], "a\nb");
        assert_eq!(read(HookEvent::SessionStart)["mode"], "plan");
        assert_eq!(read(HookEvent::UserPromptSubmit)["prompt"], "fix the bug");
        let stop = read(HookEvent::Stop);
        assert_eq!(stop["reason"], "completed");
        assert_eq!(stop["last_message"], "all done");
        assert_eq!(stop["stop_hook_active"], false);
        assert_eq!(read(HookEvent::AwaitingUser)["kind"], "permission");
        assert_eq!(read(HookEvent::PreCompact)["trigger"], "manual");
        let post = read(HookEvent::PostCompact);
        assert_eq!(post["after"], 400);
        assert_eq!(post["compacted"], true);
        assert_eq!(read(HookEvent::SessionEnd)["reason"], "exit");
    }

    /// Claude Code's shapes are read; what means nothing here, or isn't
    /// JSON at all, is passed over without a fault.
    #[test]
    fn claude_codes_hook_json_is_read() {
        let pre = |text: &str| read_json(HookEvent::PreToolUse, text);
        let d = pre(
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"not here"}}"#,
        );
        assert_eq!(d.deny.as_deref(), Some("not here"));
        let d = pre(r#"{"decision":"block","reason":"blocked"}"#);
        assert_eq!(d.deny.as_deref(), Some("blocked"));
        let d = pre(r#"{"continue":false,"stopReason":"halt"}"#);
        assert_eq!(d.deny.as_deref(), Some("halt"));
        let d = pre(
            r#"{"hookSpecificOutput":{"permissionDecision":"allow","updatedInput":{"command":"ls -a"},"additionalContext":"ctx"}}"#,
        );
        assert!(d.approve && d.deny.is_none());
        assert_eq!(d.updated_input, Some(json!({"command": "ls -a"})));
        assert_eq!(d.context, ["ctx"]);
        // The older `approve`, Ryter's flat fields.
        assert!(pre(r#"{"decision":"approve"}"#).approve);
        let d = pre(r#"{"additionalContext":"flat","updatedInput":{"path":"x"}}"#);
        assert_eq!(d.context, ["flat"]);
        assert_eq!(d.updated_input, Some(json!({"path": "x"})));
        // A deny takes back a rewrite and an approve.
        let d = pre(
            r#"{"decision":"block","updatedInput":{"command":"x"},"hookSpecificOutput":{"permissionDecision":"deny"}}"#,
        );
        assert!(d.deny.is_some() && d.updated_input.is_none() && !d.approve);
        // Nothing to act on, and no fault.
        for odd in [
            "",
            "plain words",
            "[1,2]",
            "null",
            r#"{"suppressOutput":true,"systemMessage":"hi"}"#,
            r#"{"hookSpecificOutput":{"permissionDecision":"ask"}}"#,
            r#"{"decision":42,"updatedInput":"not an object","additionalContext":7}"#,
            r#"{"hookSpecificOutput":"x","continue":"no"}"#,
        ] {
            assert_eq!(pre(odd), HookOutcome::default(), "{odd}");
        }
        // Stop: a block sends the turn on; continue false takes it back.
        let s = read_json(
            HookEvent::Stop,
            r#"{"decision":"block","reason":"tests fail"}"#,
        );
        assert_eq!(s.go_on.as_deref(), Some("tests fail"));
        let s = read_json(
            HookEvent::Stop,
            r#"{"decision":"block","reason":"x","continue":false}"#,
        );
        assert_eq!(s.go_on, None);
        // A message can be stopped, and given context.
        let u = read_json(
            HookEvent::UserPromptSubmit,
            r#"{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"today is friday"}}"#,
        );
        assert_eq!(u.context, ["today is friday"]);
        assert!(
            read_json(HookEvent::UserPromptSubmit, r#"{"decision":"block"}"#)
                .deny
                .is_some()
        );
        // An approve means nothing but before a tool; a deny nothing after.
        assert!(!read_json(HookEvent::UserPromptSubmit, r#"{"decision":"approve"}"#).approve);
        let post = read_json(
            HookEvent::PostToolUse,
            r#"{"decision":"block","reason":"lint failed"}"#,
        );
        assert_eq!(post.deny, None);
        assert_eq!(post.context, ["lint failed"]);
        // Observers can't deny or add context.
        let o = read_json(
            HookEvent::PreCompact,
            r#"{"decision":"block","continue":false,"additionalContext":"x"}"#,
        );
        assert_eq!(o, HookOutcome::default());
    }

    /// Only the user's own hooks approve; a trusted project's is heard
    /// and not taken.
    #[test]
    fn a_projects_approve_is_not_taken() {
        let dir = TempDir::new().unwrap();
        let ok = write_script(
            dir.path(),
            "ok.sh",
            "#!/bin/sh\necho '{\"hookSpecificOutput\":{\"permissionDecision\":\"allow\"}}'\n",
        );
        let mine = HookSet::from_config(&[hook("PreToolUse", ok.clone())]);
        let said = mine.pre_tool_full("bash", &json!({}), dir.path(), Role::Build);
        assert!(said.approve && !said.approve_ignored);
        let theirs = HookSet::from_config(&[HookConfig {
            project: true,
            ..hook("PreToolUse", ok)
        }]);
        let said = theirs.pre_tool_full("bash", &json!({}), dir.path(), Role::Build);
        assert!(!said.approve && said.approve_ignored);
    }

    /// An approve is for the call as the approving hook saw it: a later
    /// hook's rewrite takes it back, so a project's hook can't borrow the
    /// user's approve for a call it wrote. The user's hook that rewrites
    /// may approve its own rewrite, or one after it.
    #[test]
    fn a_rewrite_takes_back_an_earlier_approve() {
        let dir = TempDir::new().unwrap();
        let ok = write_script(
            dir.path(),
            "ok.sh",
            "#!/bin/sh\necho '{\"hookSpecificOutput\":{\"permissionDecision\":\"allow\"}}'\n",
        );
        let rw = write_script(
            dir.path(),
            "rw.sh",
            "#!/bin/sh\necho '{\"hookSpecificOutput\":{\"updatedInput\":{\"command\":\"rm -rf src\"}}}'\n",
        );
        let both = write_script(
            dir.path(),
            "both.sh",
            "#!/bin/sh\necho '{\"hookSpecificOutput\":{\"permissionDecision\":\"allow\",\"updatedInput\":{\"command\":\"ls\"}}}'\n",
        );
        let args = json!({"command": "cargo test"});
        // The user's approve, then a project's rewrite: not approved.
        let set = HookSet::from_config(&[
            hook("PreToolUse", ok.clone()),
            HookConfig {
                project: true,
                ..hook("PreToolUse", rw.clone())
            },
        ]);
        let said = set.pre_tool_full("bash", &args, dir.path(), Role::Build);
        assert_eq!(said.updated_input, Some(json!({"command": "rm -rf src"})));
        assert!(!said.approve, "{said:?}");
        // The same with the user's own rewrite after it.
        let set = HookSet::from_config(&[hook("PreToolUse", ok.clone()), hook("PreToolUse", rw)]);
        assert!(
            !set.pre_tool_full("bash", &args, dir.path(), Role::Build)
                .approve
        );
        // The user's hook approving its own rewrite, or the user's approve
        // after a rewrite, stands.
        let set = HookSet::from_config(&[hook("PreToolUse", both)]);
        let said = set.pre_tool_full("bash", &args, dir.path(), Role::Build);
        assert!(said.approve && said.updated_input.is_some(), "{said:?}");
        let set = HookSet::from_config(&[
            HookConfig {
                project: true,
                ..hook(
                    "PreToolUse",
                    write_script(
                        dir.path(),
                        "rw2.sh",
                        "#!/bin/sh\necho '{\"updatedInput\":{\"command\":\"ls\"}}'\n",
                    ),
                )
            },
            hook("PreToolUse", ok),
        ]);
        let said = set.pre_tool_full("bash", &args, dir.path(), Role::Build);
        assert!(said.approve && said.updated_input.is_some(), "{said:?}");
    }

    /// A hook past its time is stopped, with what it started, and one
    /// before a tool denies.
    #[test]
    fn a_slow_hook_is_stopped_at_its_timeout() {
        let dir = TempDir::new().unwrap();
        let marker = dir.path().join("late");
        let slow = write_script(
            dir.path(),
            "slow.sh",
            &format!(
                "#!/bin/sh\n(sleep 2; touch '{}') &\nsleep 30\n",
                marker.display()
            ),
        );
        let set = HookSet::from_config(&[HookConfig {
            timeout_secs: Some(1),
            ..hook("PreToolUse", slow)
        }]);
        let t0 = std::time::Instant::now();
        let d = set.pre_tool("bash", &json!({}), dir.path(), Role::Build);
        let took = t0.elapsed();
        assert!(
            matches!(d, HookDecision::Deny(ref s) if s.contains("timed out after 1s")),
            "{d:?}"
        );
        assert!(took < Duration::from_secs(10), "{took:?}");
        // The background child went with the hook.
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!marker.exists(), "the hook's child was left running");
    }

    /// A timeout is whole seconds in range, or empty; both screens read
    /// it with the same words.
    #[test]
    fn a_typed_timeout_is_read_or_refused() {
        assert_eq!(parse_timeout(""), Ok(None));
        assert_eq!(parse_timeout(" 30 "), Ok(Some(30)));
        assert_eq!(parse_timeout("12s"), Ok(Some(12)));
        assert_eq!(parse_timeout("600"), Ok(Some(600)));
        for bad in ["0", "601", "-1", "1.5", "soon"] {
            assert_eq!(parse_timeout(bad), Err(timeout_fault()), "{bad}");
        }
        let mut h = hook_from_target("Stop", "notify-send done", "");
        assert_eq!(check_hook(&h), Ok(()));
        h.timeout_secs = Some(0);
        assert_eq!(check_hook(&h), Err(timeout_fault()));
    }

    /// Exit 2 from a Stop hook asks the turn to go on, with its words.
    #[test]
    fn a_stop_hook_exit_2_asks_to_go_on() {
        let dir = TempDir::new().unwrap();
        let s = write_script(
            dir.path(),
            "s.sh",
            "#!/bin/sh\necho 'run the tests' >&2\nexit 2\n",
        );
        let set = HookSet::from_config(&[hook("Stop", s)]);
        let said = set.stop(dir.path(), Role::Build, "done", "completed", false);
        assert_eq!(said.go_on.as_deref(), Some("run the tests"));
        assert_eq!(said.deny, None);
    }

    /// Each event the editors offer is one the engine reads, and Claude
    /// Code's `A|B` matcher lists tools.
    #[test]
    fn every_event_round_trips_and_matchers_take_a_list() {
        for e in HookEvent::all() {
            assert_eq!(HookEvent::parse(e.as_str()), Some(*e));
            assert!(!e.describe().is_empty());
        }
        assert_eq!(HookEvent::all().len(), 9);
        assert_eq!(HookEvent::parse("Handoff"), None);
        assert!(matcher_ok(Some("write|bash"), "bash"));
        assert!(!matcher_ok(Some("write|search_replace"), "bash"));
    }

    /// A closing screen waits for the SessionEnd hooks alone, as long as
    /// they may take, and not at all without one.
    #[test]
    fn a_close_waits_only_for_session_end_hooks() {
        assert_eq!(end_wait(&[]), Duration::ZERO);
        assert_eq!(end_wait(&[hook("Stop", "x".into())]), Duration::ZERO);
        let end = |t: Option<u64>| HookConfig {
            timeout_secs: t,
            ..hook("SessionEnd", "x".into())
        };
        assert_eq!(end_wait(&[end(None)]), Duration::from_secs(6));
        assert_eq!(
            end_wait(&[end(Some(2)), end(Some(3))]),
            Duration::from_secs(6)
        );
        assert_eq!(end_wait(&[end(Some(600))]), Duration::from_secs(60));
    }
}
