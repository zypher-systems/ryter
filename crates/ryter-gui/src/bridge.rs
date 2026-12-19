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

use ryter_app::{Engine, Prepared, Route, Slash, StartOpts, Work};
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
/// A form's values didn't check (0.79.0): `id`, the card, stays open, and
/// `message` says what is wrong, in ryter-app's words.
pub const CARD_WARN_EVENT: &str = "card_warn";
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

/// A project file for the read-only viewer, highlighted, or why not.
pub const FILE_VIEW_EVENT: &str = "file_view";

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
/// `slash::entries`), and the MCP servers' prompts (`slash::mcp_entries`).
pub const SLASH_EVENT: &str = "slash";
/// The project files that match an `@` mention being typed (#219).
pub const MENTIONS_EVENT: &str = "mentions";
/// The images and PDFs waiting to go with the next message (0.70.0):
/// `items`, each with its chip, label and thumbnail; `restore`, the words
/// of a message a model refused for its images, to put back in the box.
pub const ATTACHMENTS_EVENT: &str = "attachments";
/// A file is being dragged over the window (`true`), or no longer is.
pub const DROP_HOVER_EVENT: &str = "drop_hover";

/// The messages waiting their turn, oldest first: the chips above the box.
pub const QUEUE_EVENT: &str = "queue";
/// The Spend sheet (0.75.0): this session's spend, every way the shared
/// review groups it ([`spend_sheet`]), or why it can't be read.
pub const SPEND_EVENT: &str = "spend_view";
/// Where the Spend sheet's CSV went (`path`), or why not (`error`).
pub const SPEND_EXPORTED_EVENT: &str = "spend_exported";
/// What the sessions filter found in what was said (0.76.0): `query`, and
/// `hits`, each a session, its turn and the words around the match
/// ([`search_view`]).
pub const SEARCH_EVENT: &str = "session_search";
/// The effort chip's menu (0.77.0): the choices the mode's model takes,
/// and what is chosen now.
pub const EFFORT_EVENT: &str = "effort_menu";

/// What the window asks of the session.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// The page loaded (or reloaded): send it everything again.
    Hello,
    /// A message: a new turn, or, while one runs, a steer for its next
    /// round.
    Send(String),
    /// A message held until the turn under way is done (*Queue*,
    /// `Alt+Enter`); with none under way it is sent now.
    Queue(String),
    /// Take queued message `index` off the queue, if it is still `text`.
    Unqueue { index: usize, text: String },
    /// Send the palette its rows for your commands and skills.
    SlashList,
    /// Stop the running turn.
    Stop,
    /// `Esc`, as in the TUI: drop the newest queued message, one per
    /// press, and with none waiting stop the running turn.
    Escape,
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
    /// Look for words in what was said in this project's sessions (the
    /// sessions filter, 0.76.0).
    SearchSessions(String),
    /// Rename, pin or archive any row of the list (0.76.0): what is
    /// `None` stays as it is; an empty title gives the naming back.
    MarkSession {
        id: String,
        title: Option<String>,
        pinned: Option<bool>,
        archived: Option<bool>,
    },
    /// Reverse the last undo; `force` as for `Undo`.
    Redo { force: bool },
    /// Shrink the transcript now.
    Compact,
    /// `/btw`: a side question, between turns.
    Btw(String),
    /// The side question's popover closed while it was out: stop it.
    BtwStop,
    /// Ask for the context gauge, with what fills it.
    Context,
    /// `/spend`, or the spend chip: the Spend sheet's rows.
    Spend,
    /// The Spend sheet's Export CSV: to `~/.ryter/exports`.
    SpendExport,
    /// `ask`, `always` or `yolo`, for this session.
    SetTools(String),
    /// The effort chip was clicked (0.77.0): send its menu.
    EffortMenu,
    /// `/effort <words>`, typed or picked from the effort chip's menu: a
    /// choice for the next message or, with `session`, for the session.
    Effort(String),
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
    /// Show a file a reply or a tool row names (`src/a.rs:42`) in the
    /// read-only viewer: only one ryter-app's open check passes.
    ViewFile(String),
    /// Open a file in the user's editor, or with the system's opener, at
    /// a line: only one ryter-app's open check passes.
    OpenInEditor { path: String, line: Option<u32> },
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
    /// Commit these paths with this message, and the receipt when asked;
    /// `anyway` past the pre-commit secret check.
    Commit {
        paths: Vec<String>,
        message: String,
        receipt: bool,
        anyway: bool,
    },
    /// A change from the settings sheet: `{"do": ..., ...}`.
    Settings(Value),
    /// The project files for an `@` mention being typed: what follows `@`.
    Mentions(String),
    /// Files to send with the next message: dropped on the window, or
    /// chosen in the file dialog.
    AttachPaths(Vec<PathBuf>),
    /// `/attach <path>` typed in the window: a path from the project.
    AttachTyped(String),
    /// A pasted file's bytes, from the page: sniffed and sized here.
    AttachBytes(Vec<u8>),
    /// Ctrl+V with no image the page could read: the system clipboard's.
    PasteImage,
    /// Take attachment `id` out of the tray.
    RemoveAttachment(u32),
    /// Rewind to the start of turn `turn` (0.73.0): `scope` is `both`,
    /// `conversation` or `files`; `force` goes over the user's later edits
    /// to the files, as `/undo force` does.
    Rewind {
        turn: u64,
        scope: String,
        force: bool,
    },
    /// Fork session `id` (this one when `None`) before turn `upto` (the
    /// whole conversation when `None`), and go on in the fork.
    Fork {
        id: Option<String>,
        upto: Option<u64>,
    },
    /// Export session `id` (this one when `None`) as `md` or `json`, to
    /// `~/.ryter/exports`.
    Export { id: Option<String>, format: String },
    /// Ask for the session's turns and checkpoints again: the rewind
    /// picker, the bubbles' actions and the Changes sheet's scopes.
    RewindLists,
    /// The window is closing.
    Quit,
}

/// A question waiting on the person, and where its answer goes.
enum Pending {
    Permission(mpsc::Sender<Permission>),
    Plan(mpsc::Sender<PlanAnswer>),
    Question(mpsc::Sender<String>),
    /// A form (0.79.0): its fields, to check what the page sends back.
    Form(
        ryter_app::form::Form,
        mpsc::Sender<ryter_app::form::FormReply>,
    ),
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
    /// Where the turn stands: `busy` from a message handed over until its
    /// turn ends, `open` until it closes (ryter-app's queue rules).
    turn: ryter_app::TurnState,
    /// Follows the turn for its end, for `[ui] notify` (0.78.0).
    turn_watch: ryter_app::notify::TurnWatch,
    /// Messages held for after the turn under way, sent in order by the
    /// rules the TUI sends its own by.
    queue: ryter_app::MessageQueue,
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
    /// The images and PDFs waiting to go with the next message.
    tray: ryter_app::Attachments,
    /// What went with the last message, and its words, until the worker
    /// says it stored them: a model that refuses them gets the tray back,
    /// so the message can go again on another model.
    sent: crate::attach::Sent,
    /// The stop of the last side question (`/btw`) sent.
    btw_stop: Option<ryter_app::BtwStop>,
    /// The session's turns, as the worker last listed them (0.73.0): what a
    /// rewind may name and what "changes since turn N" compares with.
    turns: Vec<ryter_core::rewind::TurnInfo>,
    /// The session's checkpoints, newest first, as last listed: the only
    /// ones the Changes sheet's undo history compares with.
    checkpoints: Vec<ryter_core::rewind::CheckpointInfo>,
    /// The effort chosen with `/effort` or the chip (0.77.0), as the
    /// worker last said it: the next message's, and the session's.
    effort: (Option<String>, Option<String>),
}

/// Whether a product Ryter started is running: the window asks before it
/// closes, as the TUI does before it quits.
pub static PRODUCT_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Which session a window opens on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// A new one.
    New,
    /// The project's latest (`--continue`).
    Latest,
    /// This one (`--resume <id>`), when it is the project's.
    Id(String),
}

/// What [`StartOpts::session`] is for `open` in the project `cwd`, and the
/// notice to show when `--resume` named a session that isn't this
/// project's: a new session opens instead.
pub fn session_to_open(open: &Open, home: &Path, cwd: &Path) -> (Option<String>, Option<String>) {
    match open {
        Open::New => (None, None),
        Open::Latest => (Some("latest".to_string()), None),
        Open::Id(id) => match ryter_app::launch::session_here(home, cwd, id) {
            Ok(full) => (Some(full), None),
            Err(notice) => (None, Some(notice)),
        },
    }
}

/// Start the session for `dir` (the working directory when `None`) and run
/// its thread until the window closes.
pub fn spawn(dir: Option<PathBuf>, open: Open, choose: bool, app: AppHandle, cmds: Receiver<Cmd>) {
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
            let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
            let (session, notice) = session_to_open(&open, &config::home_dir(), &cwd);
            let opts = StartOpts {
                session,
                ..StartOpts::default()
            };
            let prepared = ryter_app::prepare(&opts).map_err(|e| e.to_string())?;
            // The log (0.68.0), in ~/.ryter/logs: off unless a level is set.
            ryter_app::diag::start(&prepared.home, &prepared.cfg, "window");
            let mut s = start(prepared, opts);
            // `--resume` named another project's session, or none: said
            // over the new one.
            s.warnings.extend(notice);
            Ok::<_, String>(s)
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
    // The turns, for the bubbles' rewind, edit and fork.
    let _ = engine.work.send(Work::ListTurns);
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
        turn: ryter_app::TurnState::default(),
        turn_watch: ryter_app::notify::TurnWatch::default(),
        queue: ryter_app::MessageQueue::new(),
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
        tray: ryter_app::Attachments::default(),
        sent: None,
        btw_stop: None,
        turns: Vec::new(),
        checkpoints: Vec::new(),
        effort: (None, None),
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
        send_queued(s, app);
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
    // The session's end is heard before the window goes, as in the TUI.
    s.engine
        .stopped
        .wait(ryter_core::hooks::end_wait(&s.cfg.hooks));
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
        "busy": s.turn.busy,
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
        "slash": slash_rows(s),
        // What waits beside the box, drawn again on a reload.
        "attachments": crate::attach::tray_json(&s.tray),
        // What waits its turn, drawn again on a reload.
        "queue": queue_json(&s.queue),
        // Rewind, fork and export in the TUI's words (0.73.0).
        "rewind": rewind_wording(),
        // The effort chosen for the next message or the session (0.77.0).
        "effort": effort_state(&s.effort.0, &s.effort.1),
    });
    let _ = app.emit(INIT_EVENT, &init);
    for ev in &s.log {
        let _ = app.emit(AGENT_EVENT, ev);
    }
    // The turns are not logged (each list replaces the last): the newest.
    let _ = app.emit(AGENT_EVENT, &json!({ "kind": "turns", "items": s.turns }));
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

/// The screen a `view_terminal_app` call read, as the TUI draws it under
/// its row: none for another tool, or a refusal.
fn screen_of(name: &str, output: &str, is_error: bool) -> Option<String> {
    (name == "view_terminal_app" && !is_error)
        .then(|| ryter_core::termview::screen_of(output))
        .flatten()
}

/// A held commit's head line and rows (0.80.0), as the TUI's commit panel
/// shows them.
fn commit_held_words(v: &mut Value, findings: &[ryter_core::secret_scan::SecretFinding]) {
    v["head"] = json!(ryter_app::wording::commit_held_head(findings.len()));
    v["rows"] = json!(ryter_app::wording::commit_held_rows(findings));
}

