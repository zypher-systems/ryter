//! The session thread: the window's counterpart of the TUI's loop. It starts
//! the session through `ryter-app` as the TUI does, hands the window every
//! event the worker sends, puts each question the gate asks on a card, and
//! turns the window's requests into the worker's [`Work`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

#[path = "settings.rs"]
mod settings;

use ryter_app::{Engine, Prepared, Slash, StartOpts, Work};
use ryter_core::config::{self, Config};
use ryter_core::user_io::{PlanAnswer, UserRequest};
use ryter_core::{AgentEvent, Permission, Role};

/// The page's first picture: where it is, what runs, what came before.
pub const INIT_EVENT: &str = "init";
/// One event from the worker, as the session writes it.
pub const AGENT_EVENT: &str = "agent";
/// A question for the person: a permission, a plan, a run file, a question,
/// a password.
pub const ASK_EVENT: &str = "ask";
/// A card was answered, or the turn it belonged to ended.
pub const ASK_DONE_EVENT: &str = "ask_done";
/// The files that differ from the last commit.
pub const CHANGES_EVENT: &str = "changes";
/// The project's sessions, newest first.
pub const SESSIONS_EVENT: &str = "sessions";
/// A saved conversation, to show before its next turn.
pub const HISTORY_EVENT: &str = "history";
/// A line for the person: what the window could not do, and why.
pub const NOTICE_EVENT: &str = "notice";
/// The Changes view: the files a scope changed, each with its diff.
pub const CHANGES_VIEW_EVENT: &str = "changes_view";
/// A saved tool output's text, for the read-only viewer, or why not.
pub const SAVED_OUTPUT_EVENT: &str = "saved_output";

/// A file the system prompt holds, for the read-only viewer, or why not.
pub const PROMPT_FILE_EVENT: &str = "prompt_file";
/// The commit panel: the files to commit and the receipt's line.
pub const COMMIT_VIEW_EVENT: &str = "commit_view";
/// The model each mode runs on, after any change to one of them.
pub const MODELS_EVENT: &str = "models";
/// A user command or skill was sent: the line to show as the user's
/// message (`/tidy x`), and whether it steers a running turn.
pub const SENT_EVENT: &str = "sent";
/// A line for the chat, as the TUI's system and warning lines: `text`,
/// and `level` (`warn`, or none).
pub const SAY_EVENT: &str = "say";
/// The palette's rows for your commands and skills (ryter-app's
/// `slash::entries`).
pub const SLASH_EVENT: &str = "slash";
/// The project files that match an `@` mention being typed (#219).
pub const MENTIONS_EVENT: &str = "mentions";

/// What the window asks of the session.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// The page loaded (or reloaded): send it everything again.
    Hello,
    /// A message: a new turn, or, while one runs, a steer for its next
    /// round.
    Send(String),
    /// Send the palette its rows for your commands and skills.
    SlashList,
    /// Stop the running turn.
    Stop,
    /// Start a new session.
    NewSession,
    /// Open a saved session by id.
    Resume(String),
    /// Put on plan or build, and set auto.
    SetMode { mode: String, auto: bool },
    /// Answer card `id`. What the answer holds depends on the card.
    Answer { id: u64, answer: Value },
    /// Put back the last build turn's files; `force` goes over the
    /// user's later edits to them.
    Undo { force: bool },
    /// Run on another model.
    Model { connection: String, model: String },
    /// Trust this project's `.ryter/` settings.
    Trust,
    /// Set the session's title.
    Rename(String),
    /// Delete a saved session.
    DeleteSession(String),
    /// Reverse the last undo; `force` as for `Undo`.
    Redo { force: bool },
    /// Shrink the transcript now.
    Compact,
    /// Ask for the context gauge, with what fills it.
    Context,
    /// `ask`, `always` or `yolo`, for this session.
    SetTools(String),
    /// Stop the product Ryter started, with the project's stop command.
    StopProduct,
    /// Show what changed: `turn` (since the last build turn's checkpoint) or
    /// `uncommitted` (since the last commit).
    ChangesView(String),
    /// Show a tool output saved whole (#220): only a file in this
    /// session's own `out/` folder is read.
    SavedOutput(String),
    /// Show a file the system prompt holds, opened from the Context
    /// sheet: only a file the last context event named is read.
    PromptFile(String),
    /// Put one file back as `base` had it.
    Revert { base: String, path: String },
    /// Put one change of a file back.
    RevertHunk {
        base: String,
        path: String,
        hunk: usize,
    },
    /// Open the commit panel.
    CommitOpen,
    /// Draft a message for these paths.
    DraftCommit(Vec<String>),
    /// Commit these paths with this message, and the receipt when asked.
    Commit {
        paths: Vec<String>,
        message: String,
        receipt: bool,
    },
    /// A change from the settings sheet: `{"do": ..., ...}`.
    Settings(Value),
    /// The project files for an `@` mention being typed: what follows `@`.
    Mentions(String),
    /// The window is closing.
    Quit,
}

/// A question waiting on the person, and where its answer goes.
enum Pending {
    Permission(mpsc::Sender<Permission>),
    Plan(mpsc::Sender<PlanAnswer>),
    Question(mpsc::Sender<String>),
    Password(mpsc::Sender<Option<(String, bool)>>),
}

/// The session, and what the window was last told.
struct Session {
    engine: Engine,
    cfg: Config,
    cwd: PathBuf,
    home: PathBuf,
    connection: String,
    model: String,
    mode: Role,
    auto: bool,
    busy: bool,
    session_id: String,
    session_title: String,
    trust_needed: bool,
    warnings: Vec<String>,
    history: Vec<Value>,
    /// What the session had cost when `log` began: its saved total on
    /// resume and at startup, nothing for a new one. A reloaded page adds
    /// the log's spend events to it.
    spend: ryter_app::saved::Spend,
    /// Every event since the session (or the window) started: what a
    /// reloaded page is sent again.
    log: Vec<Value>,
    pending: HashMap<u64, Pending>,
    /// Cards on screen, as sent: a reloaded page shows them again.
    open: Vec<(u64, Value)>,
    next: u64,
    /// The inbound MCP socket, removed at exit.
    socket: Option<PathBuf>,
    /// The TCP address inbound MCP listens on, when it does.
    tcp: Option<String>,
    /// Each outbound MCP server's state, as the engine last told it.
    mcp_status: Vec<ryter_core::McpServerStatus>,
    /// The newest undo checkpoint: what "since the last turn" compares with.
    checkpoint: Option<String>,
    /// What the system prompt held at the last context event: the only
    /// files the Context sheet's viewer reads.
    ctx_parts: Vec<ryter_core::event::ContextPart>,
    /// The latest test result, for a commit's receipt.
    tests: ryter_app::TestsSeen,
    /// Each tool call's name, by id, for reading its result.
    tool_names: HashMap<String, String>,
    /// The tools mode this session runs in.
    tools_mode: String,
    /// Whether the project's `.ryter/` is trusted.
    trusted: bool,
    /// A benchmark run in progress: what stops it.
    bench: std::sync::Arc<std::sync::Mutex<Option<ryter_bench::Cancel>>>,
    /// The project's files for `@` mentions, walked on a thread of its own
    /// when first asked for, so a Stop or a Send never waits behind a walk.
    mention_index: ryter_core::mention::FileIndex,
    /// The last `@` query answered while a walk ran, and the index's count
    /// of ended walks then: it is answered again when a walk ends.
    mention_waiting: Option<(String, u64)>,
}

/// Whether a product Ryter started is running: the window asks before it
/// closes, as the TUI does before it quits.
pub static PRODUCT_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Start the session for `dir` (the working directory when `None`) and run
/// its thread until the window closes.
pub fn spawn(
    dir: Option<PathBuf>,
    resume: bool,
    choose: bool,
    app: AppHandle,
    cmds: Receiver<Cmd>,
) {
    thread::spawn(move || {
        if choose {
            // No session: the page shows the chooser, and a chosen project
            // opens in a window of its own.
            let chooser = json!({ "chooser": true, "version": env!("CARGO_PKG_VERSION") });
            let _ = app.emit(INIT_EVENT, &chooser);
            while let Ok(c) = cmds.recv() {
                match c {
                    Cmd::Quit => break,
                    _ => {
                        let _ = app.emit(INIT_EVENT, &chooser);
                    }
                }
            }
            return;
        }
        let started = (|| {
            if let Some(d) = &dir {
                std::env::set_current_dir(d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            let opts = StartOpts {
                session: resume.then(|| "latest".to_string()),
                ..StartOpts::default()
            };
            let prepared = ryter_app::prepare(&opts).map_err(|e| e.to_string())?;
            // The log (0.68.0), in ~/.ryter/logs: off unless a level is set.
            ryter_app::diag::start(&prepared.home, &prepared.cfg, "window");
            Ok::<_, String>(start(prepared, opts))
        })();
        match started {
            Ok(mut s) => run(&mut s, &app, &cmds),
            Err(e) => {
                // Nothing to drive: say why on every hello until the
                // window closes.
                let failed = json!({ "error": e });
                let _ = app.emit(INIT_EVENT, &failed);
                while let Ok(c) = cmds.recv() {
                    match c {
                        Cmd::Quit => break,
                        _ => {
                            let _ = app.emit(INIT_EVENT, &failed);
                        }
                    }
                }
            }
        }
    });
}

fn start(p: Prepared, opts: StartOpts) -> Session {
    let Prepared {
        cwd,
        home,
        trusted,
        cfg,
        conn_name,
        model,
        conn,
        profile,
        session,
        resumed,
        start,
        key,
        any_key,
        ..
    } = p;
    let mut warnings = cfg.warnings.clone();
    if key.is_none() {
        warnings.push(if any_key {
            format!("No API key for {conn_name}: add one in Settings, or pick a model whose connection has one.")
        } else {
            "No API key yet: add one in Settings, under Connections.".to_string()
        });
    }
    let mode = start.map_or_else(
        || session.meta.mode.map_or(Role::Build, Role::hat),
        |(r, _)| r,
    );
    let auto = session.meta.auto;
    let history = if resumed {
        history_of(&session.dir.join("transcript.jsonl"))
    } else {
        Vec::new()
    };
    let spend = ryter_app::saved::spend(&session.meta);
    let session_id = session.meta.id.to_string();
    settings::seen(settings::Seen {
        home: home.clone(),
        cwd: cwd.clone(),
        trusted,
        session_id: session_id.clone(),
    });
    let session_title = session.meta.title.clone();
    let trust_needed = config::asks_for_trust(&cwd, cfg.features.claude) && !trusted;
    let engine = ryter_app::spawn(ryter_app::Spawn {
        cfg: &cfg,
        opts: &opts,
        conn,
        key,
        session,
        cwd: cwd.clone(),
        home: home.clone(),
        trusted,
        conn_name: conn_name.clone(),
        model: model.clone(),
        profile,
    });
    let tools_mode = ryter_app::start_tools_mode(&opts, &cfg)
        .as_str()
        .to_string();
    // Inbound MCP, as the TUI starts it: another agent can prompt this
    // session, and what it asks shows in the window.
    let tokens: Vec<String> = config::list_mcp_tokens(&home).into_values().collect();
    let host: std::sync::Arc<dyn ryter_core::InboundHost> = engine.host.clone();
    let listening = ryter_app::start_inbound(&cfg, &home, tokens, host);
    // The context gauge from the first frame, not after the first turn.
    let _ = engine.work.send(Work::Context);
    warnings.extend(listening.warnings);
    Session {
        engine,
        cfg,
        cwd,
        home,
        connection: conn_name,
        model,
        mode,
        auto,
        busy: false,
        session_id,
        session_title,
        trust_needed,
        warnings,
        history,
        spend,
        log: Vec::new(),
        pending: HashMap::new(),
        open: Vec::new(),
        next: 1,
        socket: listening.socket,
        tcp: listening.tcp,
        mcp_status: Vec::new(),
        checkpoint: None,
        ctx_parts: Vec::new(),
        tests: ryter_app::TestsSeen::default(),
        tool_names: HashMap::new(),
        tools_mode,
        trusted,
        bench: Default::default(),
        mention_index: ryter_core::mention::FileIndex::new(),
        mention_waiting: None,
    }
}

fn run(s: &mut Session, app: &AppHandle, cmds: &Receiver<Cmd>) {
    send_init(s, app);
    // A debug build's crash on purpose (`RYTER_TEST_PANIC=1`): the crash
    // file is written; the session's thread ends.
    ryter_app::diag::forced_panic();
    loop {
        // The worker's events first, so a card never comes before the tool
        // row it belongs to.
        while let Ok(ev) = s.engine.events.try_recv() {
            ryter_app::diag::note_event(&ev);
            on_event(s, app, ev);
        }
        while let Ok(req) = s.engine.prompts.try_recv() {
            on_prompt(s, app, req);
        }
        match cmds.recv_timeout(Duration::from_millis(16)) {
            Ok(Cmd::Quit) => break,
            Ok(c) => on_cmd(s, app, c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // A walk of the project for an `@` list ended: answer it again.
        if let Some((query, generation)) = &s.mention_waiting {
            if *generation != s.mention_index.generation() {
                let query = query.clone();
                on_cmd(s, app, Cmd::Mentions(query));
            }
        }
    }
    let _ = config::save_route(
        &s.home,
        &config::LastRoute {
            connection: s.connection.clone(),
            model: s.model.clone(),
            context_length: None,
            input_per_million: None,
            output_per_million: None,
        },
    );
    s.engine.cancel.cancel();
    let _ = s.engine.work.send(Work::Shutdown);
    if let Some(p) = &s.socket {
        let _ = std::fs::remove_file(p);
    }
}

fn send_init(s: &Session, app: &AppHandle) {
    let project = s
        .cwd
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| s.cwd.display().to_string());
    let init = json!({
        "project": project,
        "cwd": ryter_app_display(&s.cwd),
        "branch": ryter_core::git::branch(&s.cwd).ok(),
        "connection": s.connection,
        "model": s.model,
        "models": mode_models(s),
        "mode": s.mode,
        "auto": s.auto,
        "busy": s.busy,
        "session": { "id": s.session_id, "title": s.session_title },
        "sessions": sessions(&s.home, &s.cwd),
        "history": s.history,
        "spend": spend_json(s.spend),
        "changes": changes(&s.cwd),
        "warnings": s.warnings,
        "trust_needed": s.trust_needed,
        "tools_mode": s.tools_mode,
        // The words the TUI shows for the same things, from one source.
        "wording": ryter_app::wording::all(),
        "receipts": s.cfg.ui.receipts,
        "checkpoint": s.checkpoint.is_some(),
        "connections": s.cfg.connections.keys().collect::<Vec<_>>(),
        // Your own windows, which win over a listed or a runtime's one in
        // the model menu as in the TUI's /models (Settings keeps it fresh).
        "context_windows": s.cfg.context_windows,
        "version": env!("CARGO_PKG_VERSION"),
        // Your commands and skills, for the palette.
        "slash": ryter_app::slash::entries(&commands(s).load()),
    });
    let _ = app.emit(INIT_EVENT, &init);
    for ev in &s.log {
        let _ = app.emit(AGENT_EVENT, ev);
    }
    for (_, card) in &s.open {
        let _ = app.emit(ASK_EVENT, card);
    }
}

/// `~` for the home folder, as the TUI shows a path.
fn ryter_app_display(p: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(h) if p.starts_with(&h) => {
            format!("~/{}", p.strip_prefix(&h).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}

fn on_event(s: &mut Session, app: &AppHandle, ev: AgentEvent) {
    // The finished call's own words beside its outcome (a fetch's part of
    // the page), as the TUI puts them on its row.
    let mut note = None;
    match &ev {
        AgentEvent::TurnStarted { .. } => s.busy = true,
        AgentEvent::TurnFinished { .. } | AgentEvent::Cancelled => {
            s.busy = false;
            // A turn that ended leaves no question behind: whatever was
            // open is moot.
            close_all(s, app);
            let _ = app.emit(CHANGES_EVENT, &changes(&s.cwd));
            // The gauge as the provider last counted it, on the window of
            // the model that counted it, as the TUI's follows each call.
            let _ = s.engine.work.send(Work::Context);
        }
        AgentEvent::Error { .. } => {
            s.busy = false;
            close_all(s, app);
        }
        AgentEvent::HatSet { role } | AgentEvent::ModeChanged { role } => {
            s.mode = role.hat();
            // Another mode can run on another model, with another window.
            let _ = s.engine.work.send(Work::Context);
        }
        // A model list can state the window the gauge had to assume; the
        // first one comes after the gauge's first snapshot.
        AgentEvent::ModelsListed { .. } => {
            let _ = s.engine.work.send(Work::Context);
        }
        // Kept for the settings sheet, which can open after the event.
        AgentEvent::McpStatus { servers } => s.mcp_status = servers.clone(),
        AgentEvent::Session { id, title } => {
            s.session_id = id.clone();
            settings::seen(settings::Seen {
                home: s.home.clone(),
                cwd: s.cwd.clone(),
                trusted: s.trusted,
                session_id: id.clone(),
            });
            s.session_title = title.clone();
            let _ = app.emit(SESSIONS_EVENT, &sessions(&s.home, &s.cwd));
        }
        AgentEvent::Reverted { .. } => {
            let _ = app.emit(CHANGES_EVENT, &changes(&s.cwd));
        }
        AgentEvent::Committed { summary, .. } => {
            if summary.is_some() {
                s.tests.clear();
            }
            let _ = app.emit(CHANGES_EVENT, &changes(&s.cwd));
        }
        AgentEvent::Checkpoint { sha } => s.checkpoint = sha.clone(),
        AgentEvent::Context { parts, .. } => s.ctx_parts = parts.clone(),
        AgentEvent::Product { running, .. } => {
            PRODUCT_RUNNING.store(*running, std::sync::atomic::Ordering::SeqCst);
        }
        AgentEvent::ToolCall { id, name, .. } => {
            s.tool_names.insert(id.clone(), name.clone());
        }
        AgentEvent::ToolResult {
            id,
            output,
            is_error,
            ..
        } => {
            if let Some(name) = s.tool_names.remove(id) {
                s.tests.saw(&name, output, *is_error);
                note = ryter_core::tools::result_note(&name, output).filter(|_| !*is_error);
            }
        }
        _ => {}
    }
    let Ok(mut v) = serde_json::to_value(&ev) else {
        return;
    };
    // A model that failed its check is said in the TUI's words.
    if let AgentEvent::ModelChecked {
        seat,
        model,
        error: Some(why),
        ..
    } = &ev
    {
        v["line"] = json!(ryter_app::wording::model_unusable(seat, model, why));
    }
    // Each part of the prompt says where it comes from in the TUI's words.
    if let AgentEvent::Context { parts, .. } = &ev {
        if let Some(rows) = v["parts"].as_array_mut() {
            for (row, part) in rows.iter_mut().zip(parts) {
                row["where"] = json!(ryter_app::wording::context_part_where(part));
            }
        }
    }
    // The Context sheet's ignore files line, from the code the TUI's
    // /context uses.
    if let AgentEvent::Context { .. } = &ev {
        v["ignored"] = json!(ryter_core::ryterignore::context_line(
            &s.cwd,
            ryter_core::ryterignore::Ignores::from_config(&s.cfg.ignore),
        ));
    }
    // A saved output is named in the TUI's words.
    if let AgentEvent::ToolOutputSaved { bytes, .. } = &ev {
        v["line"] = json!(ryter_app::wording::saved_output(*bytes));
    }
    if let Some(note) = note {
        v["note"] = json!(note);
    }
    // The check loop's stop says where the window changes it.
    if let AgentEvent::Notice { message } = &ev {
        v["message"] = json!(ryter_app::sidecar_settings::check_rounds_notice(
            message,
            ryter_app::sidecar_settings::WINDOW_CHECK_ROUNDS,
        ));
    }
    // Live output is for the screen only: a reloaded page has no use for
    // the newest three lines of a command long finished.
    match &ev {
        // A check's answer is for now: a reloaded page doesn't say again
        // that a model chosen an hour ago couldn't be used.
        AgentEvent::ToolLive { .. } | AgentEvent::ModelChecked { .. } => {}
        // Streamed text is kept as one event per run of it: a reload draws
        // the same reply, without replaying every token.
        AgentEvent::Token { text } | AgentEvent::Reasoning { text } => {
            let kind = v["kind"].clone();
            match s.log.last_mut() {
                Some(last) if last["kind"] == kind => {
                    let joined = format!("{}{text}", last["text"].as_str().unwrap_or(""));
                    last["text"] = Value::String(joined);
                }
                _ => s.log.push(v.clone()),
            }
        }
        _ => s.log.push(v.clone()),
    }
    let _ = app.emit(AGENT_EVENT, &v);
}

fn on_prompt(s: &mut Session, app: &AppHandle, req: UserRequest) {
    let id = s.next;
    s.next += 1;
    let (card, pending) = card_of(req);
    let mut card = card;
    card["id"] = json!(id);
    s.pending.insert(id, pending);
    s.open.push((id, card.clone()));
    let _ = app.emit(ASK_EVENT, &card);
}

/// A question from the session as the page draws it, and where its answer
/// goes.
fn card_of(req: UserRequest) -> (Value, Pending) {
    match req {
        UserRequest::Permission {
            tool,
            summary,
            preview,
            strict,
            scope,
            whole,
            asks,
            reads_only,
            no_undo,
            reply,
        } => (
            json!({
                // The pattern "Make this a rule…" prefills: ryter-app's, the
                // one the TUI's `r` drafts for the same card.
                "rule": ryter_app::rule_draft(&tool, asks.as_deref(), &summary),
                "kind": "permission", "tool": tool, "summary": summary,
                "preview": preview, "strict": strict, "scope": scope, "whole": whole,
                "asks": asks, "reads_only": reads_only, "no_undo": no_undo,
            }),
            Pending::Permission(reply),
        ),
        UserRequest::Plan { title, plan, reply } => (
            json!({ "kind": "plan", "title": title, "plan": plan }),
            Pending::Plan(reply),
        ),
        UserRequest::Run { rows, note, reply } => (
            json!({ "kind": "run", "rows": rows, "note": note }),
            Pending::Plan(reply),
        ),
        UserRequest::Question {
            title,
            question,
            options,
            reply,
        } => (
            json!({ "kind": "question", "title": title, "question": question, "options": options }),
            Pending::Question(reply),
        ),
        UserRequest::Password {
            prompt,
            again,
            reply,
        } => (
            json!({ "kind": "password", "prompt": prompt, "again": again }),
            Pending::Password(reply),
        ),
    }
}

/// Start a new session in place of this one. The page is told now, with
/// nothing spent, rather than left to clear on the worker's session event,
/// which would keep the old session's cost.
fn new_session(s: &mut Session, app: &AppHandle) {
    s.log.clear();
    s.history.clear();
    s.spend = ryter_app::saved::Spend::default();
    emit_history(s, app);
    let _ = s.engine.work.send(Work::New);
}

/// The conversation the page shows now, with the mode, auto and what the
/// session had cost: on resume and on a new session.
fn emit_history(s: &Session, app: &AppHandle) {
    let _ = app.emit(
        HISTORY_EVENT,
        &json!({
            "items": s.history,
            "mode": s.mode,
            "auto": s.auto,
            "spend": spend_json(s.spend),
        }),
    );
}

/// A session's spend as the page keeps it: a number, and whether some
/// call had no price.
fn spend_json(sp: ryter_app::saved::Spend) -> Value {
    json!({ "usd": sp.usd.unwrap_or(0.0), "unknown": sp.unknown })
}

/// Drop every open card. Their senders go with them: the agent reads a
/// dropped permission as no, a dropped plan as rejected.
fn close_all(s: &mut Session, app: &AppHandle) {
    for (id, _) in s.open.drain(..) {
        let _ = app.emit(ASK_DONE_EVENT, &json!({ "id": id }));
    }
    s.pending.clear();
}

fn on_cmd(s: &mut Session, app: &AppHandle, c: Cmd) {
    match c {
        Cmd::Hello => send_init(s, app),
        Cmd::SlashList => {
            let _ = app.emit(SLASH_EVENT, &ryter_app::slash::entries(&commands(s).load()));
        }
        Cmd::Send(text) => {
            let text = text.trim().to_string();
            if text.is_empty() {
                return;
            }
            // A slash line is read as the TUI reads it (ryter-app's `slash`);
            // the page ran its own commands before sending.
            let text = match ryter_app::slash::resolve(&commands(s).load(), &text) {
                Slash::Text => text,
                Slash::Run(e) => {
                    for n in &e.notices {
                        say(app, n, None);
                    }
                    let _ = app.emit(SENT_EVENT, &json!({ "text": e.shown, "steer": s.busy }));
                    e.prompt
                }
                Slash::Removed(hint) => return say(app, &hint, Some("warn")),
                Slash::BuiltIn { name, .. } => {
                    return say(
                        app,
                        &format!("/{name} is the TUI's; Ctrl+K lists the window's commands"),
                        Some("warn"),
                    );
                }
                Slash::Unknown(name) => {
                    return say(app, &ryter_app::slash::unknown(&name), Some("warn"));
                }
            };
            if s.busy {
                // Read at the turn's next round (#131), as in the TUI.
                s.engine.steer.push(text);
            } else {
                let _ = s.engine.work.send(Work::Turn {
                    text,
                    reply: None,
                    inbound: None,
                });
            }
        }
        Cmd::Stop => {
            if s.busy {
                s.engine.cancel.cancel();
                close_all(s, app);
            }
        }
        Cmd::NewSession => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            new_session(s, app);
        }
        Cmd::Resume(id) => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let Some(info) = ryter_core::session::Session::list(&s.home, &s.cwd)
                .ok()
                .and_then(|l| l.into_iter().find(|i| i.meta.id.to_string() == id))
            else {
                return notice(app, "That session is gone.");
            };
            s.log.clear();
            s.history = history_of(&info.dir.join("transcript.jsonl"));
            s.spend = ryter_app::saved::spend(&info.meta);
            if let Some(m) = info.meta.mode {
                s.mode = m.hat();
            }
            s.auto = info.meta.auto;
            emit_history(s, app);
            let _ = s.engine.work.send(Work::Resume(id));
        }
        Cmd::SetMode { mode, auto } => {
            let role = match mode.as_str() {
                "plan" => Role::Plan,
                _ => Role::Build,
            };
            s.mode = role;
            s.auto = auto;
            let _ = s.engine.work.send(Work::SetRole(role, auto));
        }
        Cmd::Answer { id, answer } => answer_card(s, app, id, &answer),
        Cmd::Undo { force } => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Undo { force });
        }
        Cmd::Model { connection, model } => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            // The model for every mode, as the TUI's /model: modes that had
            // their own follow it again.
            settings::set_model_all(s, app, connection, model);
        }
        Cmd::Trust => match config::trust(&s.cwd) {
            Ok(()) => {
                s.trust_needed = false;
                notice(
                    app,
                    "Trusted. Close and open the window again to read the project's .ryter/ settings.",
                );
            }
            Err(e) => notice(app, &format!("Couldn't trust the project: {e}")),
        },
        Cmd::Rename(title) => {
            let title = title.trim().to_string();
            if title.is_empty() {
                return;
            }
            s.session_title = title.clone();
            let _ = s.engine.work.send(Work::Rename(title.clone()));
            // The worker doesn't say a rename back: the list shows it now.
            let mut rows = sessions(&s.home, &s.cwd);
            for r in rows.iter_mut().filter(|r| r.id == s.session_id) {
                r.title = title.clone();
            }
            let _ = app.emit(SESSIONS_EVENT, &rows);
        }
        Cmd::DeleteSession(id) => {
            if s.busy && id == s.session_id {
                return notice(app, "A turn is running in that session: stop it first.");
            }
            match ryter_core::session::Session::find(&s.home, Some(&s.cwd), &id) {
                Ok(found) => match ryter_core::session::Session::remove(&found.dir) {
                    Ok(()) => {
                        if id == s.session_id {
                            new_session(s, app);
                        }
                        let _ = app.emit(SESSIONS_EVENT, &sessions(&s.home, &s.cwd));
                        notice(app, "Session deleted.");
                    }
                    Err(e) => notice(app, &format!("Couldn't delete it: {e}")),
                },
                Err(e) => notice(app, &format!("Couldn't find it: {e}")),
            }
        }
        Cmd::Redo { force } => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Redo { force });
        }
        Cmd::Compact => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Compact);
        }
        Cmd::Context => {
            let _ = s.engine.work.send(Work::Context);
        }
        Cmd::SetTools(mode) => match ryter_core::ToolsMode::parse(&mode) {
            Some(m) => {
                s.tools_mode = m.as_str().to_string();
                let _ = s.engine.work.send(Work::SetTools { mode: m });
            }
            None => notice(app, &format!("No tools mode called {mode}.")),
        },
        Cmd::StopProduct => {
            let _ = s.engine.work.send(Work::StopProduct { reply: None });
        }
        Cmd::ChangesView(scope) => {
            let base = match scope.as_str() {
                "turn" => match &s.checkpoint {
                    Some(b) => Ok(b.clone()),
                    None => Err("No build turn has changed files in this session yet.".to_string()),
                },
                _ => Ok(ryter_core::review::head_base(&s.cwd)),
            };
            let view = match base {
                Ok(b) => changes_view(&s.cwd, &b),
                Err(e) => json!({ "error": e }),
            };
            let mut view = view;
            view["scope"] = json!(scope);
            let _ = app.emit(CHANGES_VIEW_EVENT, &view);
        }
        Cmd::SavedOutput(path) => {
            let view = saved_output_view(&s.home, &s.session_id, &path);
            let _ = app.emit(SAVED_OUTPUT_EVENT, &view);
        }
        Cmd::PromptFile(file) => {
            let _ = app.emit(PROMPT_FILE_EVENT, &prompt_file_view(&s.ctx_parts, &file));
        }
        Cmd::Revert { base, path } => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Revert { base, path });
        }
        Cmd::RevertHunk { base, path, hunk } => {
            if s.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::RevertHunk { base, path, hunk });
        }
        Cmd::Mentions(query) => {
            let generation = s.mention_index.generation();
            let found = mention_matches(&s.mention_index, &s.cwd, &query);
            s.mention_waiting = (found["reading"] == true).then_some((query, generation));
            let _ = app.emit(MENTIONS_EVENT, &found);
        }
        Cmd::CommitOpen => {
            let base = ryter_core::review::head_base(&s.cwd);
            let files = match ryter_core::review::changes(&s.cwd, &base) {
                Ok(c) => c
                    .files
                    .into_iter()
                    .map(|f| {
                        json!({
                            "path": f.path, "status": format!("{:?}", f.status).to_lowercase(),
                            "added": f.added, "removed": f.removed, "binary": f.binary,
                        })
                    })
                    .collect::<Vec<_>>(),
                Err(e) => {
                    return notice(app, &format!("Nothing to commit: {e}"));
                }
            };
            let receipt = receipt(s);
            let _ = app.emit(
                COMMIT_VIEW_EVENT,
                &json!({ "files": files, "receipt": receipt.line(), "receipts": s.cfg.ui.receipts }),
            );
        }
        Cmd::DraftCommit(paths) => {
            if paths.is_empty() {
                return notice(app, "Choose at least one file.");
            }
            let _ = s.engine.work.send(Work::DraftCommit(paths));
        }
        Cmd::Commit {
            paths,
            message,
            receipt: with,
        } => {
            if s.busy {
                return notice(app, "Wait for the turn to finish before committing.");
            }
            if paths.is_empty() || message.trim().is_empty() {
                return notice(app, "Choose files and write a message first.");
            }
            let message = if with {
                ryter_core::review::with_receipt(&message, &receipt(s))
            } else {
                format!("{}\n", message.trim_end())
            };
            let _ = s.engine.work.send(Work::Commit { paths, message });
        }
        Cmd::Settings(v) => settings::act(s, app, &v),
        Cmd::Quit => {}
    }
}