fn on_event(s: &mut Session, app: &AppHandle, ev: AgentEvent) {
    // The finished call's own words beside its outcome (a fetch's part of
    // the page), as the TUI puts them on its row.
    let mut note = None;
    // The screen a view read, for a monospace block under its row.
    let mut screen = None;
    s.turn.apply(&ev);
    // A turn's end may earn a notification (`[ui] notify`).
    if let Some(a) = s.turn_watch.on_event(&ev) {
        alert(s, app, a);
    }
    match &ev {
        AgentEvent::TurnStarted { .. } => {
            // The worker runs work in order: a turn starting after the
            // files were handed over is theirs.
            crate::attach::turn_started(&mut s.sent);
        }
        AgentEvent::TurnFinished { .. } | AgentEvent::Cancelled => {
            give_back(s, app);
            // A turn that ended leaves no question behind: whatever was
            // open is moot.
            close_all(s, app);
            let _ = app.emit(CHANGES_EVENT, &changes(&s.cwd));
            // The gauge as the provider last counted it, on the window of
            // the model that counted it, as the TUI's follows each call.
            let _ = s.engine.work.send(Work::Context);
            // The turn is numbered now: its bubble can be rewound to.
            let _ = s.engine.work.send(Work::ListTurns);
        }
        // Only a turn's own failure ends it; another piece of work failing
        // (a stop of the product) leaves the turn, its files and its
        // questions as they are.
        AgentEvent::Error { turn: true, .. } => {
            give_back(s, app);
            close_all(s, app);
            let _ = s.engine.work.send(Work::ListTurns);
        }
        // Compaction folds turns away: they show as "compacted" now.
        AgentEvent::Compacted { .. } => {
            let _ = s.engine.work.send(Work::ListTurns);
        }
        AgentEvent::Turns { items } => s.turns = items.clone(),
        AgentEvent::Effort { next, session } => s.effort = (next.clone(), session.clone()),
        AgentEvent::Checkpoints { items } => s.checkpoints = items.clone(),
        // A rewind of the conversation cut the transcript: the page draws
        // it again from the file, as on resume. Files rewound show in
        // the changes; either way the lists are read again.
        AgentEvent::Rewound { done, scope, .. } => {
            if *done {
                if scope.conversation() {
                    let id = s.session_id.clone();
                    reload(s, app, &id, "", false);
                }
                let _ = app.emit(CHANGES_EVENT, &changes(&s.cwd));
            }
            let _ = s.engine.work.send(Work::ListTurns);
            let _ = s.engine.work.send(Work::ListCheckpoints);
        }
        // The fork is the session now: its conversation, drawn as a
        // resumed one is, in the fork's own mode and auto (the worker puts
        // them on with no event of its own). Its `Session` event follows.
        AgentEvent::Forked { id, .. } => {
            reload(s, app, id, FORKED_LINE, true);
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
        // Kept for the settings sheet, which can open after the event; its
        // prompts are palette rows, and its resources `@` rows (0.79.0).
        AgentEvent::McpStatus { servers } => {
            let prompts_before = mcp_prompts(&s.mcp_status);
            s.mcp_status = servers.clone();
            if mcp_prompts(&s.mcp_status) != prompts_before {
                let _ = app.emit(SLASH_EVENT, &slash_rows(s));
            }
        }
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
            s.turns.clear();
            s.checkpoints.clear();
            let _ = s.engine.work.send(Work::ListTurns);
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
                screen = screen_of(&name, output, *is_error);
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
    // A commit the secret check held, in the TUI's words: the head line
    // and one row a finding, never the value.
    if let AgentEvent::CommitHeld { findings } = &ev {
        commit_held_words(&mut v, findings);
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
        // The last cache miss and why (0.75.0), as the TUI's /context
        // notes it.
        v["cache_miss"] = json!(cache_miss_note(&s.home, &s.cwd, &s.session_id));
    }
    // The file a call works on, for its row's link to the viewer.
    if let AgentEvent::ToolCall { name, args, .. } = &ev {
        if let Some((path, line)) = ryter_app::open::tool_target(name, args) {
            v["open"] = json!({ "path": path, "line": line });
        }
    }
    // The images a message or a tool's result holds, as thumbnails: the
    // event names them; the bytes are the tray's that went, or the saved
    // transcript's.
    if let AgentEvent::Media { id, .. } = &ev {
        v["thumbs"] = json!(media_thumbs(s, id.as_deref()));
    }
    // A side question's line under its answer, in the TUI's words.
    if let AgentEvent::Btw {
        mode, model, usd, ..
    } = &ev
    {
        v["footer"] = json!(ryter_app::wording::btw_footer(mode.as_str(), model, *usd));
    }
    // The effort chip says what the status row says (0.77.0).
    if let AgentEvent::Effort { next, session } = &ev {
        v["status"] = json!(ryter_app::effort::status(
            next.as_deref(),
            session.as_deref()
        ));
    }
    // A stopped turn is said in the TUI's words (ryter-core's).
    if let AgentEvent::Cancelled = &ev {
        v["line"] = json!(ryter_core::stop::line(ryter_core::stop::Stop::Cancelled));
    }
    // A saved output is named in the TUI's words.
    if let AgentEvent::ToolOutputSaved { bytes, .. } = &ev {
        v["line"] = json!(ryter_app::wording::saved_output(*bytes));
    }
    // So are the values masked in a result (0.80.0).
    if let AgentEvent::ToolMasked { values, .. } = &ev {
        v["line"] = json!(ryter_app::wording::masked(*values));
    }
    // An export says where the file went, and what it may hold.
    if let AgentEvent::Exported { path, error, .. } = &ev {
        let (line, warning) = exported_line(path.as_deref(), error.as_deref());
        v["line"] = json!(line);
        v["warning"] = json!(warning);
    }
    if let Some(note) = note {
        v["note"] = json!(note);
    }
    if let Some(screen) = screen {
        v["screen"] = json!(screen);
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
        // A side question is the popover's, never the conversation's.
        AgentEvent::ToolLive { .. } | AgentEvent::ModelChecked { .. } | AgentEvent::Btw { .. } => {}
        // The lists are for now too: each replaces the last, and a
        // reloaded page is sent the newest turns (`send_init`).
        AgentEvent::Turns { .. } | AgentEvent::Checkpoints { .. } => {}
        // The effort is state, sent whole with `init`.
        AgentEvent::Effort { .. } => {}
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
    alert(s, app, ryter_app::notify::Alert::Question);
}

/// Tell the person of `a` when `[ui] notify` wants it: the window asks
/// for attention and a native notification shows, only while the window
/// isn't in front unless "only when unfocused" is off.
fn alert(s: &Session, app: &AppHandle, a: ryter_app::notify::Alert) {
    let mut window = crate::notify::Window(app);
    // Asking the window whether it's in front costs a trip to the main
    // thread: only when the answer counts.
    if ryter_app::notify::Level::parse(&s.cfg.ui.notify) == ryter_app::notify::Level::Off {
        return;
    }
    let focused = window.focused();
    crate::notify::alert(&s.cfg.ui, focused, a, &s.session_title, &mut window);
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
                // What a yes runs, where the TUI's card says it in its own
                // words: the browser's (view_page), the terminal viewer's
                // (view_terminal_app), an MCP tool's.
                "risk": match tool.as_str() {
                    "use_tool" => Some(ryter_app::wording::mcp_card_note(strict)),
                    other => ryter_core::tools::card_note(other),
                },
                // An MCP tool's card names the call as the TUI's title does:
                // `call  github · create_issue`.
                "label": (tool == "use_tool").then(|| format!(
                    "{}  {}",
                    ryter_app::wording::MCP_CARD_VERB,
                    summary.lines().next().unwrap_or("")
                )),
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
        // The card's fields and words are ryter-app's, as the TUI's are.
        UserRequest::Form {
            title,
            message,
            form,
            reply,
        } => {
            let state = ryter_app::form::FormState::new(title, message, form.clone());
            (state.card(), Pending::Form(form, reply))
        }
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
    s.turn.reset();
    drop_queue(s, app);
    let _ = s.engine.work.send(Work::New);
}

/// The conversation the page shows now, with the mode, auto and what the
/// session had cost: on resume and on a new session.
fn emit_history(s: &Session, app: &AppHandle) {
    emit_history_line(s, app, None);
}

/// [`emit_history`], with the line drawn under it: `None` for the page's
/// own ("— resumed —"), empty for none.
fn emit_history_line(s: &Session, app: &AppHandle, line: Option<&str>) {
    let _ = app.emit(
        HISTORY_EVENT,
        &json!({
            "items": s.history,
            "mode": s.mode,
            "auto": s.auto,
            "spend": spend_json(s.spend),
            "line": line,
        }),
    );
}

/// The line under a fork's conversation, where a resumed one says
/// "— resumed —".
const FORKED_LINE: &str = "— forked —";

/// What a saved session shows, read from its files: its conversation,
/// what it has cost, and the mode and auto it runs in (as the worker puts
/// them on when it goes on in it: a session with no mode opens in build).
struct SavedView {
    history: Vec<Value>,
    spend: ryter_app::saved::Spend,
    mode: Role,
    auto: bool,
}

/// [`SavedView`] of session `id`; `None` when it is not one of this
/// project's.
fn saved_view(home: &Path, cwd: &Path, id: &str) -> Option<SavedView> {
    let info = ryter_core::session::Session::list(home, cwd)
        .ok()?
        .into_iter()
        .find(|i| i.meta.id.to_string() == id)?;
    Some(SavedView {
        history: history_of(&info.dir.join("transcript.jsonl")),
        spend: ryter_app::saved::spend(&info.meta),
        mode: info.meta.mode.map_or(Role::Build, Role::hat),
        auto: info.meta.auto,
    })
}

/// Draw session `id` again from its files (after a rewind cut its
/// conversation, or once a fork is the session): the page's log starts
/// over, as on resume. `line` goes under it. `take_mode` (a fork, which
/// may be of another session than the one shown) takes the session's
/// saved mode and auto too, as the worker does when it goes on in it and
/// as resume does here; a rewind of the session shown keeps the window's.
fn reload(s: &mut Session, app: &AppHandle, id: &str, line: &str, take_mode: bool) {
    let Some(view) = saved_view(&s.home, &s.cwd, id) else {
        return;
    };
    s.log.clear();
    s.history = view.history;
    s.spend = view.spend;
    if take_mode {
        s.mode = view.mode;
        s.auto = view.auto;
    }
    emit_history_line(s, app, Some(line));
}

/// Rewind, fork and export in the TUI's words, for the page (ryter-app's
/// wording): the prompt cache line, the three choices, the greyed word for
/// a compacted turn, the fork's and the export's lines.
fn rewind_wording() -> Value {
    use ryter_app::wording as w;
    json!({
        "cache": w::REWIND_CACHE,
        "choices": w::REWIND_CHOICES
            .iter()
            .map(|(value, label)| json!({ "value": value, "label": label }))
            .collect::<Vec<_>>(),
        "compacted": w::REWIND_COMPACTED,
        "fork_no_checkpoints": w::FORK_NO_CHECKPOINTS,
        "export_warning": w::EXPORT_WARNING,
    })
}

/// The window's rewind as the worker's: `scope` read as the TUI reads it.
fn rewind_work(turn: u64, scope: &str, force: bool) -> Result<Work, String> {
    let scope = scope
        .parse::<ryter_core::rewind::RewindScope>()
        .map_err(|e| e.to_string())?;
    Ok(Work::Rewind {
        turn,
        scope,
        force,
        resend: None,
    })
}

/// Why turn `turn` can't be rewound to, when the last list says so: it was
/// folded into a compaction. Unknown turns go to the worker, which says.
fn not_rewindable(turns: &[ryter_core::rewind::TurnInfo], turn: u64) -> Option<String> {
    turns
        .iter()
        .find(|t| t.number == turn && !t.rewindable)
        .map(|_| {
            format!(
                "not rewound: turn {turn} was folded into a compaction ({}), so only its words are left.",
                ryter_app::wording::REWIND_COMPACTED
            )
        })
}

/// The export's line for the chat, and the warning beside a written file.
fn exported_line(path: Option<&str>, error: Option<&str>) -> (String, Option<&'static str>) {
    match (path, error) {
        (_, Some(why)) => (format!("not exported: {why}"), None),
        (Some(path), None) => (
            format!("exported to {path}"),
            Some(ryter_app::wording::EXPORT_WARNING),
        ),
        (None, None) => ("not exported".into(), None),
    }
}

/// What the Changes sheet compares with, for its scope: `turn` (the last
/// build turn's checkpoint), `since:<N>` (the checkpoint a rewind of files
/// to turn N goes back to), `checkpoint:<sha>` (one in the undo history)
/// or `uncommitted`. Only a turn or a checkpoint the last lists hold is
/// taken: nothing the page sends reaches git unchecked.
fn changes_base(
    scope: &str,
    last: Option<&str>,
    turns: &[ryter_core::rewind::TurnInfo],
    checkpoints: &[ryter_core::rewind::CheckpointInfo],
    cwd: &Path,
) -> Result<String, String> {
    if scope == "turn" {
        return last
            .map(str::to_string)
            .ok_or_else(|| "No build turn has changed files in this session yet.".to_string());
    }
    if let Some(n) = scope.strip_prefix("since:") {
        let n: u64 = n.parse().map_err(|_| format!("No turn called {n}."))?;
        return match turns.iter().find(|t| t.number == n) {
            Some(t) if !t.rewindable => Err(format!(
                "Turn {n} was folded into a compaction: its checkpoint isn't looked for."
            )),
            Some(t) => t
                .checkpoint
                .clone()
                .ok_or_else(|| format!("No build turn has changed files since turn {n} began.")),
            None => Err(format!("Turn {n} isn't in this session.")),
        };
    }
    if let Some(sha) = scope.strip_prefix("checkpoint:") {
        return checkpoints
            .iter()
            .find(|c| c.sha == sha)
            .map(|c| c.sha.clone())
            .ok_or_else(|| "That checkpoint is no longer kept.".to_string());
    }
    Ok(ryter_core::review::head_base(cwd))
}

/// The spend rows of session `id` of the project at `cwd`, as its log
/// holds them now (the worker appends a row before it sends the call's
/// event). A session with nothing written yet has none.
fn spend_rows(
    home: &Path,
    cwd: &Path,
    id: &str,
) -> Result<Vec<ryter_core::session::SpendRecord>, String> {
    // Only a plain id names a folder: nothing else is looked for.
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Ok(Vec::new());
    }
    let dir = home
        .join("sessions")
        .join(ryter_core::session::cwd_slug(cwd))
        .join(id);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    ryter_core::session::read_spend_log(&dir).map_err(|e| e.to_string())
}

/// A row of the Spend sheet: its name and cells (the shared review's
/// [`ryter_app::spend_view::cells`]), and its sub-rows.
fn spend_row(g: &ryter_app::spend_view::Group) -> Value {
    json!({
        "name": g.name,
        "cells": ryter_app::spend_view::cells(&g.figures),
        "estimated": g.figures.estimated,
        "sub": g.sub.iter().map(spend_row).collect::<Vec<_>>(),
    })
}

/// The Spend sheet: what the TUI's /spend and `ryter spend` say, from the
/// same view and in the same words. A review only: no limit, budget or
/// warning is in it. `view` is the shared view whole, as `ryter spend
/// --json` merges it.
fn spend_sheet(view: &ryter_app::spend_view::SpendView) -> Value {
    use ryter_app::spend_view as sv;
    let rows: std::collections::HashMap<&str, &[sv::Group]> =
        view.groupings().into_iter().collect();
    let groupings: Vec<Value> = sv::GROUPING_TITLES
        .iter()
        .map(|(key, title)| {
            json!({
                "key": key,
                "title": title,
                "rows": rows.get(key).copied().unwrap_or_default().iter().map(spend_row).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "calls": view.total.calls,
        "total": sv::usd_cell(&view.total),
        "total_cells": sv::cells(&view.total),
        "line": (view.total.calls > 0).then(|| sv::figures_line(&view.total)),
        "miss": view.last_cache_miss.as_ref().map(sv::last_miss_line),
        "unpriced": sv::unpriced_line(view),
        "estimated": view.total.estimated,
        "estimate_note": sv::ESTIMATE_NOTE,
        "nothing": sv::NOTHING_YET,
        "columns": sv::COLUMNS,
        "groupings": groupings,
        "view": view,
    })
}

/// The Spend sheet's line for its CSV export.
fn spend_exported(written: Result<PathBuf, String>) -> Value {
    match written {
        Ok(path) => json!({ "path": path.display().to_string() }),
        Err(why) => json!({ "error": format!("not exported: {why}") }),
    }
}

/// The Context sheet's cache note: the session's last cache miss and why,
/// in the words `ryter spend` and the TUI's /context use. None with no
/// miss (or nothing spent).
fn cache_miss_note(home: &Path, cwd: &Path, id: &str) -> Option<String> {
    let rows = spend_rows(home, cwd, id).ok()?;
    ryter_app::spend_view::SpendView::of(&rows)
        .last_cache_miss
        .as_ref()
        .map(ryter_app::spend_view::last_miss_line)
}

/// A session's spend as the page keeps it: a number, and whether some
/// call had no price.
fn spend_json(sp: ryter_app::saved::Spend) -> Value {
    json!({ "usd": sp.usd.unwrap_or(0.0), "unknown": sp.unknown })
}

/// The tray, to the page; `restore`: the words of a message that comes back.
fn emit_tray(s: &Session, app: &AppHandle, restore: Option<&str>) {
    let mut v = crate::attach::tray_json(&s.tray);
    if let Some(text) = restore {
        v["restore"] = json!(text);
    }
    let _ = app.emit(ATTACHMENTS_EVENT, &v);
}

/// The turn that carried the files ended before the worker stored them (a
/// model without vision refused it, before anything was sent): the files
/// go back beside the box, with the message's words, to send again on
/// another model. An error before that turn started (a failed reconnect
/// queued ahead of it) gives nothing back. The refusal comes at once, so
/// the tray is still empty then; one filled since is left as it is.
fn give_back(s: &mut Session, app: &AppHandle) {
    if let Some(text) = crate::attach::take_back(&mut s.tray, &mut s.sent) {
        emit_tray(s, app, Some(&text));
    }
}

/// The thumbnails for a media event: the user's own files are the tray
/// that went; a tool's are read from the saved transcript.
fn media_thumbs(s: &mut Session, id: Option<&str>) -> Vec<Value> {
    match id {
        None => match s.sent.take() {
            Some(h) => {
                let parts = h.tray.parts();
                crate::attach::thumbs(&parts)
            }
            None => Vec::new(),
        },
        Some(id) => {
            let Some(info) = ryter_core::session::Session::list(&s.home, &s.cwd)
                .ok()
                .and_then(|l| {
                    l.into_iter()
                        .find(|i| i.meta.id.to_string() == s.session_id)
                })
            else {
                return Vec::new();
            };
            crate::attach::thumbs(&crate::attach::tool_parts(
                &info.dir.join("transcript.jsonl"),
                id,
            ))
        }
    }
}

/// Drop every open card. Their senders go with them: the agent reads a
/// dropped permission as no, a dropped plan as rejected.
fn close_all(s: &mut Session, app: &AppHandle) {
    for (id, _) in s.open.drain(..) {
        let _ = app.emit(ASK_DONE_EVENT, &json!({ "id": id }));
    }
    s.pending.clear();
}

/// A message from the box: Enter (`hold` false) or *Queue* / `Alt+Enter`
/// (`hold` true). Where it goes, steered into the running turn, held on
/// the queue or sent as a new turn, is ryter-app's rule, the one the TUI
/// follows. A slash line is read as the TUI reads it (ryter-app's
/// `slash`); the page ran its own commands before sending, and a command
/// is never held, as in the TUI.
fn message(s: &mut Session, app: &AppHandle, text: &str, hold: bool) {
    let text = text.trim().to_string();
    if text.is_empty() && s.tray.is_empty() {
        return;
    }
    let route = s.queue.route(s.turn, hold && !text.starts_with('/'));
    // A steer or a held message is words only: its words go, and the
    // images wait in the tray for a new message.
    if route != Route::Send && text.is_empty() {
        return say(app, crate::attach::NOT_WHILE_BUSY, Some("warn"));
    }
    let resolved = if text.is_empty() {
        Slash::Text
    } else {
        ryter_app::slash::resolve(&commands(s).load(), &text)
    };
    let (shown, text) = match resolved {
        Slash::Text => (text.clone(), text),
        Slash::Run(e) => {
            for n in &e.notices {
                say(app, n, None);
            }
            (e.shown, e.prompt)
        }
        Slash::Removed(hint) => return say(app, &hint, Some("warn")),
        // An MCP server's prompt (0.79.0): the worker gets its text from
        // the server (`prompts/get`) and sends that as the message. It
        // can't steer or wait on the queue, which hold words only.
        Slash::McpPrompt(call) => {
            if route != Route::Send {
                let name = ryter_core::mcp::prompt_command(&call.server, &call.prompt);
                return say(
                    app,
                    &ryter_app::slash::mcp_prompt_waits(&name),
                    Some("warn"),
                );
            }
            let _ = app.emit(SENT_EVENT, &json!({ "text": call.shown, "steer": false }));
            return start_mcp_prompt(s, app, call);
        }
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
    match route {
        Route::Steer => {
            let _ = app.emit(SENT_EVENT, &json!({ "text": shown, "steer": true }));
            // Read at the turn's next round (#131), as in the TUI.
            s.engine.steer.push(text);
        }
        Route::Queue => {
            s.queue.push(text);
            say(app, &ryter_app::queue::queued_line(s.queue.len()), None);
            emit_queue(s, app);
            // Only a held message leaves the tray behind: one sent now
            // takes it (`start_turn`), so the page can't say this itself.
            if let Some(line) = files_left(route, s.tray.is_empty()) {
                say(app, line, Some("warn"));
            }
        }
        Route::Send => {
            let _ = app.emit(SENT_EVENT, &json!({ "text": shown, "steer": false }));
            start_turn(s, app, text);
        }
    }
}

/// What to say of the tray's files when a message goes by `route`: a
/// queued one leaves them for the next message; one sent now takes them.
fn files_left(route: Route, tray_empty: bool) -> Option<&'static str> {
    (route == Route::Queue && !tray_empty).then_some(crate::attach::NOT_QUEUED)
}

/// Hand `text` to the worker as a new turn. The tray goes with it; a copy
/// is kept until the worker stores it (see `give_back`).
fn start_turn(s: &mut Session, app: &AppHandle, text: String) {
    let attachments = crate::attach::hand_over(&mut s.tray, &mut s.sent, &text);
    if !attachments.is_empty() {
        emit_tray(s, app, None);
    }
    s.turn.sent();
    let _ = s.engine.work.send(Work::Turn {
        text,
        attachments,
        reply: None,
        inbound: None,
    });
}

/// Hand an MCP prompt to the worker, with the tray, as [`start_turn`]
/// hands a message. A prompt that can't be had starts no turn: its files
/// and its line come back (`give_back` on its error), as for a model that
/// refused them.
fn start_mcp_prompt(s: &mut Session, app: &AppHandle, call: ryter_app::slash::McpPromptCall) {
    let attachments = crate::attach::hand_over(&mut s.tray, &mut s.sent, &call.shown);
    if !attachments.is_empty() {
        crate::attach::turn_started(&mut s.sent);
        emit_tray(s, app, None);
    }
    s.turn.sent();
    let _ = s.engine.work.send(Work::McpPrompt { call, attachments });
}

/// The palette's rows: your commands and skills, then the prompts of the
/// MCP servers that are up, as the TUI's palette lists them.
fn slash_rows(s: &Session) -> Vec<ryter_app::slash::Entry> {
    palette_rows(&commands(s).load(), &s.mcp_status)
}

fn palette_rows(
    catalog: &ryter_core::SlashCatalog,
    status: &[ryter_core::McpServerStatus],
) -> Vec<ryter_app::slash::Entry> {
    let mut rows = ryter_app::slash::entries(catalog);
    rows.extend(ryter_app::slash::mcp_entries(&mcp_prompts(status)));
    rows
}

/// Every prompt the servers that are up offer.
fn mcp_prompts(status: &[ryter_core::McpServerStatus]) -> Vec<ryter_core::mcp::McpPrompt> {
    status.iter().flat_map(|m| m.prompts.clone()).collect()
}

/// Every resource the servers that are up offer, for `@`.
fn mcp_resources(status: &[ryter_core::McpServerStatus]) -> Vec<ryter_core::mcp::McpResource> {
    status.iter().flat_map(|m| m.resources.clone()).collect()
}

/// The oldest queued message, sent as a turn of its own once none is
/// under way: ryter-app's rule, the TUI's `send_queued`. A queued message
/// is words only: the tray waits for the next message typed.
fn send_queued(s: &mut Session, app: &AppHandle) {
    let Some(text) = take_queued(&mut s.queue, &mut s.turn) else {
        return;
    };
    let _ = app.emit(SENT_EVENT, &json!({ "text": text, "steer": false }));
    emit_queue(s, app);
    let _ = s.engine.work.send(Work::Turn {
        text,
        attachments: Vec::new(),
        reply: None,
        inbound: None,
    });
}

/// Stop the running turn, if one runs.
fn stop(s: &mut Session, app: &AppHandle) {
    if s.turn.busy {
        s.engine.cancel.cancel();
        close_all(s, app);
    }
}

/// `Esc` with messages queued: the newest comes off, and the line to say;
/// none when none waits, and `Esc` stops the turn instead (the TUI's
/// `drop_last_queued`).
fn drop_last(queue: &mut ryter_app::MessageQueue) -> Option<String> {
    queue.pop_back()?;
    Some(ryter_app::queue::dropped_last_line(queue.len()))
}

/// The next queued message to send now, if any, with the turn marked as
/// handed over, so the one after it waits for its end.
fn take_queued(
    queue: &mut ryter_app::MessageQueue,
    turn: &mut ryter_app::TurnState,
) -> Option<String> {
    let text = queue.next(*turn)?;
    turn.sent();
    Some(text)
}

/// The queue as the page draws it: each message, and its one short line.
fn queue_json(q: &ryter_app::MessageQueue) -> Value {
    Value::Array(
        q.iter()
            .map(|t| json!({ "text": t, "line": ryter_app::queue::one_line(t) }))
            .collect(),
    )
}

fn emit_queue(s: &Session, app: &AppHandle) {
    let _ = app.emit(QUEUE_EVENT, &queue_json(&s.queue));
}

/// A new or resumed session drops what was queued in the one before, as
/// the TUI's `/new` and resume do, and says so.
fn drop_queue(s: &mut Session, app: &AppHandle) {
    let n = s.queue.clear();
    if let Some(line) = ryter_app::queue::dropped_line(n) {
        say(app, &line, None);
        emit_queue(s, app);
    }
}

fn on_cmd(s: &mut Session, app: &AppHandle, c: Cmd) {
    match c {
        Cmd::Hello => send_init(s, app),
        Cmd::SlashList => {
            let _ = app.emit(SLASH_EVENT, &slash_rows(s));
        }
        Cmd::Send(text) => message(s, app, &text, false),
        Cmd::Queue(text) => message(s, app, &text, true),
        Cmd::Unqueue { index, text } => {
            if s.queue.remove(index, &text).is_some() {
                emit_queue(s, app);
            }
        }
        Cmd::Stop => stop(s, app),
        Cmd::Escape => {
            if let Some(line) = drop_last(&mut s.queue) {
                say(app, &line, None);
                emit_queue(s, app);
            } else {
                stop(s, app);
            }
        }
        Cmd::NewSession => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            new_session(s, app);
        }
        Cmd::Resume(id) => {
            if s.turn.busy {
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
            s.turn.reset();
            drop_queue(s, app);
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
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Undo { force });
        }
        Cmd::Model { connection, model } => {
            if s.turn.busy {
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
            if s.turn.busy && id == s.session_id {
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
        Cmd::SearchSessions(query) => {
            // A first search reads every transcript: off this thread, so a
            // Stop or a Send never waits behind it. The page drops an
            // answer to a query it no longer shows.
            let (home, cwd, app) = (s.home.clone(), s.cwd.clone(), app.clone());
            thread::spawn(move || {
                let _ = app.emit(SEARCH_EVENT, &search_view(&home, &cwd, &query));
            });
        }
        Cmd::MarkSession {
            id,
            title,
            pinned,
            archived,
        } => match mark_session(s, &id, title, pinned, archived) {
            Ok(rows) => {
                let _ = app.emit(SESSIONS_EVENT, &rows);
            }
            Err(e) => notice(app, &e),
        },
        Cmd::Redo { force } => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Redo { force });
        }
        Cmd::Compact => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Compact);
        }
        Cmd::Context => {
            let _ = s.engine.work.send(Work::Context);
        }
        Cmd::Spend => {
            let sheet = match spend_rows(&s.home, &s.cwd, &s.session_id) {
                Ok(rows) => spend_sheet(&ryter_app::spend_view::SpendView::of(&rows)),
                Err(why) => json!({ "error": why }),
            };
            let _ = app.emit(SPEND_EVENT, &sheet);
        }
        Cmd::SpendExport => {
            let written = spend_rows(&s.home, &s.cwd, &s.session_id).and_then(|rows| {
                ryter_app::spend_view::export_csv(
                    &s.home,
                    &s.session_id,
                    &ryter_app::spend_view::SpendView::of(&rows),
                )
            });
            let _ = app.emit(SPEND_EXPORTED_EVENT, &spend_exported(written));
        }
        Cmd::Btw(question) => {
            // Between turns only, as in the TUI: a line now steers the turn.
            if s.turn.busy {
                return notice(app, ryter_app::wording::BTW_BUSY);
            }
            let question = question.trim().to_string();
            if question.is_empty() {
                return notice(app, ryter_app::wording::BTW_EMPTY);
            }
            let model = btw_model(s);
            let _ = app.emit(
                AGENT_EVENT,
                &json!({
                    "kind": "btw_waiting",
                    "question": question,
                    "line": ryter_app::wording::btw_waiting(s.mode.as_str(), &model),
                }),
            );
            let stop = ryter_app::BtwStop::new();
            s.btw_stop = Some(stop.clone());
            let _ = s.engine.work.send(Work::Btw { question, stop });
        }
        Cmd::BtwStop => {
            if let Some(stop) = s.btw_stop.take() {
                stop.stop(&s.engine.cancel, s.turn.busy);
            }
        }
        Cmd::SetTools(mode) => match ryter_core::ToolsMode::parse(&mode) {
            Some(m) => {
                s.tools_mode = m.as_str().to_string();
                let _ = s.engine.work.send(Work::SetTools { mode: m });
            }
            None => notice(app, &format!("No tools mode called {mode}.")),
        },
        Cmd::EffortMenu => {
            let (connection, model) = mode_seat(s);
            let menu = effort_menu(
                &s.home,
                &s.cfg,
                &connection,
                &model,
                (&s.effort.0, &s.effort.1),
            );
            let _ = app.emit(EFFORT_EVENT, &menu);
        }
        Cmd::Effort(args) => {
            let (connection, model) = mode_seat(s);
            match effort_work(&s.home, &s.cfg, &connection, &model, &args) {
                Ok((work, lines)) => {
                    let _ = s.engine.work.send(work);
                    for line in lines {
                        say(app, &line, None);
                    }
                }
                Err(why) => say(app, &why, Some("warn")),
            }
        }
        Cmd::StopProduct => {
            let _ = s.engine.work.send(Work::StopProduct { reply: None });
        }
        Cmd::ChangesView(scope) => {
            let base = changes_base(
                &scope,
                s.checkpoint.as_deref(),
                &s.turns,
                &s.checkpoints,
                &s.cwd,
            );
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
        Cmd::ViewFile(target) => {
            // On a thread of its own: reading and colouring half a megabyte
            // takes a moment, and the session's events don't wait for it.
            // The answer names the target it is for, so the window shows
            // only the file it asked for last.
            let (cwd, shown, app) = (s.cwd.clone(), shown_files(&s.ctx_parts), app.clone());
            thread::spawn(move || {
                let mut view = file_view(&cwd, &shown, &target);
                view["target"] = json!(target);
                let _ = app.emit(FILE_VIEW_EVENT, &view);
            });
        }
        Cmd::OpenInEditor { path, line } => {
            // On a thread of its own: the system's opener may take a moment
            // to answer, and the session's events don't wait for it.
            let (cwd, shown, app) = (s.cwd.clone(), shown_files(&s.ctx_parts), app.clone());
            thread::spawn(move || {
                let said = open_in_editor(
                    &cwd,
                    &shown,
                    &path,
                    line,
                    |k| std::env::var(k).ok(),
                    &spawn_editor,
                    &|p| ryter_core::page::open(p),
                );
                if let Err(e) = said {
                    notice(&app, &e);
                }
            });
        }
        Cmd::Revert { base, path } => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::Revert { base, path });
        }
        Cmd::RevertHunk { base, path, hunk } => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            let _ = s.engine.work.send(Work::RevertHunk { base, path, hunk });
        }
        Cmd::Mentions(query) => {
            let generation = s.mention_index.generation();
            let found = mention_matches(
                &s.mention_index,
                &s.cwd,
                &query,
                &mcp_resources(&s.mcp_status),
            );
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
            anyway,
        } => {
            if s.turn.busy {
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
            let _ = s.engine.work.send(Work::Commit {
                paths,
                message,
                anyway,
            });
        }
        Cmd::Settings(v) => settings::act(s, app, &v),
        Cmd::AttachPaths(paths) => {
            let errs = crate::attach::attach_paths(&mut s.tray, &paths);
            emit_tray(s, app, None);
            if !errs.is_empty() {
                notice(app, &errs.join("\n"));
            }
        }
        Cmd::AttachTyped(text) => {
            let path = crate::attach::typed_path(&text, &s.cwd);
            let added = s.tray.attach_path(&path).map(|_| ());
            emit_tray(s, app, None);
            if let Err(e) = added {
                notice(app, &e);
            }
        }
        Cmd::AttachBytes(bytes) => {
            // Named and numbered as the TUI's paste names them; what the
            // bytes are is read from them, not from the page.
            let clip = ryter_app::attach::FixedClipboard(Some(bytes));
            let added = s.tray.paste(&clip).map(|_| ());
            emit_tray(s, app, None);
            if let Err(e) = added {
                notice(app, &e);
            }
        }
        Cmd::PasteImage => {
            let added = s.tray.paste(&ryter_app::SystemClipboard::new()).map(|_| ());
            emit_tray(s, app, None);
            if let Err(e) = added {
                notice(app, &e);
            }
        }
        Cmd::RemoveAttachment(id) => {
            s.tray.remove(id);
            emit_tray(s, app, None);
        }
        Cmd::Rewind { turn, scope, force } => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            if let Some(why) = not_rewindable(&s.turns, turn) {
                return say(app, &why, Some("warn"));
            }
            match rewind_work(turn, &scope, force) {
                Ok(w) => {
                    let _ = s.engine.work.send(w);
                }
                Err(e) => notice(app, &e),
            }
        }
        Cmd::Fork { id, upto } => {
            if s.turn.busy {
                return notice(app, "A turn is running: stop it first.");
            }
            drop_queue(s, app);
            let _ = s.engine.work.send(Work::Fork { id, upto });
        }
        Cmd::Export { id, format } => match format.parse::<ryter_core::rewind::ExportFormat>() {
            Ok(format) => {
                let _ = s.engine.work.send(Work::Export {
                    id,
                    format,
                    path: None,
                });
            }
            Err(e) => notice(app, &e.to_string()),
        },
        Cmd::RewindLists => {
            let _ = s.engine.work.send(Work::ListTurns);
            let _ = s.engine.work.send(Work::ListCheckpoints);
        }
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

/// A card's answer as the window sends it: `"allow"`, `"always"`, or a
/// no — `"deny"`, or `{"deny": "<reason>"}` from "No, and say why…".
/// Anything else is a no too.
fn permission_answer(answer: &Value) -> Permission {
    match answer.as_str() {
        Some("allow") => Permission::Allow,
        Some("always") => Permission::Always,
        _ => Permission::Deny(
            answer
                .get("deny")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(String::from),
        ),
    }
}

fn answer_card(s: &mut Session, app: &AppHandle, id: u64, answer: &Value) {
    // A form whose values don't check stays open, and the page is told why.
    if let Some(Pending::Form(form, _)) = s.pending.get(&id) {
        if let Err(why) = form_answer(form, answer) {
            let _ = app.emit(CARD_WARN_EVENT, &json!({ "id": id, "message": why }));
            return;
        }
    }
    let Some(pending) = s.pending.remove(&id) else {
        return;
    };
    s.open.retain(|(i, _)| *i != id);
    match pending {
        Pending::Permission(tx) => {
            let _ = tx.send(permission_answer(answer));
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
        Pending::Form(form, tx) => {
            let _ =
                tx.send(form_answer(&form, answer).unwrap_or(ryter_app::form::FormReply::Cancel));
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

/// What the page sent for a form: `"decline"`, `"cancel"`, or
/// `{"values": {…}}`, checked against the form's fields.
fn form_answer(
    form: &ryter_app::form::Form,
    answer: &Value,
) -> Result<ryter_app::form::FormReply, String> {
    match answer.as_str() {
        Some("decline") => Ok(ryter_app::form::FormReply::Decline),
        Some(_) => Ok(ryter_app::form::FormReply::Cancel),
        None => ryter_app::form::reply_from_values(form, &answer["values"]),
    }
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
/// The model the mode on runs on: the one a side question goes to.
fn btw_model(s: &Session) -> String {
    let seats = mode_models(s);
    seats[s.mode.as_str()]["model"]
        .as_str()
        .unwrap_or(&s.model)
        .to_string()
}

/// The connection and model the mode on runs on: the one the effort chip
/// offers levels for.
fn mode_seat(s: &Session) -> (String, String) {
    let seats = mode_models(s);
    let seat = &seats[s.mode.as_str()];
    let field = |k: &str, or: &str| seat[k].as_str().unwrap_or(or).to_string();
    (field("connection", &s.connection), field("model", &s.model))
}

/// The effort chosen, as the page keeps it: each scope's choice and the
/// status row's words for them.
fn effort_state(next: &Option<String>, session: &Option<String>) -> Value {
    json!({
        "next": next,
        "session": session,
        "status": ryter_app::effort::status(next.as_deref(), session.as_deref()),
    })
}

/// The effort chip's menu: `auto`, each level `model` takes on
/// `connection` (ryter-app's [`ryter_app::effort::levels`], the levels the
/// TUI's `/models` `Tab` cycles), then the model's own, each in the TUI's
/// words, with what is chosen for the next message and the session.
fn effort_menu(
    home: &Path,
    cfg: &Config,
    connection: &str,
    model: &str,
    chosen: (&Option<String>, &Option<String>),
) -> Value {
    use ryter_app::effort::label;
    let row = |c: Option<&str>| json!({ "choice": c, "label": label(c) });
    let mut choices = vec![row(None)];
    choices.extend(
        ryter_app::effort::levels(home, cfg, connection, model)
            .iter()
            .map(|l| row(Some(l.as_str()))),
    );
    choices.push(row(Some("default")));
    json!({
        "connection": connection,
        "model": model,
        "choices": choices,
        "state": effort_state(chosen.0, chosen.1),
        "usage": ryter_app::effort::USAGE,
    })
}

/// `/effort <args>` as the worker's work, and the lines the chat shows
/// (the confirmation, and what a level `model` doesn't take is sent as):
/// the TUI's words. `Err` is what is said for words that don't read.
fn effort_work(
    home: &Path,
    cfg: &Config,
    connection: &str,
    model: &str,
    args: &str,
) -> Result<(Work, Vec<String>), String> {
    let (scope, choice) = ryter_app::effort::parse(args)?;
    let mut lines = vec![ryter_app::effort::confirmation(scope, choice.as_deref())];
    lines.extend(ryter_app::effort::fit_note(
        home,
        cfg,
        connection,
        model,
        choice.as_deref(),
    ));
    Ok((Work::SetEffort { scope, choice }, lines))
}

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
    /// Kept out of every `/storage` cleanup; listed first.
    pinned: bool,
    /// Out of the way: the page lists it under *Archived*.
    archived: bool,
}

/// Every session of the project with something said in it: pinned ones
/// first, then newest first. No cap: the page shows them a page at a time
/// (*Show more*), and the archived ones under their own disclosure.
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
            pinned: i.meta.pinned,
            archived: i.meta.archived,
        })
        .collect();
    sort_rows(&mut rows);
    rows
}

/// The sessions filter's hits for `query` in the project `cwd`
/// (ryter-core's `Session::search`): each with its session, title, turn,
/// who said it, and the words around the match cut in three (`before`,
/// `matched`, `after`), so the page marks the match without counting
/// characters.
fn search_view(home: &Path, cwd: &Path, query: &str) -> Value {
    let hits = match ryter_core::session::Session::search(home, cwd, query) {
        Ok(h) => h,
        Err(e) => {
            return json!({ "query": query, "hits": [], "error": format!("Couldn't search the sessions: {e}") });
        }
    };
    let hits: Vec<Value> = hits
        .into_iter()
        .map(|h| {
            let chars: Vec<char> = h.snippet.chars().collect();
            let start = h.matched.start.min(chars.len());
            let end = h.matched.end.clamp(start, chars.len());
            let part = |r: std::ops::Range<usize>| chars[r].iter().collect::<String>();
            json!({
                "session": h.session,
                "title": h.title,
                "turn": h.turn,
                "role": h.role,
                "before": part(0..start),
                "matched": part(start..end),
                "after": part(end..chars.len()),
                "updated_ms": h.at.parse::<u64>().unwrap_or(0),
                "pinned": h.pinned,
                "archived": h.archived,
            })
        })
        .collect();
    json!({ "query": query, "hits": hits })
}

/// [`Cmd::MarkSession`] on the session thread: [`mark_rows`], the open
/// session's part handed to the worker, and its title on the title bar.
fn mark_session(
    s: &mut Session,
    id: &str,
    title: Option<String>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<Vec<SessionRow>, String> {
    let (rows, work) = mark_rows(
        &s.home,
        &s.cwd,
        &s.session_id,
        id,
        title.as_deref(),
        pinned,
        archived,
    )?;
    if let Some(w) = work {
        if let Work::MarkSession { title: Some(t), .. } = &w {
            if !t.is_empty() {
                s.session_title = t.clone();
            }
        }
        let _ = s.engine.work.send(w);
    }
    Ok(rows)
}

/// Rename, pin or archive session `id` of the project `cwd`. The open
/// session (`open_id`) is the worker's to change, through its own copy:
/// the [`Work`] for it is returned, and the rows show the change now,
/// before the worker writes it. Any other is changed here, at once, so
/// the rows read it back. Returns the rows to draw, or what went wrong.
fn mark_rows(
    home: &Path,
    cwd: &Path,
    open_id: &str,
    id: &str,
    title: Option<&str>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> Result<(Vec<SessionRow>, Option<Work>), String> {
    let title = title.map(str::trim);
    let found = ryter_core::session::Session::find(home, Some(cwd), id)
        .map_err(|e| format!("Couldn't find it: {e}"))?;
    let full = found.meta.id.to_string();
    if full != open_id {
        let dir = found.dir.clone();
        drop(found);
        ryter_core::session::Session::mark_at(&dir, title, pinned, archived)
            .map_err(|e| format!("The session wasn't changed: {e}"))?;
        return Ok((sessions(home, cwd), None));
    }
    let work = Work::MarkSession {
        dir: found.dir.clone(),
        title: title.map(str::to_string),
        pinned,
        archived,
    };
    let mut rows = sessions(home, cwd);
    for r in rows.iter_mut().filter(|r| r.id == full) {
        if let Some(t) = title.filter(|t| !t.is_empty()) {
            r.title = t.to_string();
        }
        if let Some(p) = pinned {
            r.pinned = p;
        }
        if let Some(a) = archived {
            r.archived = a;
        }
    }
    sort_rows(&mut rows);
    Ok((rows, Some(work)))
}

/// Pinned rows first, then newest first.
fn sort_rows(rows: &mut [SessionRow]) {
    rows.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then(b.updated_ms.cmp(&a.updated_ms))
    });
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

/// A code block's runs for the window: `{lang, skipped, rows}`, each row a
/// list of `[text, slot]` pairs, where the slot names the CSS class
/// (`syn-<slot>`) the stylesheet colours in the window's theme. The same
/// highlighter and slots the TUI's code blocks use.
pub fn highlight_view(lang: Option<&str>, hint: Option<&str>, code: &str) -> Value {
    let lines: Vec<String> = code.split('\n').map(str::to_string).collect();
    let h = ryter_app::highlight::highlight(lang, hint, &lines);
    let rows: Vec<Value> = h
        .rows
        .iter()
        .map(|row| {
            Value::Array(
                row.iter()
                    .map(|span| json!([span.text, span.slot.name()]))
                    .collect(),
            )
        })
        .collect();
    json!({ "lang": h.lang, "skipped": h.skipped, "rows": rows })
}

/// Open a link from a reply in the system's browser, after ryter-app's
/// check: never in the window. `open` is the system's opener; false when
/// it could not start.
pub fn open_link(url: &str, open: &dyn Fn(&Path) -> bool) -> Result<(), String> {
    let url = ryter_app::open::check_link(url)?;
    if open(Path::new(&url)) {
        Ok(())
    } else {
        Err(format!(
            "Not opened: no browser answered. The link is {url}"
        ))
    }
}

/// The files outside the project the window already showed as the user's
/// own: those the Context sheet lists. They open too, unless secret.
fn shown_files(parts: &[ryter_core::event::ContextPart]) -> Vec<PathBuf> {
    parts
        .iter()
        .filter_map(|p| p.file.as_deref())
        .map(PathBuf::from)
        .collect()
}

/// How much of a file the viewer shows.
const VIEW_BYTES: u64 = 512 * 1024;

/// How many lines of a file the viewer shows: each is a row the window
/// draws.
const VIEW_LINES: usize = 20_000;

/// What the window's viewer shows of a file a reply or a tool row names
/// (`src/a.rs:42`): its text in highlighted rows, the line to show first,
/// or why it can't be shown.
fn file_view(cwd: &Path, shown: &[PathBuf], target: &str) -> Value {
    use std::io::Read;
    let (path, line) = ryter_app::open::split_line(target);
    let real = match ryter_app::open::check_open_shown(cwd, path, shown) {
        Ok(p) => p,
        Err(e) => return json!({ "path": path, "error": e }),
    };
    let mut bytes = Vec::new();
    let read =
        std::fs::File::open(&real).and_then(|f| f.take(VIEW_BYTES + 1).read_to_end(&mut bytes));
    if let Err(e) = read {
        return json!({ "path": path, "error": format!("Not opened: {path} could not be read ({e}).") });
    }
    let mut cut = bytes.len() as u64 > VIEW_BYTES;
    bytes.truncate(VIEW_BYTES as usize);
    if bytes.contains(&0) {
        return json!({ "path": path, "error": format!("Not shown: {path} is not text.") });
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if text.ends_with('\n') {
        text.pop();
    }
    if let Some((at, _)) = text.match_indices('\n').nth(VIEW_LINES - 1) {
        text.truncate(at);
        cut = true;
    }
    let hint = ryter_app::highlight::lang_from_path(path);
    let mut view = highlight_view(None, hint.as_deref(), &text);
    view["path"] = json!(path);
    view["real"] = json!(real.to_string_lossy());
    view["line"] = json!(line);
    view["bytes"] = json!(bytes.len());
    view["cut"] = json!(cut);
    view
}

/// Start a graphical editor on its own, without a terminal: its output
/// goes nowhere, and it is reaped when it exits.
fn spawn_editor(argv: &[String]) -> Result<(), String> {
    let (prog, args) = argv.split_first().ok_or("no editor")?;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Not opened: {prog} could not start ({e})."))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open a file a reply names in the user's editor at `line`: `$VISUAL` or
/// `$EDITOR` when one draws its own window, else the system's opener, but
/// never the opener for a file it would run or load as a page. Only a file
/// ryter-app's open check passes. What was run, or why not.
fn open_in_editor(
    cwd: &Path,
    shown: &[PathBuf],
    path: &str,
    line: Option<u32>,
    env: impl Fn(&str) -> Option<String>,
    spawn: &dyn Fn(&[String]) -> Result<(), String>,
    system: &dyn Fn(&Path) -> bool,
) -> Result<String, String> {
    let (path, own_line) = ryter_app::open::split_line(path);
    let real = ryter_app::open::check_open_shown(cwd, path, shown)?;
    let line = line.or(own_line);
    match ryter_app::open::editor_command(env, true) {
        Some(editor) => {
            let argv = ryter_app::open::editor_argv(&editor, &real, line);
            spawn(&argv)?;
            Ok(argv.join(" "))
        }
        // The opener starts a file's default handler, not an editor: a
        // launcher, a script or a page would run or load, not open as text.
        None if ryter_app::open::runs_when_opened(&real) => Err(format!(
            "Not opened: the system's opener would run {path} or show it as a page, not open it for editing. Set $VISUAL to an editor with a window of its own."
        )),
        None if system(&real) => Ok(format!("opened {}", real.to_string_lossy())),
        None => Err(format!(
            "Not opened: set $VISUAL to an editor with a window of its own, or install a desktop opener (xdg-open). The file is {}",
            real.to_string_lossy()
        )),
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
    // The images each tool's result holds, by call id.
    let tool_media: HashMap<&str, &[ryter_core::media::Part]> = messages
        .iter()
        .filter(|m| m.role == "tool" && !m.parts.is_empty())
        .filter_map(|m| Some((m.tool_call_id.as_deref()?, m.parts.as_slice())))
        .collect();
    let mut items = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role.as_str() {
            "user" => {
                let typed = strip_note(&m.content);
                if !m.parts.is_empty() {
                    // Its images and PDFs, under the words (none at all
                    // when only files went).
                    items.push(json!({
                        "kind": "user",
                        "text": typed.trim(),
                        "media": crate::attach::thumbs(&m.parts),
                    }));
                    continue;
                }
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
                        "open": ryter_app::open::tool_target(&c.name, &args)
                            .map(|(path, line)| json!({ "path": path, "line": line })),
                        "outcome": c.outcome.as_str(),
                        "note": ryter_core::tools::result_note(&c.name, &c.output),
                        "screen": screen_of(&c.name, &c.output, c.outcome.as_str() == "failed"),
                        "output": clip(&c.output, HISTORY_OUTPUT),
                        "media": tool_media
                            .get(c.id.as_str())
                            .map(|p| crate::attach::thumbs(p))
                            .unwrap_or_default(),
                        "saved": c.saved.as_ref().map(|(path, bytes)| json!({
                            "path": path,
                            "bytes": bytes,
                            "line": ryter_app::wording::saved_output(*bytes),
                        })),
                        "masked": (c.masked > 0).then(|| ryter_app::wording::masked(c.masked)),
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
/// Never waits for the walk. `resources`: the MCP servers' resources that
/// match (0.79.0), as `server:uri`, listed above the files, with their own
/// hint; none until the query has a `:` or starts a server's name.
fn mention_matches(
    index: &ryter_core::mention::FileIndex,
    cwd: &Path,
    query: &str,
    resources: &[ryter_core::mcp::McpResource],
) -> Value {
    let found = index.matches(cwd, query, 50);
    let resources = ryter_core::mention::rank_resources(resources, query, 8);
    json!({
        "query": query,
        "files": found.files,
        "resource_hint": (!resources.is_empty()).then_some(ryter_core::mention::RESOURCE_HINT),
        "resources": resources,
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

    /// `--resume <id>`: this project's session opens, by its id or a
    /// unique start of it; another project's, or none, opens a new
    /// session with a notice. `--continue` is the latest; nothing, a new one.
    #[test]
    fn resume_opens_only_this_projects_session() {
        let home = tempfile::TempDir::new().unwrap();
        let here = tempfile::TempDir::new().unwrap();
        let there = tempfile::TempDir::new().unwrap();
        let mine =
            ryter_core::session::Session::create(home.path(), here.path(), "c".into(), "m".into())
                .unwrap();
        let other =
            ryter_core::session::Session::create(home.path(), there.path(), "c".into(), "m".into())
                .unwrap();
        let id = mine.meta.id.to_string();
        let short: String = id.chars().take(13).collect();

        assert_eq!(
            session_to_open(&Open::New, home.path(), here.path()),
            (None, None)
        );
        assert_eq!(
            session_to_open(&Open::Latest, home.path(), here.path()),
            (Some("latest".into()), None)
        );
        assert_eq!(
            session_to_open(&Open::Id(id.clone()), home.path(), here.path()),
            (Some(id.clone()), None)
        );
        assert_eq!(
            session_to_open(&Open::Id(short), home.path(), here.path()),
            (Some(id.clone()), None)
        );
        let (session, notice) = session_to_open(
            &Open::Id(other.meta.id.to_string()),
            home.path(),
            here.path(),
        );
        assert_eq!(session, None, "a new session");
        let notice = notice.unwrap();
        assert!(notice.contains("isn't one of this project's"), "{notice}");
        let (session, notice) = session_to_open(
            &Open::Id("nothing-like-it".into()),
            home.path(),
            here.path(),
        );
        assert_eq!(session, None);
        assert!(notice.is_some());
        // The id it gives is one `prepare` opens: this project's session.
        let opened =
            ryter_core::session::Session::find(home.path(), Some(here.path()), &id).unwrap();
        assert_eq!(opened.meta.id.to_string(), id);
    }

    /// "No, and say why…" sends `{deny: reason}`; the plain No sends
    /// `"deny"`, and an empty reason is a plain no.
    #[test]
    fn a_no_from_the_window_carries_its_reason() {
        assert_eq!(permission_answer(&json!("allow")), Permission::Allow);
        assert_eq!(permission_answer(&json!("always")), Permission::Always);
        assert_eq!(permission_answer(&json!("deny")), Permission::Deny(None));
        assert_eq!(
            permission_answer(&json!({ "deny": " use the staging db " })),
            Permission::Deny(Some("use the staging db".into()))
        );
        assert_eq!(
            permission_answer(&json!({ "deny": "  " })),
            Permission::Deny(None)
        );
        let js = include_str!("../ui/app.js");
        assert!(js.contains("{ deny: r }"), "the card sends its reason");
        assert!(
            ryter_app::wording::all()["deny_reason"]["button"]
                .as_str()
                .is_some_and(|b| b == ryter_app::wording::DENY_REASON_BUTTON)
        );
    }

    /// 0.72.0's accept check in the window: three messages queued while a
    /// turn runs (the page's Queue button and Alt+Enter call `queue`),
    /// the middle one taken off by its chip's ×, and the other two sent in
    /// order, one turn each, by the shared rules the session thread
    /// follows: `message`'s route, `Unqueue`'s removal, `send_queued`.
    #[test]
    fn queue_three_remove_the_middle_and_they_send_in_order() {
        use ryter_core::AgentEvent;
        let mut q = ryter_app::MessageQueue::new();
        let mut t = ryter_app::TurnState::default();
        let started = AgentEvent::TurnStarted {
            turn: 1,
            role: Role::Build,
            at: 0,
        };
        let finished = AgentEvent::TurnFinished {
            turn: 1,
            tools: 0,
            duration_ms: 1,
        };
        // Enter with nothing under way sends; the turn then runs.
        assert_eq!(q.route(t, false), Route::Send);
        t.sent();
        t.apply(&started);
        assert_eq!(q.route(t, false), Route::Steer, "Enter steers");
        for m in ["m1", "m2", "m3"] {
            assert_eq!(q.route(t, true), Route::Queue);
            q.push(m.into());
        }
        let shown = queue_json(&q);
        assert_eq!(shown[1]["text"], "m2");
        assert_eq!(
            q.remove(1, shown[1]["text"].as_str().unwrap()).as_deref(),
            Some("m2")
        );
        assert_eq!(take_queued(&mut q, &mut t), None, "the turn runs");
        let mut sent = Vec::new();
        for _ in 0..2 {
            t.apply(&finished);
            sent.push(take_queued(&mut q, &mut t).unwrap());
            assert_eq!(take_queued(&mut q, &mut t), None, "one turn at a time");
            t.apply(&started);
        }
        assert_eq!(sent, ["m1", "m3"]);
        t.apply(&finished);
        assert_eq!(take_queued(&mut q, &mut t), None);

        // The page: Queue beside Steer while a turn runs, Alt+Enter, and
        // removable chips above the box, drawn from the session's list.
        let js = include_str!("../ui/app.js");
        let html = include_str!("../ui/index.html");
        assert!(html.contains("id=\"queue-btn\"") && html.contains("Alt+Enter"));
        assert!(html.contains("id=\"queue-list\""));
        assert!(js.contains("$(\"queue-btn\").hidden = !S.busy;"));
        assert!(js.contains("e.key === \"Enter\" && e.altKey && !composing(e)) { e.preventDefault(); queueMsg(); return; }"));
        let qm = &js[js.find("function queueMsg()").unwrap()..];
        let qm = &qm[..qm.find("\n}\n").unwrap()];
        assert!(qm.contains("call(\"queue\", { text })"), "{qm}");
        let dq = &js[js.find("function drawQueue(").unwrap()..];
        let dq = &dq[..dq.find("\n}\n").unwrap()];
        assert!(
            dq.contains("call(\"unqueue\", { index: i, text: q.text })"),
            "{dq}"
        );
        assert!(js.contains("listen(\"queue\", (e) => drawQueue(e.payload))"));
        assert!(js.contains("drawQueue(init.queue)"));
        // Files in the tray: a queued message leaves them, and says so; one
        // sent now (Queue with nothing under way) takes them, silently.
        assert_eq!(
            files_left(Route::Queue, false),
            Some(crate::attach::NOT_QUEUED)
        );
        assert_eq!(files_left(Route::Queue, true), None);
        assert_eq!(files_left(Route::Send, false), None);
        assert!(
            !qm.contains("toast("),
            "the session says it, not the page: {qm}"
        );
        // Esc drops the newest queued message, one per press, and stops
        // the turn only once none waits, as in the TUI.
        q.push("m4".into());
        q.push("m5".into());
        assert_eq!(
            drop_last(&mut q).as_deref(),
            Some("queued message dropped · 1 still queued")
        );
        assert_eq!(q.iter().collect::<Vec<_>>(), ["m4"]);
        assert_eq!(drop_last(&mut q).as_deref(), Some("queued message dropped"));
        assert_eq!(drop_last(&mut q), None, "the next Esc stops the turn");
        let esc = &js[js.find("if (e.key === \"Escape\") {").unwrap()..];
        let esc = &esc[..esc.find("\n    }\n").unwrap()];
        assert!(
            esc.contains("if (S.busy || S.queued.length) call(\"escape\");"),
            "{esc}"
        );
        // Ctrl+N stays a new session in the window (D26 is unruled).
        assert!(js.contains("if ((e.ctrlKey || e.metaKey) && e.key === \"n\") { e.preventDefault(); $(\"new-session\").click(); }"));
        let main = include_str!("main.rs");
        assert!(main.contains("            queue,\n            unqueue,\n"));
        assert!(main.contains("            escape,\n"));
    }

    /// A commit the secret check held (0.80.0) reaches the page in the
    /// TUI's words, never the value, and the sheet answers it with
    /// "Commit anyway" (the same commit, `anyway`) or "Back" (nothing sent).
    #[test]
    fn a_held_commit_reaches_the_sheet_in_the_tuis_words() {
        let ev = AgentEvent::CommitHeld {
            findings: vec![ryter_core::secret_scan::SecretFinding {
                path: "conf.py".into(),
                line: Some(2),
                kind: "AWS access key".into(),
            }],
        };
        let mut v = serde_json::to_value(&ev).unwrap();
        let AgentEvent::CommitHeld { findings } = &ev else {
            unreachable!()
        };
        commit_held_words(&mut v, findings);
        assert_eq!(v["kind"], "commit_held");
        assert_eq!(v["head"], "This commit looks like it holds a secret:");
        assert_eq!(v["rows"][0], "conf.py:2 · AWS access key");
        let w = ryter_app::wording::all();
        assert_eq!(w["commit_held"]["anyway"], "Commit anyway");
        assert_eq!(w["commit_held"]["back"], "Back");
        let js = include_str!("../ui/panels.js");
        let sheet = &js[js.find("function drawCommit(").unwrap()..];
        let sheet = &sheet[..sheet.find("\n}\n").unwrap()];
        // "Commit anyway" sends the commit the check held, not the sheet's
        // selection by then, and the files and message are locked while held.
        assert!(
            sheet.contains(
                "call(\"commit\", { paths: sent.paths, message: sent.message, receipt: sent.receipt, anyway });"
            ),
            "{sheet}"
        );
        assert!(
            sheet.contains("const sent = anyway && c.held ? c.held.sent :"),
            "{sheet}"
        );
        assert!(
            sheet.contains("const locked = c.committing || !!c.held;"),
            "{sheet}"
        );
        assert!(
            sheet.contains("\"aria-label\": f.path, disabled: locked || null"),
            "{sheet}"
        );
        assert!(
            sheet.contains("onclick: () => send(true) }, hw.anyway)"),
            "{sheet}"
        );
        assert!(
            sheet.contains("onclick: () => { c.held = null; drawCommit(); } }, hw.back)"),
            "{sheet}"
        );
        assert!(sheet.contains("onclick: () => send(false) }"), "{sheet}");
        assert!(js.contains("case \"commit_held\":"));
        // A hold with the sheet closed goes to the chat: the sheet's state
        // outlives the sheet, so it's the open sheet that decides.
        assert!(js.contains("if (P.open === \"commit\" && P.commit && P.commit.sent) {"));
        let main = include_str!("main.rs");
        assert!(main.contains("anyway: anyway.unwrap_or(false),"));
    }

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
            // `/attach` (0.70.0) joins the shared list with the TUI's own
            // `/attach`, in the TUI's half of #215: the TUI's test holds the
            // list to its palette, so it can't be added from this side alone.
            if n == "attach" && !ryter_app::slash::BUILT_IN.contains(&"attach") {
                continue;
            }
            // `/rewind`, `/fork` and `/export` (0.73.0) join the shared list
            // with the TUI's own, in its half of #224, for the same reason.
            if ["rewind", "fork", "export"].contains(&n.as_str())
                && !ryter_app::slash::BUILT_IN.contains(&n.as_str())
            {
                continue;
            }
            // `/effort` (0.77.0) joins the shared list with the TUI's own,
            // in its half of #211, for the same reason.
            if n == "effort" && !ryter_app::slash::BUILT_IN.contains(&"effort") {
                continue;
            }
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
        let first = mention_matches(&index, p, "src/ma", &[]);
        assert_eq!(first["reading"], true);
        assert_eq!(first["files"], json!([]));
        assert!(index.wait(std::time::Duration::from_secs(10)));
        let got = mention_matches(&index, p, "src/ma", &[]);
        assert_eq!(got["reading"], false);
        assert_eq!(got["files"], json!(["src/main.rs"]));
        assert_eq!(got["query"], "src/ma");
        let all = mention_matches(&index, p, "", &[]);
        assert_eq!(all["files"], json!([".gitignore", "src/main.rs"]));
        assert!(
            mention_matches(&index, p, ".env", &[])["files"]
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

    /// A server that is up, offering these resources and prompts.
    fn mcp_up(
        name: &str,
        resources: &[(&str, &str)],
        prompts: &[(&str, &[(&str, bool)])],
    ) -> ryter_core::McpServerStatus {
        let mut st =
            ryter_core::McpServerStatus::new(name, ryter_core::McpServerState::Up { tools: 1 });
        st.resources = resources
            .iter()
            .map(|(uri, n)| ryter_core::mcp::McpResource {
                server: name.into(),
                uri: (*uri).into(),
                name: (*n).into(),
                description: String::new(),
                mime_type: None,
            })
            .collect();
        st.prompts = prompts
            .iter()
            .map(|(n, args)| ryter_core::mcp::McpPrompt {
                server: name.into(),
                name: (*n).into(),
                description: String::new(),
                arguments: args
                    .iter()
                    .map(|(a, required)| ryter_core::mcp::McpPromptArg {
                        name: (*a).into(),
                        description: String::new(),
                        required: *required,
                    })
                    .collect(),
            })
            .collect();
        st
    }

    /// `@docs:` offers the docs server's resources above the files, with
    /// the TUI's hint for them; a plain path offers none (0.79.0).
    #[test]
    fn an_mcp_resource_is_offered_under_at() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::fs::write(p.join("docs.md"), "x").unwrap();
        let index = ryter_core::mention::FileIndex::new();
        let _ = mention_matches(&index, p, "", &[]);
        assert!(index.wait(std::time::Duration::from_secs(10)));
        let status = [
            mcp_up(
                "docs",
                &[("file:///guide.md", "guide"), ("file:///faq.md", "faq")],
                &[],
            ),
            mcp_up("github", &[("repo://x/issues", "issues")], &[]),
        ];
        let resources = mcp_resources(&status);
        let got = mention_matches(&index, p, "docs:gui", &resources);
        assert_eq!(got["resources"], json!(["docs:file:///guide.md"]));
        assert_eq!(got["resource_hint"], ryter_core::mention::RESOURCE_HINT);
        assert_eq!(got["hint"], ryter_core::mention::HINT);
        // The server's start offers all of its resources; the files still
        // come with them.
        let got = mention_matches(&index, p, "do", &resources);
        assert_eq!(got["resources"].as_array().unwrap().len(), 2);
        assert_eq!(got["files"], json!(["docs.md"]));
        // A path being typed is not buried under them.
        let got = mention_matches(&index, p, "src/", &resources);
        assert_eq!(got["resources"], json!([]));
        assert_eq!(got["resource_hint"], Value::Null);
        // A server that is down offers nothing.
        let down = [ryter_core::McpServerStatus::new(
            "docs",
            ryter_core::McpServerState::Down {
                reason: "exited".into(),
            },
        )];
        assert!(mcp_resources(&down).is_empty());
    }

    /// The palette lists each prompt of a server that is up as
    /// `/mcp__server__prompt`, after your own commands, with its
    /// arguments, as the TUI's palette does (ryter-app's `mcp_entries`).
    #[test]
    fn the_palette_lists_mcp_prompts() {
        let status = [mcp_up(
            "github",
            &[],
            &[("review", &[("pr", true), ("focus", false)])],
        )];
        let rows = palette_rows(&ryter_core::SlashCatalog::default(), &status);
        assert_eq!(rows.len(), 1);
        let row = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(row["name"], "mcp__github__review");
        assert_eq!(row["kind"], ryter_app::slash::MCP_PROMPT_KIND);
        assert_eq!(row["arguments"], "<pr> [focus]");
        assert!(palette_rows(&ryter_core::SlashCatalog::default(), &[]).is_empty());
        // The page groups the rows by that kind, and sends a picked one as
        // a slash line the session reads (`Slash::McpPrompt`).
        let panels = include_str!("../ui/panels.js");
        let own = &panels[panels.find("function userCommands()").unwrap()..];
        assert!(own.contains("e.kind === \"mcp prompt\""));
        let line = "/mcp__github__review 12 speed";
        let ryter_app::slash::Slash::McpPrompt(call) =
            ryter_app::slash::resolve(&ryter_core::SlashCatalog::default(), line)
        else {
            panic!("not an MCP prompt");
        };
        assert_eq!(
            (call.server.as_str(), call.prompt.as_str()),
            ("github", "review")
        );
        assert_eq!(call.shown, line);
        // The message path sends it to the worker, between turns only.
        let send = include_str!("bridge.rs");
        let arm = &send[send.find("Slash::McpPrompt(call) => {").unwrap()..];
        let arm = &arm[..arm.find("Slash::BuiltIn").unwrap()];
        assert!(arm.contains("mcp_prompt_waits") && arm.contains("start_mcp_prompt"));
    }

    /// A form: ryter-app's card, with its fields in the server's order and
    /// a choice's options; what the page sends back is checked before it
    /// reaches the server, and a wrong value keeps the card open.
    #[test]
    fn a_form_card_and_its_answers() {
        let form = ryter_app::form::Form::from_fields(&json!([
            {"name": "colour", "type": "choice", "options": ["red", "green"], "required": true},
            {"name": "count", "type": "integer", "minimum": 1, "maximum": 5},
            {"name": "sure", "type": "boolean"},
            {"name": "note", "type": "text"}
        ]))
        .unwrap();
        let (reply, _rx) = std::sync::mpsc::channel();
        let (card, pending) = card_of(UserRequest::Form {
            title: Some(ryter_core::mcp::elicit_title("github")),
            message: "Pick one".into(),
            form: form.clone(),
            reply,
        });
        assert!(matches!(pending, Pending::Form(..)));
        assert_eq!(card["kind"], "form");
        assert_eq!(card["title"], "github asks");
        assert_eq!(card["message"], "Pick one");
        assert_eq!(card["send"], ryter_app::form::SEND);
        assert_eq!(card["decline"], ryter_app::form::DECLINE);
        assert_eq!(card["cancel"], ryter_app::form::CANCEL);
        let kinds: Vec<&str> = card["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["choice", "integer", "boolean", "text"]);
        assert_eq!(card["fields"][0]["options"], json!(["red", "green"]));
        assert_eq!(card["fields"][1]["words"], "a whole number from 1 to 5");
        use ryter_app::form::FormReply;
        assert_eq!(
            form_answer(&form, &json!("decline")),
            Ok(FormReply::Decline)
        );
        assert_eq!(form_answer(&form, &json!("cancel")), Ok(FormReply::Cancel));
        assert_eq!(
            form_answer(
                &form,
                &json!({"values": {"colour": "green", "count": "3", "sure": true}})
            ),
            Ok(FormReply::Accept(
                json!({"colour": "green", "count": 3, "sure": true})
                    .as_object()
                    .unwrap()
                    .clone()
            ))
        );
        assert_eq!(
            form_answer(&form, &json!({"values": {"count": "9"}})),
            Err("colour needs an answer · count is at most 5".into())
        );
        // The page sends a number as typed, so text that isn't one is
        // refused, not dropped as empty.
        let refused = form_answer(&form, &json!({"values": {"colour": "red", "count": "1,5"}}));
        assert!(
            refused.as_ref().is_err_and(|e| e.starts_with("count ")),
            "{refused:?}"
        );
        // A needed yes/no the page leaves out (never answered) is refused,
        // as the TUI's card refuses it, never taken for a "no".
        let needed = ryter_app::form::Form::from_fields(&json!([
            {"name": "confirm", "type": "boolean", "required": true}
        ]))
        .unwrap();
        assert_eq!(
            form_answer(&needed, &json!({"values": {}})),
            Err("confirm needs an answer".into())
        );
        // The model's own form is a question.
        let (reply, _rx) = std::sync::mpsc::channel();
        let (card, _) = card_of(UserRequest::Form {
            title: None,
            message: "?".into(),
            form,
            reply,
        });
        assert_eq!(card["title"], "question");
    }

    /// The page draws a form's fields as the controls they are (a select
    /// for a choice, a checkbox for yes/no or a select for a needed one
    /// with no start, a line for a number, never type=number), from text
    /// nodes, and answers `"decline"`, `"cancel"` or `{values}`; a value
    /// the session refuses is said on the card (`card_warn`).
    #[test]
    fn the_page_draws_a_form() {
        let app = include_str!("../ui/app.js");
        let body = &app[app.find("function formCard(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        for needed in [
            "el(\"select\"",
            "type: \"checkbox\"",
            "inputmode:",
            "flagAsList(f)",
            "listFlag(control.value)",
            "type: \"text\"",
            "answer(c.id, \"decline\")",
            "answer(c.id, \"cancel\")",
            "answer(c.id, { values:",
            "c.send",
            "c.decline",
            "c.cancel",
            "fieldWords(f)",
        ] {
            assert!(body.contains(needed), "form card: {needed}");
        }
        // A number box reads "" for text it can't parse, dropping the field.
        assert!(!body.contains("type: \"number\""));
        assert!(app.contains("c.kind === \"form\""));
        assert!(app.contains(&format!("listen(\"{CARD_WARN_EVENT}\"")));
        let forms = include_str!("../ui/forms.js");
        assert!(!forms.contains("innerHTML"));
        let html = include_str!("../ui/index.html");
        let at = html
            .find("<script src=\"forms.js\"></script>")
            .expect("loaded");
        assert!(at < html.find("<script src=\"app.js\"></script>").unwrap());
        // The `@` list draws the resources the session sends.
        let mentions = include_str!("../ui/mentions.js");
        assert!(mentions.contains("p.resources") && mentions.contains("p.resource_hint"));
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
        // The browser's card says what a yes runs, in the TUI's words.
        assert_eq!(
            ask("view_page", None, "run the browser /usr/bin/chromium")["risk"],
            json!(ryter_core::browser::CARD_NOTE)
        );
        assert_eq!(
            ask("view_terminal_app", None, "type keys into `sh app.sh`")["risk"],
            json!(ryter_core::termview::CARD_NOTE)
        );
        assert_eq!(ask("bash", None, "ls")["risk"], Value::Null);
        // An MCP tool's card: named as the TUI's title names it, with the
        // TUI's risk line, and no rule.
        let summary = ryter_core::mcp::card_summary("gh__create_issue", None);
        let card = ask("use_tool", None, &summary);
        assert_eq!(card["label"], json!("call  gh · create_issue"));
        assert_eq!(card["risk"], json!(ryter_core::mcp::CARD_NOTE));
        assert_eq!(card["rule"], Value::Null);
        assert_eq!(ask("bash", None, "ls")["label"], Value::Null);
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

    /// A resumed session shows its images (0.70.0): the user's under their
    /// words, a message that was only an image too, and a tool's under its
    /// row.
    #[test]
    fn history_shows_a_sessions_images() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let png = ryter_core::media::from_bytes("shot.png", ryter_core::media::SAMPLE_PNG).unwrap();
        let part = serde_json::to_value(&png).unwrap();
        let lines = [
            json!({"role": "user", "content": "[mode: build — you may edit]\n\nwhat is wrong?", "parts": [part.clone()]}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "name": "read_file", "arguments": "{\"path\":\"x.png\"}"}
            ]}),
            json!({"role": "tool", "content": "x.png: PNG image, 1×1, 1 KB. It follows as an image.", "tool_call_id": "c1", "parts": [part.clone()]}),
            json!({"role": "assistant", "content": "The button overflows."}),
            json!({"role": "user", "content": "", "parts": [part]}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        assert_eq!(items[0]["text"], "what is wrong?");
        assert_eq!(items[0]["media"][0]["label"], "shot.png, 1 KB");
        assert!(
            items[0]["media"][0]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(items[1]["kind"], "tool");
        assert_eq!(items[1]["media"][0]["kind"], "image");
        assert_eq!(items[3]["kind"], "user", "{items:?}");
        assert_eq!(items[3]["text"], "");
        assert_eq!(items[3]["media"].as_array().unwrap().len(), 1);
    }

    /// The page draws what the session sends: a pasted file's bytes go as
    /// the request's raw body, the tray and the thumbnails come back, and a
    /// drop is Tauri's (the page never names a dropped path). Thumbnails are
    /// `data:` images, which the CSP already allowed: it is unchanged.
    #[test]
    fn the_page_pastes_drops_and_draws_images() {
        let app = include_str!("../ui/app.js");
        assert!(app.contains("invoke(\"attach_bytes\", new Uint8Array(b))"));
        assert!(app.contains("call(\"paste_image\")"));
        assert!(app.contains("listen(\"attachments\""));
        assert!(app.contains("case \"media\": onMedia(ev)"));
        assert!(app.contains("call(\"remove_attachment\""));
        assert!(
            !app.contains("attach_path\", { path: e"),
            "no path from a page drop"
        );
        let conf = include_str!("../tauri.conf.json");
        assert!(conf.contains(
            "\"csp\": \"default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost\""
        ));
        let html = include_str!("../ui/index.html");
        assert!(html.contains("id=\"attach-tray\"") && html.contains("id=\"attach-btn\""));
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

    /// A viewed screen reads `viewed screen 80×24` on its row, as the TUI's
    /// does, with how it ended beside it and the screen for its block.
    #[test]
    fn history_draws_a_viewed_screen() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let snap = ryter_core::termview::Snapshot {
            cols: 80,
            rows: 24,
            lines: vec!["Todo list".into(), "  [ ] milk".into()],
            cursor: None,
            ended: ryter_core::termview::Ended::Settled,
            keys_sent: true,
            missed: None,
            took: std::time::Duration::from_millis(600),
        };
        let req = ryter_core::termview::Request::default();
        let lines = [
            json!({"role": "user", "content": "look at it"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "v1", "name": "view_terminal_app", "arguments": "{}"},
            ]}),
            json!({"role": "tool", "content": snap.text("sh app.sh", &req), "tool_call_id": "v1"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        assert_eq!(items[1]["summary"], "viewed screen 80×24");
        assert_eq!(items[1]["note"], "settled");
        assert_eq!(items[1]["screen"], "Todo list\n  [ ] milk");
        let app = include_str!("../ui/app.js");
        assert!(app.contains("view_terminal_app: \"viewed\""));
        assert!(app.contains("el(\"pre\", { class: \"tool-screen\" }, ev.screen)"));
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
            // 0.80.0: the values masked in a result are said on its row.
            serde_json::to_string(&AgentEvent::ToolMasked {
                id: "c1".into(),
                values: 2,
            })
            .unwrap(),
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
        assert!(tools[0]["masked"].is_null(), "{}", tools[0]);
        assert_eq!(tools[2]["masked"], "2 values masked");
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

    /// The 0.69.0 acceptance reply: its Rust block comes back from the
    /// bridge as runs in palette slots, the same slots the TUI colours,
    /// and the runs put together are the block's text.
    #[test]
    fn a_replys_rust_block_comes_back_in_palette_slots() {
        let reply = "## Plan\n\n> a quote\n\n| a | `b|c` |\n|---|:-:|\n| `x | y |\n\nSee [docs](https://example.com).\n\n```rust\n// say hi\nfn main() {\n    let n: u32 = 42;\n    println!(\"hi {n}\");\n}\n```\n";
        let open = reply.find("```rust\n").unwrap() + "```rust\n".len();
        let close = open + reply[open..].find("\n```").unwrap();
        let code = &reply[open..close];
        let v = highlight_view(Some("rust"), None, code);
        assert_eq!(v["lang"], "rust");
        assert_eq!(v["skipped"], false);
        let rows = v["rows"].as_array().unwrap();
        assert_eq!(rows.len(), code.lines().count());
        let mut slots = std::collections::HashSet::new();
        for (row, line) in rows.iter().zip(code.lines()) {
            let mut joined = String::new();
            for span in row.as_array().unwrap() {
                joined.push_str(span[0].as_str().unwrap());
                slots.insert(span[1].as_str().unwrap().to_string());
            }
            assert_eq!(joined, line);
        }
        for want in ["comment", "keyword", "number", "string"] {
            assert!(slots.contains(want), "{want}: {slots:?}");
        }
        // Every slot named has its class in the stylesheet, in both themes.
        let css = include_str!("../ui/style.css");
        for slot in &slots {
            assert!(css.contains(&format!(".syn-{slot}")), "{slot}");
        }
        // A language it doesn't know is plain code, not an error.
        let v = highlight_view(Some("nope-lang"), None, "a\nb");
        assert_eq!(v["rows"], json!([[["a", "code"]], [["b", "code"]]]));
        assert!(v["lang"].is_null());
    }

    /// Every slot ryter-app can name is coloured in the window's dark and
    /// light themes.
    #[test]
    fn every_slot_has_a_colour_in_both_themes() {
        use ryter_app::highlight::Slot;
        let css = include_str!("../ui/style.css");
        let dark = &css[css.find(":root {").unwrap()..];
        let dark = &dark[..dark.find('}').unwrap()];
        let light = &css[css.find(":root[data-theme=\"light\"] {").unwrap()..];
        let light = &light[..light.find('}').unwrap()];
        for slot in [
            Slot::Comment,
            Slot::String,
            Slot::Number,
            Slot::Keyword,
            Slot::Function,
            Slot::Type,
            Slot::Variable,
            Slot::Punct,
            Slot::Attr,
        ] {
            let var = format!("--syn-{}:", slot.name());
            assert!(dark.contains(&var), "dark {var}");
            assert!(light.contains(&var), "light {var}");
        }
        for slot in [
            Slot::Code,
            Slot::Invalid,
            Slot::DiffMeta,
            Slot::DiffHunk,
            Slot::DiffAdd,
            Slot::DiffDel,
            Slot::DiffContext,
        ] {
            assert!(
                css.contains(&format!(".syn-{} ", slot.name())),
                "{}",
                slot.name()
            );
        }
    }

    /// A link goes to the system's opener only after the check, and a
    /// refused one never reaches it.
    #[test]
    fn a_link_opens_through_the_check_and_the_opener() {
        let asked = std::cell::RefCell::new(Vec::new());
        let opener = |p: &Path| {
            asked.borrow_mut().push(p.to_string_lossy().into_owned());
            true
        };
        assert_eq!(open_link("https://example.com/x", &opener), Ok(()));
        let e = open_link("javascript:alert(1)", &opener).unwrap_err();
        assert!(
            e.starts_with("Not opened: only http, https and mailto"),
            "{e}"
        );
        assert!(open_link("file:///etc/passwd", &opener).is_err());
        assert_eq!(*asked.borrow(), ["https://example.com/x"]);
        let e = open_link("https://example.com", &|_: &Path| false).unwrap_err();
        assert!(e.contains("no browser answered"), "{e}");
    }

    /// The viewer reads a project file, highlighted, at the line named;
    /// a secret or a file outside is refused in ryter-app's words.
    #[test]
    fn the_viewer_reads_a_project_file_and_refuses_secrets() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cwd = tmp.path().join("p");
        std::fs::create_dir_all(cwd.join("src")).unwrap();
        std::fs::write(cwd.join("src/main.rs"), "fn main() {\n    let x = 1;\n}\n").unwrap();
        std::fs::write(cwd.join(".env"), "KEY=v\n").unwrap();
        std::fs::write(cwd.join("blob.bin"), b"a\0b").unwrap();
        std::fs::write(tmp.path().join("rules.md"), "# mine\n").unwrap();
        let v = file_view(&cwd, &[], "src/main.rs:2");
        assert_eq!(v["path"], "src/main.rs");
        assert_eq!(v["line"], 2);
        assert_eq!(v["lang"], "rust");
        assert_eq!(v["rows"].as_array().unwrap().len(), 3);
        assert!(v["error"].is_null(), "{v}");
        let v = file_view(&cwd, &[], ".env");
        assert_eq!(v["error"], "Not opened: .env is a secret file.");
        assert!(v["rows"].is_null());
        let v = file_view(&cwd, &[], "../rules.md");
        assert_eq!(
            v["error"],
            "Not opened: ../rules.md is outside the project."
        );
        // The user's own file the Context sheet showed opens.
        let shown = [tmp.path().join("rules.md")];
        let v = file_view(&cwd, &shown, &shown[0].to_string_lossy());
        assert!(v["error"].is_null(), "{v}");
        let v = file_view(&cwd, &[], "blob.bin");
        assert_eq!(v["error"], "Not shown: blob.bin is not text.");
    }

    /// A minified bundle on one line is shown plain at once, and a file of
    /// many short lines is cut to the rows the window can draw.
    #[test]
    fn the_viewer_shows_a_huge_file_plain_and_cut() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cwd = tmp.path().to_path_buf();
        std::fs::write(cwd.join("app.min.js"), "var a=1;".repeat(60_000)).unwrap();
        let start = std::time::Instant::now();
        let v = file_view(&cwd, &[], "app.min.js");
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(v["skipped"], true, "{}", v["error"]);
        assert_eq!(v["rows"].as_array().unwrap().len(), 1);
        assert_eq!(v["rows"][0].as_array().unwrap().len(), 1);
        let many: String = (0..VIEW_LINES + 500).map(|i| format!("{i}\n")).collect();
        std::fs::write(cwd.join("many.txt"), many).unwrap();
        let v = file_view(&cwd, &[], "many.txt");
        assert_eq!(v["rows"].as_array().unwrap().len(), VIEW_LINES);
        assert_eq!(v["cut"], true);
    }

    /// "Open in editor": a graphical `$VISUAL`/`$EDITOR` at the line, the
    /// system's opener when there is only a terminal editor, and nothing
    /// at all for a file the check refuses. Nothing real is started.
    #[test]
    fn open_in_editor_picks_a_windowed_editor_or_the_opener() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cwd = tmp.path().to_path_buf();
        std::fs::write(cwd.join("a.rs"), "x\n").unwrap();
        std::fs::write(cwd.join("id.pem"), "k\n").unwrap();
        let real = cwd.join("a.rs").canonicalize().unwrap();
        let ran = std::cell::RefCell::new(Vec::<Vec<String>>::new());
        let spawn = |argv: &[String]| {
            ran.borrow_mut().push(argv.to_vec());
            Ok(())
        };
        let opened = std::cell::RefCell::new(Vec::<PathBuf>::new());
        let system = |p: &Path| {
            opened.borrow_mut().push(p.to_path_buf());
            true
        };
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let r = open_in_editor(
            &cwd,
            &[],
            "a.rs:3",
            None,
            env(&[("VISUAL", "code --wait")]),
            &spawn,
            &system,
        );
        assert!(r.is_ok(), "{r:?}");
        let file = real.to_string_lossy().into_owned();
        assert_eq!(
            ran.borrow()[0],
            ["code", "--wait", "-g", &format!("{file}:3")]
        );
        // A terminal editor is passed over: the system's opener opens it.
        let r = open_in_editor(
            &cwd,
            &[],
            "a.rs",
            Some(1),
            env(&[("EDITOR", "vim")]),
            &spawn,
            &system,
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(*opened.borrow(), [real.clone()]);
        assert_eq!(ran.borrow().len(), 1);
        // Refused: nothing starts.
        let e = open_in_editor(
            &cwd,
            &[],
            "id.pem",
            None,
            env(&[("VISUAL", "code")]),
            &spawn,
            &system,
        )
        .unwrap_err();
        assert_eq!(e, "Not opened: id.pem is a secret file.");
        // A launcher with only a terminal editor: the opener would run it,
        // so it is refused and nothing starts.
        std::fs::write(cwd.join("run.desktop"), "[Desktop Entry]\nExec=x\n").unwrap();
        let e = open_in_editor(
            &cwd,
            &[],
            "run.desktop",
            None,
            env(&[("EDITOR", "vim")]),
            &spawn,
            &system,
        )
        .unwrap_err();
        assert!(e.contains("would run run.desktop"), "{e}");
        assert_eq!(opened.borrow().len(), 1);
        assert_eq!(ran.borrow().len(), 1);
        // With a windowed editor the same file opens in it, as text.
        let r = open_in_editor(
            &cwd,
            &[],
            "run.desktop",
            None,
            env(&[("VISUAL", "kate")]),
            &spawn,
            &system,
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(ran.borrow().len(), 2);
        assert_eq!(opened.borrow().len(), 1);
        // No opener answered.
        let e = open_in_editor(&cwd, &[], "a.rs", None, env(&[]), &spawn, &|_: &Path| false)
            .unwrap_err();
        assert!(e.contains("set $VISUAL"), "{e}");
    }

    /// A tool row names its file for the viewer, live and read back.
    #[test]
    fn a_tool_row_carries_the_file_it_opens() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("transcript.jsonl");
        let lines = [
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "c1", "name": "read_file", "arguments": "{\"path\":\"src/lib.rs\",\"offset\":12}"}
            ]}),
            json!({"role": "tool", "content": "x", "tool_call_id": "c1"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let items = history_of(&path);
        let tool = items
            .iter()
            .find(|i| i["kind"] == "tool")
            .expect("a tool row");
        assert_eq!(tool["open"], json!({ "path": "src/lib.rs", "line": 12 }));
    }

    /// A reply is drawn as text nodes: the parser is pure data, the drawing
    /// sets no HTML and no style, a link has no href (the window can't go
    /// to it) and goes through `open_link`, a path through `view_file`.
    #[test]
    fn replies_are_drawn_as_text_nodes_and_never_navigate() {
        let parser = include_str!("../ui/markdown.js");
        for banned in ["document", "innerHTML", "invoke(", "window."] {
            assert!(!parser.contains(banned), "markdown.js: {banned}");
        }
        let app = include_str!("../ui/app.js");
        let draw = &app[app.find("// ── markdown ──").unwrap()..app.find("const usd = ").unwrap()];
        for banned in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            ".style",
            "href",
            "location",
        ] {
            assert!(!draw.contains(banned), "drawing: {banned}");
        }
        assert!(draw.contains("invoke(\"open_link\", { url })"));
        assert!(draw.contains("call(\"view_file\", { path })"));
        assert!(draw.contains("invoke(\"highlight\""));
        for js in [
            app,
            include_str!("../ui/panels.js"),
            include_str!("../ui/settings.js"),
            include_str!("../ui/mentions.js"),
            include_str!("../ui/projects.js"),
            include_str!("../ui/find.js"),
            parser,
        ] {
            assert!(!js.contains("innerHTML") && !js.contains("insertAdjacentHTML"));
        }
        let html = include_str!("../ui/index.html");
        let md = html
            .find("<script src=\"markdown.js\"></script>")
            .expect("loaded");
        assert!(md < html.find("<script src=\"app.js\"></script>").unwrap());
        // The policy still allows no inline style or script.
        let conf = include_str!("../tauri.conf.json");
        assert!(conf.contains("style-src 'self';") && conf.contains("script-src 'self';"));
    }

    /// A session in `home` for project `cwd` with these messages, its
    /// last use `at` (unix millis).
    fn said(
        home: &Path,
        cwd: &Path,
        at: u64,
        lines: &[(&str, &str)],
    ) -> ryter_core::session::Session {
        let mut s =
            ryter_core::session::Session::create(home, cwd, "openrouter".into(), "m".into())
                .unwrap();
        for (role, text) in lines {
            s.push_message(ryter_core::Message::plain(*role, text.to_string()))
                .unwrap();
        }
        // Its last use, set in the index as a session written then has it.
        let path = s.dir.join("meta.json");
        let mut meta: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        meta["updated_at"] = json!(at.to_string());
        std::fs::write(&path, meta.to_string()).unwrap();
        s.meta.updated_at = at.to_string();
        s
    }

    /// The sessions filter (0.76.0): a word from three sessions ago is
    /// found in what was said, in this project only, with its turn and the
    /// words around it cut where the match is.
    #[test]
    fn the_sessions_filter_finds_a_word_from_three_sessions_ago() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let other = tempfile::TempDir::new().unwrap();
        let old = said(
            home.path(),
            cwd.path(),
            1_000,
            &[
                ("user", "why is the suite slow"),
                (
                    "assistant",
                    "Each test starts a Postgres container of its own.",
                ),
            ],
        );
        for n in 0..3u64 {
            said(
                home.path(),
                cwd.path(),
                2_000 + n,
                &[("user", &format!("later work {n}"))],
            );
        }
        said(
            home.path(),
            other.path(),
            9_000,
            &[("user", "postgres in another project")],
        );
        let v = search_view(home.path(), cwd.path(), "POSTGRES");
        assert_eq!(v["query"], "POSTGRES");
        let hits = v["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "this project's only: {v}");
        let h = &hits[0];
        assert_eq!(h["session"], old.meta.id.to_string());
        assert_eq!(
            (h["turn"].as_u64(), h["role"].as_str()),
            (Some(1), Some("assistant"))
        );
        assert_eq!(h["matched"], "Postgres");
        assert!(h["before"].as_str().unwrap().ends_with("starts a "), "{h}");
        assert!(
            h["after"].as_str().unwrap().starts_with(" container"),
            "{h}"
        );
        assert_eq!(h["title"], "why is the suite slow");
        assert!(
            search_view(home.path(), cwd.path(), "  ")["hits"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        // The page asks for it and draws what comes back; no title match
        // first, and the answer to words no longer typed is dropped.
        let main = include_str!("main.rs");
        assert!(main.contains("            search_sessions,\n            mark_session,\n"));
        let app = include_str!("../ui/app.js");
        assert!(app.contains("call(\"search_sessions\", { query: q })"));
        assert!(app.contains("listen(\"session_search\""));
        assert!(app.contains("if (!r || r.query !== SL.filter.trim()) return;"));
        assert_eq!(SEARCH_EVENT, "session_search");
    }

    /// Every row of the list: pinned first, archived ones flagged for
    /// their disclosure, and no cap at 50 (the page shows more on asking).
    /// Rename, pin and archive work on a row that isn't open, at once, and
    /// on the open one through the worker, its row showing it now.
    #[test]
    fn any_row_is_renamed_pinned_and_archived() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut made = Vec::new();
        for n in 0..60u64 {
            made.push(said(
                home.path(),
                cwd.path(),
                1_000 + n,
                &[("user", &format!("job {n}"))],
            ));
        }
        let rows = sessions(home.path(), cwd.path());
        assert_eq!(rows.len(), 60, "no cap");
        assert_eq!(rows[0].title, "job 59", "newest first");
        assert!(rows.iter().all(|r| !r.pinned && !r.archived));

        let open_id = made[59].meta.id.to_string();
        let oldest = made[0].meta.id.to_string();
        let (rows, work) = mark_rows(
            home.path(),
            cwd.path(),
            &open_id,
            &oldest,
            Some(" kept forever "),
            Some(true),
            None,
        )
        .unwrap();
        assert!(work.is_none(), "not the open one: changed here");
        assert_eq!(
            (rows[0].id.as_str(), rows[0].title.as_str()),
            (oldest.as_str(), "kept forever")
        );
        assert!(rows[0].pinned, "pinned first, though oldest");
        let back = ryter_core::session::Session::open(&made[0].dir).unwrap();
        assert!(back.meta.pinned && back.meta.renamed);
        assert_eq!(back.meta.updated_at, "1000", "not a use");

        let second = made[1].meta.id.to_string();
        let (rows, _) = mark_rows(
            home.path(),
            cwd.path(),
            &open_id,
            &second,
            None,
            None,
            Some(true),
        )
        .unwrap();
        let r = rows.iter().find(|r| r.id == second).unwrap();
        assert!(r.archived && !r.pinned);
        assert_eq!(rows.len(), 60, "an archived one is still listed");

        // The open one: the worker's to write; the row shows it now.
        let (rows, work) = mark_rows(
            home.path(),
            cwd.path(),
            &open_id,
            &open_id,
            Some("mine"),
            None,
            Some(true),
        )
        .unwrap();
        let Some(Work::MarkSession {
            dir,
            title,
            pinned,
            archived,
        }) = work
        else {
            panic!("the worker's");
        };
        assert_eq!(dir, made[59].dir);
        assert_eq!(
            (title.as_deref(), pinned, archived),
            (Some("mine"), None, Some(true))
        );
        let r = rows.iter().find(|r| r.id == open_id).unwrap();
        assert!(r.archived && r.title == "mine");
        assert!(
            !ryter_core::session::Session::open(&made[59].dir)
                .unwrap()
                .meta
                .archived,
            "not written here"
        );
        let Err(why) = mark_rows(
            home.path(),
            cwd.path(),
            &open_id,
            "nope",
            None,
            Some(true),
            None,
        ) else {
            panic!("no such session");
        };
        assert!(why.starts_with("Couldn't find it"), "{why}");

        // The page: Rename on every row, Pin and Archive, the archived
        // ones under their disclosure, and Show more in place of the cap.
        let panels = include_str!("../ui/panels.js");
        let menu = &panels[panels.find("function sessionMenu(row, anchor)").unwrap()..];
        let menu = &menu[..menu.find("\n}\n").unwrap()];
        assert!(
            menu.contains(
                "label: \"Rename…\", run: () => current ? renameSession() : renameRow(row)"
            )
        );
        assert!(menu.contains("call(\"mark_session\", { id: row.id, pinned: !row.pinned })"));
        assert!(menu.contains("call(\"mark_session\", { id: row.id, archived: !row.archived })"));
        let app = include_str!("../ui/app.js");
        assert!(app.contains("`Archived · ${gone.length}`"));
        assert!(app.contains("`Show more (${left} more)`"));
        assert!(!app.contains("rows.truncate") && !app.contains("slice(0, 50)"));
    }

    /// Ctrl+F: a strip in the conversation that marks matches by wrapping
    /// their own text nodes, Enter and Shift+Enter to step, Esc to close
    /// without stopping a turn; and Settings → Session's titles row, in
    /// ryter-app's words.
    #[test]
    fn the_find_strip_and_the_titles_row_are_wired() {
        let html = include_str!("../ui/index.html");
        for id in [
            "find-strip",
            "find-input",
            "find-count",
            "find-prev",
            "find-next",
            "sess-filter",
        ] {
            assert!(html.contains(&format!("id=\"{id}\"")), "{id}");
        }
        assert!(
            html.find("<script src=\"find.js\"></script>").unwrap()
                > html.find("<script src=\"panels.js\"></script>").unwrap()
        );
        let find = include_str!("../ui/find.js");
        assert!(find.contains("e.key.toLowerCase() === \"f\""));
        assert!(find.contains("findGo(e.shiftKey ? -1 : 1)"));
        assert!(find.contains("e.stopPropagation();\n      window.closeFind();"));
        assert!(find.contains("const mark = el(\"mark\", { class: \"find-hit\" });"));
        assert!(find.contains("#convo .msg-user .msg-body, #convo .msg-assistant .msg-body"));
        // A new sessions list drops the last search answer and asks again,
        // so a deleted session's hit is never shown from the old answer; a
        // hit whose session has gone leaves no find waiting.
        let app = include_str!("../ui/app.js");
        let draw = &app[app.find("function drawSessions(rows) {").unwrap()..];
        let draw = &draw[..draw.find("\n}\n").unwrap()];
        assert!(draw.contains("SL.search = null;"), "{draw}");
        assert!(
            draw.contains("if (wantsSearch(q)) askSearch(q, 0);"),
            "{draw}"
        );
        let hit = &app[app.find("function openHit(h) {").unwrap()..];
        let hit = &hit[..hit.find("\n}\n").unwrap()];
        assert!(
            hit.find("toast(\"That session is gone.\"); return;")
                .unwrap()
                < hit.find("S.pendingFind = { q, pick };").unwrap()
        );
        let css = include_str!("../ui/style.css");
        assert!(css.contains("mark.find-hit.current"));
        let js = include_str!("../ui/settings.js");
        assert!(js.contains("titlesRow(s, sc)"));
        assert!(js.contains("sc.session_titles = v;"));
    }

    /// Desktop notifications (0.78.0): Settings > Session has both rows,
    /// in ryter-app's words, sent with the rest of the sheet's sidecar; a
    /// question card and a turn's end go through the alert, and a window
    /// back in front drops the attention it asked for.
    #[test]
    fn the_notification_rows_and_their_alerts_are_wired() {
        let js = include_str!("../ui/settings.js");
        let session = &js[js.find("  session(s) {").unwrap()..];
        let session = &session[..session.find("\n  },\n").unwrap()];
        assert!(session.contains("...notifyRows(s, sc)"), "{session}");
        assert!(js.contains("sc.notify = v;"));
        assert!(js.contains("sc.notify_unfocused_only = b;"));
        let words = ryter_app::wording::all();
        assert_eq!(words["notify"]["row"], ryter_app::notify::NOTIFY_ROW);
        assert_eq!(
            words["notify"]["unfocused_row"],
            ryter_app::notify::UNFOCUSED_ROW
        );
        let settings = include_str!("settings.rs");
        assert!(settings.contains("\"notify\": ryter_app::wording::all()[\"notify\"].clone()"));
        let bridge = include_str!("bridge.rs");
        let prompt = &bridge[bridge.find("fn on_prompt(").unwrap()..];
        let prompt = &prompt[..prompt.find("\n}\n").unwrap()];
        assert!(prompt.contains("alert(s, app, ryter_app::notify::Alert::Question);"));
        let event = &bridge[bridge.find("fn on_event(").unwrap()..];
        assert!(event.contains("s.turn_watch.on_event(&ev)"));
        let main = include_str!("main.rs");
        assert!(main.contains("WindowEvent::Focused(true)"));
        assert!(main.contains("request_user_attention(None)"));
    }

    /// A session of three turns, in `home` for project `cwd`.
    fn three_turns(home: &Path, cwd: &Path) -> ryter_core::session::Session {
        let mut s =
            ryter_core::session::Session::create(home, cwd, "openrouter".into(), "m".into())
                .unwrap();
        for i in 1..=3 {
            s.push_message(ryter_core::Message::plain("user", format!("ask {i}")))
                .unwrap();
            s.push_message(ryter_core::Message::plain("assistant", format!("said {i}")))
                .unwrap();
        }
        s
    }

    fn user_texts(history: &[Value]) -> Vec<&str> {
        history
            .iter()
            .filter(|i| i["kind"] == "user")
            .map(|i| i["text"].as_str().unwrap())
            .collect()
    }

    /// The window's rewind, fork, export and lists go to the worker as the
    /// TUI's do: the three scopes by their words, anything else refused
    /// here; a compacted turn refused before it is sent; the export's line
    /// and warning; the page's commands registered.
    #[test]
    fn rewind_fork_and_export_reach_the_worker() {
        use ryter_core::rewind::RewindScope;
        for (word, want) in [
            ("both", RewindScope::Both),
            ("conversation", RewindScope::Conversation),
            ("files", RewindScope::Files),
        ] {
            let Ok(Work::Rewind {
                turn,
                scope,
                force,
                resend,
            }) = rewind_work(2, word, true)
            else {
                panic!("{word}");
            };
            assert_eq!((turn, scope, force, resend), (2, want, true, None));
        }
        assert!(rewind_work(2, "everything", false).is_err());
        // The choices the page offers are the scopes' own words.
        let words = rewind_wording();
        let choices = words["choices"].as_array().unwrap();
        assert_eq!(choices.len(), 3);
        for c in choices {
            assert!(rewind_work(1, c["value"].as_str().unwrap(), false).is_ok());
        }
        assert_eq!(words["cache"], ryter_app::wording::REWIND_CACHE);
        assert_eq!(words["compacted"], ryter_app::wording::REWIND_COMPACTED);
        assert_eq!(words["export_warning"], ryter_app::wording::EXPORT_WARNING);

        let info = |number: u64, rewindable: bool| ryter_core::rewind::TurnInfo {
            number,
            message: rewindable.then_some(number as usize),
            text: format!("ask {number}"),
            rewindable,
            checkpoint: None,
        };
        let turns = [info(1, false), info(2, true)];
        assert!(
            not_rewindable(&turns, 1)
                .unwrap()
                .contains(ryter_app::wording::REWIND_COMPACTED)
        );
        assert_eq!(not_rewindable(&turns, 2), None);
        assert_eq!(not_rewindable(&turns, 9), None, "the worker says");

        assert!("md".parse::<ryter_core::rewind::ExportFormat>().is_ok());
        assert!("pdf".parse::<ryter_core::rewind::ExportFormat>().is_err());
        assert_eq!(
            exported_line(Some("/h/.ryter/exports/a.md"), None),
            (
                "exported to /h/.ryter/exports/a.md".to_string(),
                Some(ryter_app::wording::EXPORT_WARNING)
            )
        );
        assert_eq!(
            exported_line(None, Some("no session to export")),
            ("not exported: no session to export".to_string(), None)
        );

        let main = include_str!("main.rs");
        assert!(main.contains(
            "            rewind,\n            fork,\n            export,\n            rewind_lists,\n"
        ));
        let app = include_str!("../ui/app.js");
        let panels = include_str!("../ui/panels.js");
        for label in [
            "\"Edit and resend\"",
            "\"Rewind to here\"",
            "\"Fork from here\"",
        ] {
            assert!(app.contains(label), "{label}");
        }
        // Edit and resend: a confirm naming the prompt cache, a rewind of
        // both, and the turn's words back in the box once it went ahead.
        let edit = &panels[panels.find("function editResend(t)").unwrap()..];
        let edit = &edit[..edit.find("\n}\n").unwrap()];
        assert!(
            edit.contains("confirmDialog(") && edit.contains("w.cache"),
            "{edit}"
        );
        assert!(edit.contains("call(\"rewind\", { turn: t.number, scope: \"both\" })"));
        let rw = &app[app.find("function onRewound(ev)").unwrap()..];
        let rw = &rw[..rw.find("\n}\n").unwrap()];
        assert!(rw.contains("if (S.editTurn === ev.turn)") && rw.contains("input.value = ev.text"));
        assert!(rw.contains("force: true"), "a clash offers Force");
        // Fork from here opens the fork; the session menu forks and exports.
        assert!(panels.contains("call(\"fork\", { upto: t.number })"));
        let menu = &panels[panels.find("function sessionMenu(").unwrap()..];
        let menu = &menu[..menu.find("\n}\n").unwrap()];
        assert!(menu.contains("label: \"Fork\"") && menu.contains("label: \"Export…\""));
        assert!(panels.contains("call(\"export\", { id, format })"));
        // A compacted turn is greyed, with the shared word.
        assert!(app.contains("rewindWords().compacted"));
        let html = include_str!("../ui/index.html");
        let turns_js = html.find("<script src=\"turns.js\"></script>").unwrap();
        assert!(turns_js < html.find("<script src=\"app.js\"></script>").unwrap());
    }

    /// The Changes sheet's scopes: the last build turn, since turn N (the
    /// checkpoint a rewind of files to it goes back to), a checkpoint from
    /// the undo history, or the last commit. Only what the lists hold is
    /// taken.
    #[test]
    fn changes_since_a_turn_or_a_checkpoint() {
        use ryter_core::rewind::{CheckpointInfo, TurnInfo};
        let dir = tempfile::tempdir().unwrap();
        let turns = [
            TurnInfo {
                number: 1,
                message: None,
                text: "old".into(),
                rewindable: false,
                checkpoint: None,
            },
            TurnInfo {
                number: 2,
                message: Some(3),
                text: "two".into(),
                rewindable: true,
                checkpoint: Some("aaa".into()),
            },
            TurnInfo {
                number: 3,
                message: Some(5),
                text: "three".into(),
                rewindable: true,
                checkpoint: None,
            },
        ];
        let cps = [CheckpointInfo {
            sha: "aaa".into(),
            turn: Some(2),
            prompt: "two".into(),
            at: Some("1".into()),
            files: vec!["a.rs".into()],
        }];
        let base =
            |scope: &str, last: Option<&str>| changes_base(scope, last, &turns, &cps, dir.path());
        assert_eq!(base("turn", Some("bbb")), Ok("bbb".into()));
        assert!(base("turn", None).is_err());
        assert_eq!(base("since:2", None), Ok("aaa".into()));
        assert!(base("since:3", None).unwrap_err().contains("since turn 3"));
        assert!(base("since:1", None).unwrap_err().contains("compaction"));
        assert!(base("since:9", None).is_err());
        assert!(base("since:x", None).is_err());
        assert_eq!(base("checkpoint:aaa", None), Ok("aaa".into()));
        assert!(
            base("checkpoint:--output=/tmp/x", None).is_err(),
            "never a ref the lists don't hold"
        );
        assert_eq!(
            base("uncommitted", None),
            Ok(ryter_core::review::head_base(dir.path()))
        );
        // The page's picker and history send these scopes.
        let panels = include_str!("../ui/panels.js");
        assert!(panels.contains("value: \"since:\" + t.number"));
        assert!(panels.contains("openChanges(\"checkpoint:\" + c.sha)"));
        assert!(panels.contains("c.files.length} file"));
    }

    /// 0.73.0's accept checks in the window: a rewind of the conversation
    /// to turn 2 is drawn from the file again with turn 1 alone, and the
    /// cut tail is kept; a fork from turn 2 opens with turn 1 and leaves
    /// the original byte for byte.
    #[test]
    fn a_rewound_session_redraws_and_a_fork_leaves_the_original() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let mut s = three_turns(home.path(), cwd.path());
        let id = s.meta.id.to_string();
        let before = saved_view(home.path(), cwd.path(), &id).unwrap().history;
        assert_eq!(user_texts(&before), ["ask 1", "ask 2", "ask 3"]);

        let out = ryter_core::rewind::rewind_conversation(&mut s, 2).unwrap();
        assert!(out.done);
        assert_eq!(out.text, "ask 2", "what Edit and resend puts in the box");
        let after = saved_view(home.path(), cwd.path(), &id).unwrap().history;
        assert_eq!(user_texts(&after), ["ask 1"]);
        assert!(s.dir.join("transcript.cut-1.jsonl").exists());

        // Another session, saved in plan mode with auto on, forked from
        // the ⋯ menu while the window shows this one: the window takes on
        // the fork's mode and auto, the ones the worker puts on.
        let mut other = three_turns(home.path(), cwd.path());
        other.meta.mode = Some(Role::Plan);
        other.meta.auto = true;
        other.save_meta().unwrap();
        let original = std::fs::read(other.dir.join("transcript.jsonl")).unwrap();
        let fork = ryter_core::rewind::fork(home.path(), &other, Some(2)).unwrap();
        let forked = saved_view(home.path(), cwd.path(), &fork.meta.id.to_string()).unwrap();
        assert_eq!(user_texts(&forked.history), ["ask 1"]);
        assert_eq!(forked.mode, Role::Plan);
        assert!(forked.auto);
        // A session with no mode saved opens in build, as the worker's.
        assert_eq!(
            saved_view(home.path(), cwd.path(), &id).unwrap().mode,
            Role::Build
        );
        assert_eq!(
            std::fs::read(other.dir.join("transcript.jsonl")).unwrap(),
            original
        );
        assert!(saved_view(home.path(), cwd.path(), "nope").is_none());
        // The page draws the fork under its own line, and keeps it when the
        // fork's session event comes.
        let app = include_str!("../ui/app.js");
        assert!(app.contains("case \"forked\": S.resuming = true; break;"));
        assert!(app.contains("showHistory(e.payload.items || [], e.payload.line)"));
        // The fork's handler takes the fork's mode; a rewind keeps the
        // window's.
        let src = include_str!("bridge.rs");
        assert!(src.contains("reload(s, app, id, FORKED_LINE, true)"));
        assert!(src.contains("reload(s, app, &id, \"\", false)"));
    }

    /// A session's spend log, with what 0.75.0 writes: two build turns on
    /// Anthropic (the second a miss after a rewind), a scout under plan and
    /// a call with no usage, whose counts are Ryter's estimate.
    fn spent_session(home: &Path, cwd: &Path) -> ryter_core::session::Session {
        use ryter_core::session::{CallDetail, CallKind, spend_record};
        use ryter_core::spend::Usage;
        let mut session =
            ryter_core::session::Session::create(home, cwd, "anthropic".into(), "opus".into())
                .unwrap();
        let usage = |input, cached, output| Usage {
            input_tokens: input,
            output_tokens: output,
            cached_tokens: cached,
            cache_write_tokens: 0,
        };
        let row = |role, u, usd, detail: CallDetail| {
            let mut r = spend_record("anthropic".into(), "opus".into(), role, u, usd);
            r.scout = matches!(detail.call, Some(CallKind::Scout));
            r.detail = detail;
            r
        };
        let turn = |n, tools: &[&str], change: Option<&str>| CallDetail {
            call: Some(CallKind::Turn),
            ttft_ms: Some(500),
            duration_ms: Some(1_500),
            turn: Some(n),
            tools: tools.iter().map(|t| (*t).to_string()).collect(),
            cache_change: change.map(str::to_string),
            ..CallDetail::default()
        };
        for r in [
            row(
                Role::Build,
                usage(10_000, 8_000, 500),
                Some(0.02),
                turn(1, &["bash"], None),
            ),
            row(
                Role::Build,
                usage(9_000, 0, 400),
                Some(0.05),
                turn(2, &[], Some(ryter_core::spend::CacheChange::REWIND)),
            ),
            row(
                Role::Plan,
                usage(2_000, 0, 100),
                Some(0.004),
                CallDetail {
                    call: Some(CallKind::Scout),
                    turn: Some(2),
                    ..CallDetail::default()
                },
            ),
            row(
                Role::Build,
                usage(1_200, 0, 30),
                None,
                CallDetail {
                    call: Some(CallKind::Draft),
                    estimated: true,
                    ..CallDetail::default()
                },
            ),
        ] {
            session.record_spend(r).unwrap();
        }
        session
    }

    /// The Spend sheet reads the session's own log, whole, without opening
    /// the session; a session with nothing written, or no session, has no
    /// rows, and only a plain id names a folder.
    #[test]
    fn the_spend_sheet_reads_the_sessions_log() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let session = spent_session(home.path(), cwd.path());
        let id = session.meta.id.to_string();
        let rows = spend_rows(home.path(), cwd.path(), &id).unwrap();
        let json = |r: &[ryter_core::session::SpendRecord]| serde_json::to_value(r).unwrap();
        assert_eq!(json(&rows), json(&session.spend_log().unwrap()));
        assert_eq!(rows.len(), 4);
        assert!(spend_rows(home.path(), cwd.path(), "").unwrap().is_empty());
        assert!(
            spend_rows(home.path(), cwd.path(), "none-such")
                .unwrap()
                .is_empty()
        );
        for bad in ["../x", "a/b", ".", ".."] {
            assert!(
                spend_rows(home.path(), cwd.path(), bad).unwrap().is_empty(),
                "{bad}"
            );
        }
        // Another project's session is not this one's.
        let other = tempfile::TempDir::new().unwrap();
        assert!(
            spend_rows(home.path(), other.path(), &id)
                .unwrap()
                .is_empty()
        );
    }

    /// The sheet is the shared view (#216's acceptance: the same totals,
    /// hit rate and per-tool rows as the TUI's /spend and `ryter spend
    /// --json`), every grouping in the screens' order, the mode's sub-rows,
    /// `≈` on an estimate, and the review's words. Nothing in it limits or
    /// warns.
    #[test]
    fn the_spend_sheet_is_the_shared_view() {
        use ryter_app::spend_view::{self as sv, SpendView};
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let session = spent_session(home.path(), cwd.path());
        let rows = spend_rows(home.path(), cwd.path(), &session.meta.id.to_string()).unwrap();
        let view = SpendView::of(&rows);
        let sheet = spend_sheet(&view);
        // The view whole, as `ryter spend --json` merges it.
        assert_eq!(sheet["view"], serde_json::to_value(&view).unwrap());
        assert_eq!(sheet["calls"], 4);
        assert_eq!(sheet["total"], sv::usd_cell(&view.total));
        assert_eq!(sheet["total"], "$0.074+", "the estimate has no price");
        assert_eq!(sheet["line"], sv::figures_line(&view.total));
        assert_eq!(sheet["columns"], json!(sv::COLUMNS));
        assert_eq!(
            sheet["miss"], "last cache miss: rewind (turn 2, opus)",
            "the scout's and the draft's misses aren't the conversation's"
        );
        assert_eq!(sheet["estimated"], true);
        assert_eq!(sheet["estimate_note"], sv::ESTIMATE_NOTE);
        // Every grouping, titled, in the order both screens offer them.
        let keys: Vec<&str> = sheet["groupings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["key"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            [
                "mode",
                "connection",
                "host",
                "model",
                "tool",
                "mcp_server",
                "turn",
                "day",
                "month"
            ]
        );
        let grouping = |k: &str| {
            sheet["groupings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["key"] == k)
                .unwrap()
                .clone()
        };
        assert_eq!(grouping("day")["title"], "by day");
        assert_eq!(grouping("month")["rows"].as_array().unwrap().len(), 1);
        // By mode: build first (most spent), its draft a sub-row marked ≈;
        // plan's scout under plan.
        let modes = grouping("mode");
        let build = &modes["rows"][0];
        assert_eq!(build["name"], "build");
        assert_eq!(build["cells"], json!(sv::cells(&view.by_mode[0].figures)));
        assert_eq!(build["sub"][0]["name"], "draft");
        assert_eq!(build["sub"][0]["cells"][1], "≈1.2k");
        assert_eq!(modes["rows"][1]["name"], "plan");
        assert_eq!(modes["rows"][1]["sub"][0]["name"], "scout");
        // By tool: the same rows `--json`'s `by_tool` has.
        let by_tool = grouping("tool");
        let tools: Vec<&str> = by_tool["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        let want: Vec<&str> = view.by_tool.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(tools, want);
        assert!(tools.contains(&"bash") && tools.contains(&sv::NO_TOOL));
        // Hit rate: 8k cached of 21k reported input (the estimate left out).
        assert_eq!(sheet["total_cells"][6], "38%");
        // A review only.
        let text = sheet.to_string().to_lowercase();
        for word in ["limit", "budget", "warn", "too much", "expensive"] {
            assert!(!text.contains(word), "{word} in {text}");
        }
        // Nothing spent: the rows are empty and the sheet says so.
        let empty = spend_sheet(&SpendView::of(&[]));
        assert_eq!(empty["calls"], 0);
        assert_eq!(empty["line"], Value::Null);
        assert_eq!(empty["miss"], Value::Null);
        assert_eq!(empty["nothing"], sv::NOTHING_YET);
    }

    /// Export CSV writes the shared CSV to `~/.ryter/exports` and says
    /// where; the Context sheet's note is the last miss in the same words.
    #[test]
    fn spend_export_and_the_context_sheets_cache_note() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let session = spent_session(home.path(), cwd.path());
        let id = session.meta.id.to_string();
        let rows = spend_rows(home.path(), cwd.path(), &id).unwrap();
        let view = ryter_app::spend_view::SpendView::of(&rows);
        let written = ryter_app::spend_view::export_csv(home.path(), &id, &view);
        let said = spend_exported(written);
        let path = PathBuf::from(said["path"].as_str().unwrap());
        assert_eq!(path.parent().unwrap(), home.path().join("exports"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), view.csv());
        assert_eq!(
            spend_exported(Err("/h/.ryter/exports: denied".into())),
            json!({ "error": "not exported: /h/.ryter/exports: denied" })
        );
        assert_eq!(
            cache_miss_note(home.path(), cwd.path(), &id).as_deref(),
            Some("last cache miss: rewind (turn 2, opus)")
        );
        assert_eq!(cache_miss_note(home.path(), cwd.path(), ""), None);
    }

    /// The spend chip, `/spend` and `/budget` open the Spend sheet; it asks the
    /// session, draws what comes back, exports through the session and
    /// offers Copy on the path; a call's spend redraws it while it is open;
    /// the Context sheet shows the cache note.
    #[test]
    fn the_spend_sheet_is_wired() {
        let main = include_str!("main.rs");
        assert!(main.contains("            spend,\n            spend_export,\n"));
        let panels = include_str!("../ui/panels.js");
        assert!(panels.contains("$(\"spend\").addEventListener(\"click\", openSpend);"));
        assert!(panels.contains("[\"Context\", \"spend\", "));
        assert!(panels.contains("listen(\"spend_view\""));
        assert!(panels.contains("listen(\"spend_exported\""));
        let draw = &panels[panels.find("function drawSpendSheet(v, newTab)").unwrap()..];
        let draw = &draw[..draw.find("\n}\n").unwrap()];
        assert!(draw.contains("call(\"spend_export\")"));
        assert!(draw.contains("copyText(ex.path)"));
        assert!(draw.contains("v.estimate_note") && draw.contains("v.miss"));
        for word in ["limit", "budget", "warn"] {
            assert!(!draw.to_lowercase().contains(word), "{word}");
        }
        let agent = &panels[panels.find("listen(\"agent\"").unwrap()..];
        assert!(
            agent.contains("case \"spend\":\n      if (P.open === \"spend\") call(\"spend\");")
        );
        // That redraw keeps the body's scroll and the focused control, so
        // a long table read mid-turn is not sent back to the top; a tab
        // picked starts at the top.
        assert!(draw.contains("const place = spendPlace();"));
        assert!(draw.contains("if (place && newTab) { place.top = 0; place.left = 0; }"));
        assert!(draw.trim_end().ends_with("restoreSpendPlace(place);"));
        assert!(draw.contains("drawSpendSheet(v, true)"));
        for place in [
            "\"tab:\" + x.key",
            "\"data-place\": \"copy\"",
            "\"data-place\": \"export\"",
        ] {
            assert!(draw.contains(place), "{place}");
        }
        let keep = &panels[panels.find("function spendPlace()").unwrap()..];
        let keep = &keep[..keep.find("function drawSpendSheet(").unwrap()];
        assert!(keep.contains("if (P.open !== \"spend\") return null;"));
        assert!(keep.contains("body.scrollTop = place.top"));
        assert!(keep.contains("f.focus({ preventScroll: true })"));
        // `/budget` opens the sheet, as it opens /spend in the TUI.
        assert!(panels.contains("budget: \"spend\""));
        let ctx = &panels[panels.find("function drawContextSheet(ev)").unwrap()..];
        let ctx = &ctx[..ctx.find("\n}\n").unwrap()];
        assert!(ctx.contains("ev.cache_miss"));
        let src = include_str!("bridge.rs");
        assert!(src.contains(
            "v[\"cache_miss\"] = json!(cache_miss_note(&s.home, &s.cwd, &s.session_id));"
        ));
    }

    /// The effort chip (0.77.0): its menu is auto, the levels the mode's
    /// model takes (the TUI's `/models` `Tab` cycle's), then the model's
    /// own, in the TUI's words; each pick, and `/effort` typed, is the
    /// worker's `SetEffort` with the TUI's lines. SpaceXSI is offered no
    /// level until #134 proves one.
    #[test]
    fn the_effort_chip_offers_the_models_levels_and_sets_effort() {
        use ryter_core::llm::effort::Scope;
        let home = tempfile::TempDir::new().unwrap();
        let cfg = Config::default();
        let none = (&None, &None);
        let menu = effort_menu(home.path(), &cfg, "anthropic", "claude-opus-5-5", none);
        let labels: Vec<&str> = menu["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "auto",
                "low",
                "medium",
                "high",
                "xhigh",
                "max",
                "model's own"
            ]
        );
        let cycled: Vec<Option<String>> = {
            let mut at = None;
            let mut seen = vec![at.clone()];
            loop {
                at = ryter_app::effort::cycle(
                    home.path(),
                    &cfg,
                    "anthropic",
                    "claude-opus-5-5",
                    at.as_deref(),
                    true,
                );
                if at.is_none() {
                    break seen;
                }
                seen.push(at.clone());
            }
        };
        let choices: Vec<Option<String>> = menu["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["choice"].as_str().map(str::to_string))
            .collect();
        assert_eq!(choices, cycled, "the same as the TUI's Tab cycle");
        assert_eq!(menu["model"], "claude-opus-5-5");
        assert_eq!(menu["state"]["status"], Value::Null);
        // Every pick reads as /effort's words, for either scope.
        for c in &choices {
            let word = c.as_deref().unwrap_or("auto");
            for (args, scope) in [
                (word.to_string(), Scope::Next),
                (format!("{word} session"), Scope::Session),
            ] {
                let Ok((Work::SetEffort { scope: got, choice }, lines)) =
                    effort_work(home.path(), &cfg, "anthropic", "claude-opus-5-5", &args)
                else {
                    panic!("{args}");
                };
                assert_eq!((got, &choice), (scope, c), "{args}");
                assert_eq!(
                    lines,
                    [ryter_app::effort::confirmation(scope, choice.as_deref())]
                );
            }
        }
        // A level the model doesn't take says what it is sent as.
        let Ok((_, lines)) = effort_work(
            home.path(),
            &cfg,
            "anthropic",
            "claude-sonnet-4-6",
            "xhigh session",
        ) else {
            panic!()
        };
        assert_eq!(
            lines,
            [
                "effort xhigh · for the rest of the session",
                "claude-sonnet-4-6 doesn't take xhigh: it is sent high"
            ]
        );
        let bad = effort_work(home.path(), &cfg, "anthropic", "claude-opus-5-5", "hard")
            .err()
            .unwrap();
        assert!(bad.contains("No effort called hard"), "{bad}");
        assert!(
            effort_work(home.path(), &cfg, "anthropic", "claude-opus-5-5", "")
                .err()
                .unwrap()
                .contains(ryter_app::effort::USAGE)
        );
        // Gated on #134: auto and the model's own only.
        let spacexsi = effort_menu(home.path(), &cfg, "spacexsi", "grok-4.6", none);
        assert_eq!(
            spacexsi["choices"],
            json!([
                { "choice": null, "label": "auto" },
                { "choice": "default", "label": "model's own" }
            ])
        );
        // What is chosen, in the status row's words.
        let state = effort_state(&Some("max".into()), &Some("low".into()));
        assert_eq!(state["status"], "effort max · next message");
        assert_eq!(
            effort_state(&None, &Some("low".into()))["status"],
            "effort low · session"
        );
    }

    /// The chip and `/effort` are wired: the commands are registered, the
    /// chip sits beside the model chip, the page asks for the menu, picks
    /// send /effort's words, and the worker's `effort` event redraws it.
    #[test]
    fn the_effort_chip_is_wired() {
        let main = include_str!("main.rs");
        assert!(main.contains("            effort_menu,\n            effort,\n"));
        let html = include_str!("../ui/index.html");
        let model = html.find("id=\"model-menu\"").unwrap();
        let chip = html.find("id=\"effort-chip\"").unwrap();
        assert!(chip > model && chip < html.find("id=\"attach-btn\"").unwrap());
        let app = include_str!("../ui/app.js");
        assert!(app.contains(
            "$(\"effort-chip\").addEventListener(\"click\", () => call(\"effort_menu\"))"
        ));
        assert!(app.contains("listen(\"effort_menu\", (e) => effortMenu(e.payload))"));
        let menu = &app[app.find("function effortMenu(m)").unwrap()..];
        let menu = &menu[..menu.find("\n}\n").unwrap()];
        assert!(
            menu.contains("call(\"effort\", { args: word(c) + (scope === \"session\" ? \" session\" : \"\") })"),
            "{menu}"
        );
        assert!(app.contains("case \"effort\": S.effort = { next: ev.next, session: ev.session, status: ev.status }; drawEffort(); break;"));
        assert!(app.contains("S.effort = init.effort || null;"));
        let panels = include_str!("../ui/panels.js");
        assert!(panels.contains("[\"Model\", \"effort\","));
        assert!(panels.contains("call(\"effort\", { args: rest })"));
    }

    /// Keep-warm pings (0.77.0) are on the Spend sheet as rows of their
    /// own, `cache warm`, under the mode they kept warm, in its total and
    /// the session's, and never the last cache miss.
    #[test]
    fn the_spend_sheet_shows_cache_warm_rows() {
        use ryter_core::session::{CallDetail, CallKind, spend_record};
        use ryter_core::spend::Usage;
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut session = spent_session(home.path(), cwd.path());
        for _ in 0..2 {
            let mut r = spend_record(
                "anthropic".into(),
                "opus".into(),
                Role::Build,
                Usage {
                    input_tokens: 10_000,
                    output_tokens: 0,
                    cached_tokens: 10_000,
                    cache_write_tokens: 0,
                },
                Some(0.005),
            );
            r.detail = CallDetail {
                call: Some(CallKind::CacheWarm),
                turn: Some(2),
                ..CallDetail::default()
            };
            session.record_spend(r).unwrap();
        }
        let rows = spend_rows(home.path(), cwd.path(), &session.meta.id.to_string()).unwrap();
        let sheet = spend_sheet(&ryter_app::spend_view::SpendView::of(&rows));
        assert_eq!(sheet["calls"], 6);
        let modes = &sheet["groupings"][0];
        assert_eq!(modes["key"], "mode");
        let build = &modes["rows"][0];
        assert_eq!(build["name"], "build");
        let warm = build["sub"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == CallKind::CacheWarm.label())
            .expect("a cache warm row under build");
        assert_eq!(warm["name"], "cache warm");
        assert_eq!(warm["cells"][0], "2", "{warm}");
        assert_eq!(
            sheet["miss"], "last cache miss: rewind (turn 2, opus)",
            "a ping is never the miss"
        );
    }
}