/// What went into the work since the last commit: the models and what they
/// cost, and the latest tests.
fn receipt(s: &Session) -> ryter_core::review::Receipt {
    let since = ryter_core::review::head_time_ms(&s.cwd).unwrap_or(0);
    let spend = ryter_core::project::spend_since(&s.home, &s.cwd, since);
    ryter_core::review::Receipt {
        models: spend.models.into_iter().map(|(m, _)| m).collect(),
        usd: spend.usd,
        partial: spend.unpriced > 0,
        tests: s.tests.last.clone(),
        tests_stale: s.tests.stale,
    }
}

/// The most files the Changes view lists with their diffs.
const VIEW_FILES: usize = 200;

/// Every file `base` differs in, with its changes as the TUI's `/changes`
/// shows them: the whole diff when it can be taken apart (so one change can
/// be put back alone), git's text otherwise.
fn changes_view(cwd: &Path, base: &str) -> Value {
    let c = match ryter_core::review::changes(cwd, base) {
        Ok(c) => c,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let files: Vec<Value> = c
        .files
        .iter()
        .take(VIEW_FILES)
        .map(|f| {
            let deleted = f.status == ryter_core::review::Status::Deleted;
            let mut diff = None;
            if !f.binary {
                if let Ok((old, new)) = ryter_core::review::file_versions(cwd, &c.base, &f.path) {
                    diff = ryter_core::diff::FileDiff::whole(
                        f.path.clone(),
                        old.as_deref(),
                        new.as_deref().unwrap_or(""),
                    )
                    .filter(|d| !d.hunks.is_empty());
                }
            }
            let text = if diff.is_none() {
                ryter_core::review::file_diff(cwd, &c, &f.path)
                    .lines()
                    .skip_while(|l| !l.starts_with("@@") && !l.starts_with("Binary"))
                    .take(2000)
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                String::new()
            };
            json!({
                "path": f.path,
                "status": format!("{:?}", f.status).to_lowercase(),
                "added": f.added,
                "removed": f.removed,
                "binary": f.binary,
                "hunks_revertable": diff.is_some() && !deleted,
                "diff": diff,
                "text": text,
            })
        })
        .collect();
    json!({
        "base": c.base,
        "files": files,
        "more": c.files.len().saturating_sub(VIEW_FILES),
    })
}

fn answer_card(s: &mut Session, app: &AppHandle, id: u64, answer: &Value) {
    let Some(pending) = s.pending.remove(&id) else {
        return;
    };
    s.open.retain(|(i, _)| *i != id);
    match pending {
        Pending::Permission(tx) => {
            let _ = tx.send(match answer.as_str() {
                Some("allow") => Permission::Allow,
                Some("always") => Permission::Always,
                _ => Permission::Deny,
            });
        }
        Pending::Plan(tx) => {
            let a = match answer.as_str() {
                Some("approve") => PlanAnswer::Approve,
                Some("reject") => PlanAnswer::Reject,
                _ => match answer.get("adjust").and_then(Value::as_str) {
                    Some(t) if !t.trim().is_empty() => PlanAnswer::Adjust(t.to_string()),
                    _ => PlanAnswer::Reject,
                },
            };
            let _ = tx.send(a);
        }
        Pending::Question(tx) => {
            let _ = tx.send(answer.as_str().unwrap_or_default().to_string());
        }
        Pending::Password(tx) => {
            // Straight to sudo through the worker's askpass: nothing here
            // keeps it.
            let secret = answer
                .get("secret")
                .and_then(Value::as_str)
                .map(|p| (p.to_string(), answer["remember"].as_bool().unwrap_or(false)));
            let _ = tx.send(secret);
        }
    }
    let _ = app.emit(ASK_DONE_EVENT, &json!({ "id": id }));
}

/// A settings change the session's thread can't take, because it has
/// ended (a panic; the window stays open). A bug report, the one thing
/// worth doing then, is saved without it; anything else is refused out
/// loud rather than left waiting.
pub fn settings_without_session(app: AppHandle, action: Value) {
    if action.get("do").and_then(Value::as_str) == Some("bug_report") {
        settings::report_alone(app, action);
    } else {
        notice(
            &app,
            "The session stopped (its crash file is in ~/.ryter/logs): reopen the window. Settings > Doctor can still save a bug report.",
        );
    }
}

fn notice(app: &AppHandle, text: &str) {
    let _ = app.emit(NOTICE_EVENT, &json!({ "text": text }));
}

/// A line in the chat, as the TUI's `system` (`level` none) and `warn`.
fn say(app: &AppHandle, text: &str, level: Option<&str>) {
    let _ = app.emit(SAY_EVENT, &json!({ "text": text, "level": level }));
}

/// Where this session's commands and skills are read from.
fn commands(s: &Session) -> ryter_app::CatalogAt {
    ryter_app::CatalogAt {
        home: s.home.clone(),
        root: Some(s.cwd.clone()),
        trusted: s.trusted,
        claude: s.cfg.features.claude,
    }
}

/// The model each mode runs on, as the TUI's `View::model_of` has it: the
/// mode's own where it has one, otherwise the session's (`all`).
fn mode_models(s: &Session) -> Value {
    seats(&s.cfg.hats, &s.connection, &s.model)
}

/// [`mode_models`] from its parts: the modes' own rows and the session's
/// connection and model.
fn seats(
    hats: &std::collections::BTreeMap<String, ryter_core::RoleModel>,
    connection: &str,
    model: &str,
) -> Value {
    let of = |mode: &str| {
        let own = hats.get(mode).filter(|r| r.is_override());
        let conn = own
            .and_then(|r| r.connection.clone())
            .unwrap_or_else(|| connection.to_string());
        let m = own
            .and_then(|r| r.model.clone())
            .unwrap_or_else(|| model.to_string());
        json!({ "connection": conn, "model": m })
    };
    json!({
        "plan": of("plan"),
        "build": of("build"),
        "all": { "connection": connection, "model": model },
    })
}

/// Tell the page the model each mode runs on, and refresh the gauge, whose
/// window is the model's. After every change to a mode's model.
fn models_changed(s: &Session, app: &AppHandle) {
    let _ = app.emit(MODELS_EVENT, &mode_models(s));
    let _ = s.engine.work.send(Work::Context);
}

/// A session in the list on the left.
#[derive(Debug, Serialize)]
struct SessionRow {
    id: String,
    title: String,
    messages: usize,
    updated_ms: u64,
}

fn sessions(home: &Path, cwd: &Path) -> Vec<SessionRow> {
    let mut rows: Vec<SessionRow> = ryter_core::session::Session::list(home, cwd)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.messages > 0)
        .map(|i| SessionRow {
            id: i.meta.id.to_string(),
            title: i.preview.clone(),
            messages: i.messages,
            updated_ms: i.meta.updated_at.parse().unwrap_or(0),
        })
        .collect();
    rows.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    rows.truncate(50);
    rows
}

fn changes(cwd: &Path) -> Value {
    match ryter_core::review::uncommitted(cwd) {
        Ok(files) => Value::Array(
            files
                .into_iter()
                .map(|f| {
                    json!({
                        "path": f.path,
                        "status": format!("{:?}", f.status).to_lowercase(),
                        "added": f.added,
                        "removed": f.removed,
                        "binary": f.binary,
                    })
                })
                .collect(),
        ),
        Err(_) => Value::Null,
    }
}

/// What the window's viewer shows of a saved tool output: its text, read
/// as the TUI's pager reads it (only a file in this session's own `out/`
/// folder), or why it can't be shown.
fn saved_output_view(home: &Path, session_id: &str, path: &str) -> Value {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match ryter_core::session::read_saved_output(home, session_id, Path::new(path)) {
        Ok(text) => json!({ "path": path, "name": name, "bytes": text.len(), "text": text }),
        Err(e) => json!({ "path": path, "name": name, "error": e.to_string() }),
    }
}

/// What the window's viewer shows of a file the system prompt holds: its
/// text, read as the TUI's /context reads it, or why it can't be shown.
/// Only a file the last context event named is read.
fn prompt_file_view(parts: &[ryter_core::event::ContextPart], file: &str) -> Value {
    let Some(part) = parts.iter().find(|p| p.file.as_deref() == Some(file)) else {
        return json!({ "file": file, "error": "it is not part of the prompt" });
    };
    let path = part.path.clone().unwrap_or_else(|| file.to_string());
    match ryter_core::instructions::read_for_view(part) {
        Ok(text) => json!({ "file": file, "path": path, "bytes": text.len(), "text": text }),
        Err(e) => json!({ "file": file, "path": path, "error": e.to_string() }),
    }
}

/// What a saved conversation shows: what was typed, what was answered, and
/// each tool call in a line with how it ended (`ok`, `failed`, or
/// `interrupted` when it never ran) and what it returned. Read straight
/// from the transcript file, so the worker's copy of the session is never
/// opened twice; how each call ended comes from the event log beside it,
/// as the TUI reads it.
pub fn history_of(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let messages: Vec<ryter_core::Message> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let log = path
        .parent()
        .map(ryter_app::saved::logged)
        .unwrap_or_default();
    let mut calls = ryter_app::saved::calls(&messages, &log)
        .into_iter()
        .peekable();
    let mut items = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "user" => {
                let typed = strip_note(&m.content);
                if typed.trim().is_empty() {
                    continue;
                }
                if let Some(rest) = typed.strip_prefix(ryter_core::steer::NOTE) {
                    items.push(json!({ "kind": "user", "text": rest.trim_start(), "steer": true }));
                } else if let Some(rest) = typed.strip_prefix("[Ryter] ") {
                    let first = rest.split(['.', ':']).next().unwrap_or("").trim();
                    items.push(json!({ "kind": "system", "text": format!("Ryter · {first}") }));
                } else {
                    items.push(json!({ "kind": "user", "text": typed }));
                }
            }
            "assistant" => {
                if !m.content.trim().is_empty() {
                    items.push(json!({ "kind": "assistant", "text": m.content }));
                }
                while let Some(c) = calls.next_if(|c| c.message == i) {
                    let args: Value = serde_json::from_str(&c.arguments).unwrap_or(Value::Null);
                    items.push(json!({
                        "kind": "tool",
                        "id": c.id,
                        "name": c.name,
                        "summary": ryter_core::tool_summary(&c.name, &args),
                        "outcome": c.outcome.as_str(),
                        "note": ryter_core::tools::result_note(&c.name, &c.output),
                        "output": clip(&c.output, HISTORY_OUTPUT),
                        "saved": c.saved.as_ref().map(|(path, bytes)| json!({
                            "path": path,
                            "bytes": bytes,
                            "line": ryter_app::wording::saved_output(*bytes),
                        })),
                    }));
                }
            }
            _ => {}
        }
    }
    items
}

/// How much of a saved call's output the page is sent: enough to read
/// what failed, without a long session's every file read in the payload.
const HISTORY_OUTPUT: usize = 4000;

/// `text` cut to at most `max` bytes on a character boundary, saying so.
fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… cut", &text[..end])
}

/// The files the page lists under an `@` mention, best first, as the
/// TUI's list has them (`ryter_core::mention`), with the query they are for
/// and the hint the TUI shows under its list. `reading`: a walk of the
/// project is running, and the page is sent the list again when it ends.
/// Never waits for the walk.
fn mention_matches(index: &ryter_core::mention::FileIndex, cwd: &Path, query: &str) -> Value {
    let found = index.matches(cwd, query, 50);
    json!({
        "query": query,
        "files": found.files,
        "reading": found.reading,
        "hint": ryter_core::mention::HINT,
    })
}

/// A saved user message without the mode note Ryter puts in front of it.
fn strip_note(content: &str) -> String {
    // And without the block naming the files it mentioned (#219).
    let content = ryter_core::mention::strip(content);
    match Role::note_rest(content) {
        Some(rest) => match rest.split_once("]\n\n") {
            Some((_, typed)) => typed.to_string(),
            None => content.to_string(),
        },
        None => content.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The palette's Enter with no matching row still hands the typed line
    /// to the session (through `runSlash`, then as a message), so `review`
    /// typed there gets the removed-command hint rather than nothing.
    #[test]
    fn the_palettes_enter_sends_a_line_no_row_matches() {
        let js = include_str!("../ui/panels.js");
        let pal = &js[js.find("function openPalette()").unwrap()..];
        let pal = &pal[..pal.find("\n}\n").unwrap()];
        assert!(
            pal.contains("if (shown[pick]) run(shown[pick]); else runTyped();"),
            "{pal}"
        );
        let typed = &pal[pal.find("const runTyped").unwrap()..];
        let typed = &typed[..typed.find("};").unwrap()];
        assert!(typed.contains("runSlash(text)") && typed.contains("call(\"send\""));
    }

    /// Settings > Rules' "Draft one" (shown while the project has no
    /// RYTER.md or AGENTS.md) runs `/init` as the message box would: it is
    /// no window command, so it goes to the session, which reads it with
    /// ryter-app's `slash` as the TUI does, to the built-in skill.
    #[test]
    fn draft_one_sends_init_to_the_session() {
        let js = include_str!("../ui/settings.js");
        let rules = &js[js.find("  rules(s) {").unwrap()..];
        let rules = &rules[..rules.find("\n  },\n").unwrap()];
        assert!(
            rules.contains("s.rules_missing ? el(\"button\"")
                && rules.contains("runSlash(\"/init\")")
                && rules.contains("\"Draft one\""),
            "{rules}"
        );
        let panels = include_str!("../ui/panels.js");
        let own = &panels[panels.find("function commands()").unwrap()..];
        let own = &own[..own.find("].map(").unwrap()];
        assert!(
            !own.contains("\"init\""),
            "init is the session's, not the window's"
        );
        let home = tempfile::TempDir::new().unwrap();
        let cat = ryter_app::CatalogAt {
            home: home.path().to_path_buf(),
            ..Default::default()
        }
        .load();
        let ryter_app::slash::Slash::Run(e) = ryter_app::slash::resolve(&cat, "/init") else {
            panic!("the built-in skill");
        };
        assert!(e.prompt.starts_with("# Skill: init"));
        assert!(
            ryter_app::slash::entries(&cat)
                .iter()
                .any(|e| e.name == "init"),
            "the palette's row"
        );
    }

    /// The window's own commands, and the TUI aliases it takes, are in the
    /// shared built-in list: a user command of one of those names never
    /// runs from a slash line in either screen (R-PAL-18).
    #[test]
    fn the_windows_commands_are_the_shared_built_ins() {
        let js = include_str!("../ui/panels.js");
        let body = &js[js.find("function commands()").unwrap()..];
        let body = &body[..body.find("].map(").unwrap()];
        let mut names = Vec::new();
        for line in body.lines() {
            let mut q = line
                .trim_start()
                .strip_prefix("[\"")
                .into_iter()
                .flat_map(|l| l.split('"'));
            // ["Group", "name", ...
            let (Some(_group), Some(_), Some(name)) = (q.next(), q.next(), q.next()) else {
                continue;
            };
            names.push(name.to_string());
        }
        assert!(names.len() > 20, "{names:?}");
        for n in &names {
            assert!(ryter_app::slash::BUILT_IN.contains(&n.as_str()), "/{n}");
        }
        let aliases = &js[js.find("const ALIASES = {").unwrap()..];
        let aliases = &aliases[..aliases.find('}').unwrap()];
        for pair in aliases.trim_start_matches("const ALIASES = {").split(',') {
            let (k, v) = pair.split_once(':').unwrap();
            let k = k.trim().trim_matches('"');
            let v = v.trim().trim_matches('"');
            assert!(ryter_app::slash::BUILT_IN.contains(&k), "alias {k}");
            assert!(names.iter().any(|n| n == v), "alias {k} → {v}");
        }
    }

    /// The page's list under `@`: `src/ma` finds `src/main.rs`, and `.env`
    /// and what `.gitignore` names are never offered (#219). A saved
    /// message is shown without the block naming its files.
    #[test]
    fn the_mention_list_is_the_tuis() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(p.join(".env"), "TOKEN=x").unwrap();
        std::fs::write(p.join(".gitignore"), "out.log\n").unwrap();
        std::fs::write(p.join("out.log"), "x").unwrap();
        let index = ryter_core::mention::FileIndex::new();
        // The first ask starts the walk and does not wait for it.
        let first = mention_matches(&index, p, "src/ma");
        assert_eq!(first["reading"], true);
        assert_eq!(first["files"], json!([]));
        assert!(index.wait(std::time::Duration::from_secs(10)));
        let got = mention_matches(&index, p, "src/ma");
        assert_eq!(got["reading"], false);
        assert_eq!(got["files"], json!(["src/main.rs"]));
        assert_eq!(got["query"], "src/ma");
        let all = mention_matches(&index, p, "");
        assert_eq!(all["files"], json!([".gitignore", "src/main.rs"]));
        assert!(
            mention_matches(&index, p, ".env")["files"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let saved = format!(
            "[mode: build]\n\nfix @src/main.rs\n\n{}\n- src/main.rs",
            ryter_core::mention::BLOCK_HEAD
        );
        assert_eq!(strip_note(&saved), "fix @src/main.rs");
    }

    /// A permission card carries the rule ryter-app drafts for it, the
    /// pattern the TUI's `r` prefills; a card that can't take a rule
    /// carries none.
    #[test]
    fn a_permission_card_carries_the_tuis_rule_draft() {
        let ask = |tool: &str, asks: Option<&str>, summary: &str| {
            let (reply, _rx) = std::sync::mpsc::channel();
            card_of(UserRequest::Permission {
                tool: tool.into(),
                summary: summary.into(),
                preview: None,
                strict: false,
                scope: None,
                whole: false,
                asks: asks.map(Into::into),
                reads_only: false,
                no_undo: false,
                reply,
            })
            .0
        };
        let card = ask("bash", Some("rm -rf target"), "cd x && rm -rf target");
        assert_eq!(card["rule"], json!("rm -rf target"));
        assert_eq!(
            card["rule"],
            json!(ryter_app::rule_draft(
                "bash",
                Some("rm -rf target"),
                "cd x && rm -rf target"
            ))
        );
        let root = format!("bash {}", ryter_core::tools::AS_ROOT);
        assert_eq!(ask(&root, None, "apt install x")["rule"], Value::Null);
    }

    /// Each mode runs on its own model where it has one, otherwise the
    /// session's; an empty row is no model of its own.
    #[test]
    fn seats_give_each_mode_its_model() {
        use ryter_core::RoleModel;
        let mut hats = std::collections::BTreeMap::new();
        let none = seats(&hats, "or", "glm");
        assert_eq!(none["plan"], json!({ "connection": "or", "model": "glm" }));
        assert_eq!(none["build"], json!({ "connection": "or", "model": "glm" }));
        assert_eq!(none["all"], json!({ "connection": "or", "model": "glm" }));

        hats.insert(
            "plan".into(),
            RoleModel {
                connection: None,
                model: Some("opus".into()),
            },
        );
        hats.insert("build".into(), RoleModel::default());
        let own = seats(&hats, "or", "glm");
        assert_eq!(own["plan"], json!({ "connection": "or", "model": "opus" }));
        assert_eq!(own["build"], json!({ "connection": "or", "model": "glm" }));

        hats.insert(
            "build".into(),
            RoleModel {
                connection: Some("anthropic".into()),
                model: Some("sonnet".into()),
            },
        );
        let both = seats(&hats, "or", "glm");
        assert_eq!(
            both["build"],
            json!({ "connection": "anthropic", "model": "sonnet" })
        );
        assert_eq!(both["all"], json!({ "connection": "or", "model": "glm" }));
    }

    /// A saved conversation reads as it happened: the typed message without
    /// its mode note, the reply, and the tool call in a line.
    #[test]
    fn history_reads_a_transcript() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let lines = [
            json!({"role": "user", "content": "[mode: build — you may edit]\n\nfix the bug"}),
            json!({"role": "assistant", "content": "Looking.", "tool_calls": [
                {"id": "c1", "name": "read_file", "arguments": "{\"path\":\"src/lib.rs\"}"}
            ]}),
            json!({"role": "tool", "content": "fn main() {}", "tool_call_id": "c1"}),
            json!({"role": "assistant", "content": "Fixed."}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        assert_eq!(items.len(), 4, "{items:?}");
        assert_eq!(items[0]["kind"], "user");
        assert_eq!(items[0]["text"], "fix the bug");
        assert_eq!(items[1]["text"], "Looking.");
        assert_eq!(items[2]["kind"], "tool");
        assert_eq!(items[2]["name"], "read_file");
        assert_eq!(items[2]["summary"], "read src/lib.rs");
        assert_eq!(items[2]["outcome"], "ok");
        assert_eq!(items[2]["output"], "fn main() {}");
        assert_eq!(items[3]["text"], "Fixed.");
    }

    /// A search's options and a fetch's part of the page read on the row
    /// in the TUI's words: the core gives both screens the same.
    #[test]
    fn history_names_search_options_and_page_parts() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let lines = [
            json!({"role": "user", "content": "look"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "name": "grep", "arguments": "{\"pattern\":\"TODO\",\"context\":2}"},
                {"id": "c2", "name": "web_fetch", "arguments": "{\"url\":\"https://e.com/d\",\"offset\":24000}"}
            ]}),
            json!({"role": "tool", "content": "src/a.rs:3:// TODO", "tool_call_id": "c1"}),
            json!({"role": "tool", "content": "text\n\n[chars 24000–48000 of 95000; more at offset 48000]", "tool_call_id": "c2"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        assert_eq!(items[1]["summary"], "grep TODO (±2 lines)");
        assert_eq!(items[1]["note"], Value::Null);
        assert_eq!(
            items[2]["summary"],
            "web_fetch https://e.com/d (from char 24000)"
        );
        assert_eq!(items[2]["note"], "chars 24000–48000 of 95000");
    }

    /// #205: a resumed call that failed reads as failed, and one whose
    /// result was never saved as interrupted, never as done.
    #[test]
    fn history_says_how_each_call_ended() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let lines = [
            json!({"role": "user", "content": "run the tests"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "a", "name": "read_file", "arguments": "{\"path\":\"a.rs\"}"},
                {"id": "b", "name": "bash", "arguments": "{\"command\":\"cargo test\"}"},
            ]}),
            json!({"role": "tool", "content": "fn a() {}", "tool_call_id": "a"}),
            json!({"role": "tool", "content": "1 failed\n[exit 101]", "tool_call_id": "b"}),
            json!({"role": "assistant", "content": "Again.", "tool_calls": [
                {"id": "c", "name": "bash", "arguments": "{\"command\":\"cargo test\"}"},
            ]}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        let tools: Vec<(&str, &str)> = items
            .iter()
            .filter(|i| i["kind"] == "tool")
            .map(|i| (i["id"].as_str().unwrap(), i["outcome"].as_str().unwrap()))
            .collect();
        assert_eq!(tools, [("a", "ok"), ("b", "failed"), ("c", "interrupted")]);
        // Each call stays under the reply that made it.
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["user", "tool", "tool", "assistant", "tool"]);
        assert_eq!(items[2]["output"], "1 failed\n[exit 101]");
        assert_eq!(items[4]["output"], "");
    }

    /// A cut that lands inside a character backs up to its start: the
    /// limit falls one byte into a three-byte `€`.
    #[test]
    fn a_long_output_is_clipped_on_a_character() {
        let long = format!("{}{}", "a".repeat(HISTORY_OUTPUT - 1), "€".repeat(10));
        assert!(!long.is_char_boundary(HISTORY_OUTPUT));
        let cut = clip(&long, HISTORY_OUTPUT);
        assert_eq!(cut, format!("{}\n… cut", "a".repeat(HISTORY_OUTPUT - 1)));
        assert_eq!(clip("short", HISTORY_OUTPUT), "short");
    }

    /// The viewer reads a saved output of this session only (#220), and a
    /// resumed call's row still links to it, in the TUI's words.
    #[test]
    fn the_viewer_reads_only_this_sessions_saved_outputs() {
        use ryter_core::{AgentEvent, Session};
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let s = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let other = Session::create(home.path(), cwd.path(), "c".into(), "m".into()).unwrap();
        let id = s.meta.id.to_string();
        let mut saved = Vec::new();
        for x in [&s, &other] {
            std::fs::create_dir_all(x.out_dir()).unwrap();
            let f = x.out_dir().join("c1.txt");
            std::fs::write(&f, "the whole of it\n").unwrap();
            saved.push(f.display().to_string());
        }
        let v = saved_output_view(home.path(), &id, &saved[0]);
        assert_eq!(v["text"], "the whole of it\n", "{v}");
        assert_eq!(v["name"], "c1.txt");
        for refused in [
            saved[1].clone(),
            s.dir.join("meta.json").display().to_string(),
            "/etc/hosts".into(),
            format!("{}/../meta.json", s.out_dir().display()),
        ] {
            let v = saved_output_view(home.path(), &id, &refused);
            assert!(v.get("text").is_none(), "{refused}: {v}");
            assert!(
                v["error"].as_str().unwrap().contains("not a saved output"),
                "{v}"
            );
        }
        // History: the saved call's row carries the file and the line.
        // The provider reuses `c1` every round (as Ryter's own made-up ids
        // do): each row links to its own file, and the round that was not
        // cut links to none.
        let second = s.out_dir().join("c1-2.txt");
        std::fs::write(&second, "another command\n").unwrap();
        let second = second.display().to_string();
        let call = |cmd: &str| {
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "name": "bash", "arguments": json!({"command": cmd}).to_string()},
            ]})
        };
        let lines = [
            json!({"role": "user", "content": "run it"}),
            call("seq 1 99999"),
            json!({"role": "tool", "content": "1\n…", "tool_call_id": "c1"}),
            call("cat big.log"),
            json!({"role": "tool", "content": "log\n…", "tool_call_id": "c1"}),
            call("true"),
            json!({"role": "tool", "content": "[exit 0]", "tool_call_id": "c1"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(s.dir.join("transcript.jsonl"), text).unwrap();
        let saved_ev = |path: &str, bytes: u64| {
            serde_json::to_string(&AgentEvent::ToolOutputSaved {
                id: "c1".into(),
                path: path.into(),
                bytes,
            })
            .unwrap()
        };
        let result_ev = |output: &str| {
            serde_json::to_string(&AgentEvent::ToolResult {
                id: "c1".into(),
                output: output.into(),
                is_error: false,
                duration_ms: Some(1),
                diff: None,
            })
            .unwrap()
        };
        let log = [
            saved_ev(&saved[0], 49_152),
            result_ev("1\n…"),
            saved_ev(&second, 2048),
            result_ev("log\n…"),
            result_ev("[exit 0]"),
        ];
        let log: String = log.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(s.dir.join(ryter_core::session::EVENTS_FILE), log).unwrap();
        let items = history_of(&s.dir.join("transcript.jsonl"));
        let tools: Vec<&Value> = items.iter().filter(|i| i["kind"] == "tool").collect();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0]["saved"]["path"], saved[0]);
        assert_eq!(tools[0]["saved"]["line"], "full output saved (48 KB)");
        assert_eq!(tools[1]["saved"]["path"], second);
        assert_eq!(tools[1]["saved"]["line"], "full output saved (2 KB)");
        assert!(tools[2]["saved"].is_null(), "{}", tools[2]);
    }

    /// #205: a call whose tool failed reads as failed from the event log
    /// beside the transcript, and one Ryter answered with a stand-in when
    /// the turn stopped as interrupted. The log is written as the session
    /// writes it, and where its flag and the text disagree the flag wins:
    /// `error: …` logged as done reads ok, plain text logged as an error
    /// reads failed.
    #[test]
    fn history_takes_each_calls_ending_from_the_log() {
        use ryter_core::AgentEvent;
        let dir = tempfile::TempDir::new().unwrap();
        let missing = "read_file failed: No such file or directory (os error 2)";
        let looks_bad = "error: none found\n";
        let looks_fine = "all good";
        let cancelled = ryter_core::session::CANCELLED;
        let lines = [
            json!({"role": "user", "content": "read it"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "a", "name": "read_file", "arguments": "{\"path\":\"a.rs\"}"},
                {"id": "b", "name": "bash", "arguments": "{\"command\":\"ls\"}"},
                {"id": "c", "name": "bash", "arguments": "{\"command\":\"grep x\"}"},
                {"id": "d", "name": "bash", "arguments": "{\"command\":\"make\"}"},
            ]}),
            json!({"role": "tool", "content": missing, "tool_call_id": "a"}),
            json!({"role": "tool", "content": cancelled, "tool_call_id": "b"}),
            json!({"role": "tool", "content": looks_bad, "tool_call_id": "c"}),
            json!({"role": "tool", "content": looks_fine, "tool_call_id": "d"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.path().join("transcript.jsonl"), text).unwrap();
        let events: String = [
            ("a", missing, true),
            ("b", cancelled, true),
            ("c", looks_bad, false),
            ("d", looks_fine, true),
        ]
        .iter()
        .map(|(id, output, is_error)| {
            let line = serde_json::to_string(&AgentEvent::ToolResult {
                id: (*id).into(),
                output: (*output).into(),
                is_error: *is_error,
                duration_ms: Some(1),
                diff: None,
            })
            .unwrap();
            format!("{line}\n")
        })
        .collect();
        std::fs::write(dir.path().join(ryter_core::session::EVENTS_FILE), events).unwrap();
        let items = history_of(&dir.path().join("transcript.jsonl"));
        let tools: Vec<&str> = items
            .iter()
            .filter(|i| i["kind"] == "tool")
            .map(|i| i["outcome"].as_str().unwrap())
            .collect();
        assert_eq!(tools, ["failed", "interrupted", "ok", "failed"]);
    }

    #[test]
    fn a_missing_transcript_is_an_empty_history() {
        assert!(history_of(Path::new("/nonexistent/transcript.jsonl")).is_empty());
    }

    /// The Context sheet's viewer reads only a file the prompt holds, and
    /// a project file only through the project's checks.
    #[test]
    fn the_prompt_file_viewer_reads_only_the_prompts_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("RYTER.md"), "never invent APIs").unwrap();
        std::fs::write(dir.path().join("other.md"), "FAKE_PRIVATE_SENTINEL").unwrap();
        let file = dir.path().join("RYTER.md").to_string_lossy().into_owned();
        let parts = vec![ryter_core::event::ContextPart {
            name: "instructions".into(),
            path: Some("RYTER.md".into()),
            file: Some(file.clone()),
            tokens: 5,
            note: None,
        }];
        let shown = prompt_file_view(&parts, &file);
        assert_eq!(shown["text"], "never invent APIs");
        assert_eq!(shown["path"], "RYTER.md");
        let other = dir.path().join("other.md").to_string_lossy().into_owned();
        let refused = prompt_file_view(&parts, &other);
        assert!(refused["text"].is_null(), "{refused}");
        assert_eq!(refused["error"], "it is not part of the prompt");
    }
}
