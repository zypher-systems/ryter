//! Agent thread: owns the `Agent`, the tokio runtime, and the sandbox.
//! A front end talks to it over [`Work`]; it answers with [`AgentEvent`]s.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ryter_core::config::resolve_secret;
use ryter_core::ids::ConnectionId;
use ryter_core::llm::{Provider, http_provider};
use ryter_core::sandbox::{self, SandboxProfile};
use ryter_core::session::Session;
use ryter_core::spend::PriceBook;
use ryter_core::tools::ToolContext;
use ryter_core::{
    Agent, AgentEvent, Cancel, Config, ConnectionConfig, HookSet, McpServerConfig, Role, RoleModel,
    StatusSnapshot, UserIo,
};

/// Stops one side question (`/btw`), whether it is out or still waiting
/// behind other work. The worker resets the shared cancel flag when it
/// takes the question up, which would wipe a stop sent before then: this
/// one is the question's own, and is read after that reset.
#[derive(Clone, Debug, Default)]
pub struct BtwStop(Arc<std::sync::atomic::AtomicBool>);

impl BtwStop {
    /// A fresh stop, for one question.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop the question. The shared cancel flag is raised too, to cut a
    /// question already out short, unless a turn is running: that turn
    /// waits behind the question and is not the one stopped.
    pub fn stop(&self, cancel: &Cancel, turn_running: bool) {
        // Marked before the flag is raised: the worker resets the flag,
        // then reads this, so a stop is never lost between the two.
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        if !turn_running {
            cancel.cancel();
        }
    }

    /// Whether it was stopped.
    pub fn is_stopped(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Requests from the UI thread.
pub enum Work {
    /// Stop the product Ryter started for a test. `reply` carries how it
    /// went back to a quit that is waiting on it.
    StopProduct {
        /// Optional reply channel.
        reply: Option<mpsc::Sender<std::result::Result<String, String>>>,
    },
    /// Run a user turn. `reply` carries the final text back to an MCP caller.
    Turn {
        /// Prompt.
        text: String,
        /// Images and PDFs sent with it ([`crate::attach::Attachments::take`]).
        /// A model that can't take them refuses the turn with a plain line,
        /// and nothing is sent.
        attachments: Vec<ryter_core::media::Part>,
        /// Optional reply channel.
        reply: Option<mpsc::Sender<String>>,
        /// Per-request cancellation when this turn came from MCP.
        inbound: Option<Arc<crate::host::InboundTurn>>,
    },
    /// `/mcp__server__prompt`: get the prompt from its MCP server
    /// (`prompts/get`, its words bound to the prompt's arguments) and send
    /// its text as the message. A prompt that can't be had is the message's
    /// own failure: an `Error` event, and no turn.
    McpPrompt {
        /// The prompt, and the words after it.
        call: crate::slash::McpPromptCall,
        /// Images and PDFs sent with it.
        attachments: Vec<ryter_core::media::Part>,
    },
    /// `/btw`: a side question on the conversation, answered by the
    /// current mode's own model with read tools only. It comes back as
    /// [`AgentEvent::Btw`] and never enters the conversation. The screens
    /// send it between turns only (a message during a turn steers it).
    Btw {
        /// The question.
        question: String,
        /// Its stop, kept by the screen that asked: a stop sent while it
        /// still waits behind other work drops it before it is sent.
        stop: BtwStop,
    },
    /// Fresh session.
    New,
    /// Tool permission mode.
    SetTools {
        /// The mode.
        mode: ryter_core::ToolsMode,
    },
    /// Durable `[permissions]` rules from `/permissions`.
    SetPermissions {
        /// The rules.
        permissions: ryter_core::permissions::Permissions,
    },
    /// Emit a `Context` event.
    Context,
    /// Compact now.
    Compact,
    /// `GET /models` on the active connection.
    ListModels,
    /// `GET /models` on every keyed connection (a hat's seat).
    ListAllModels,
    /// The connections changed in `/provider` (one added or removed): the
    /// worker's copy, which `ListAllModels` and `Reconnect` read.
    SetConnections(BTreeMap<String, ConnectionConfig>),
    /// The routing rules on a connection changed in `/provider`: the
    /// worker's copy, and the live provider when it is the one in use, so
    /// the next call carries them.
    SetRouting {
        /// The connection's name.
        name: String,
        /// The rules, or none.
        routing: Option<Box<ryter_core::RoutingConfig>>,
    },
    /// The price catalog was pulled: price with it from here on.
    ReloadPrices,
    /// Windows, prices or the catalog choice were saved on a screen
    /// (`crate::overrides`): measure and price with them from here on.
    SetModelOverrides(crate::overrides::ModelOverrides),
    /// Replace each hat's own model.
    SetHats {
        /// Assignments.
        hats: BTreeMap<String, RoleModel>,
    },
    /// Reconnect outbound MCP servers.
    SetMcp {
        /// Servers.
        servers: BTreeMap<String, McpServerConfig>,
    },
    /// Stop one outbound MCP server and start it again, listing its tools
    /// afresh. Its state comes as `McpStatus` events.
    ReconnectMcp {
        /// The server's name in `mcp.toml`.
        name: String,
    },
    /// Replace the hook set.
    SetHooks {
        /// Hooks.
        hooks: Vec<ryter_core::HookConfig>,
    },
    /// Switch hats.
    /// The mode, and whether auto mode is on (#129).
    SetRole(ryter_core::Role, bool),
    /// The user's reasoning levels per model changed.
    SetModelReasoning(std::collections::BTreeMap<String, String>),
    /// `/effort` or the window's effort chip (0.77.0): the effort for the
    /// next message or the session, over the mode's and the model's.
    /// `choice` is a level's word or `default` (the model's own); `None`
    /// clears it (`auto`). Answered with [`AgentEvent::Effort`]; check the
    /// word first with [`crate::effort::choice`].
    SetEffort {
        /// The next message's, or the session's.
        scope: ryter_core::llm::effort::Scope,
        /// The choice.
        choice: Option<String>,
    },
    /// `/undo [force]`.
    Undo {
        /// Even over the user's later edits.
        force: bool,
    },
    /// `/redo [force]`.
    Redo {
        /// Even over the user's edits since the undo.
        force: bool,
    },
    /// `/changes`: put one file back as `base` had it.
    Revert {
        /// Commit to restore from.
        base: String,
        /// Repository-relative path.
        path: String,
    },
    /// `/changes`: put one change of a file back, keeping the others.
    RevertHunk {
        /// Commit to restore from.
        base: String,
        /// Repository-relative path.
        path: String,
        /// The change (0-based).
        hunk: usize,
    },
    /// `/commit`: draft a message for these paths.
    DraftCommit(Vec<String>),
    /// `/commit`: commit these paths. Held first by the pre-commit secret
    /// check (0.80.0): what looks like a secret is answered with
    /// [`AgentEvent::CommitHeld`] and nothing is committed, unless
    /// `anyway` (the user's "Commit anyway").
    Commit {
        /// Repository-relative paths.
        paths: Vec<String>,
        /// Full message, receipt included.
        message: String,
        /// Past the secret check: the user saw what it found and said yes.
        anyway: bool,
    },
    /// Live settings knobs.
    SetSettings(LiveSettings),
    /// The scout, check rounds, the map's size and each mode's reasoning
    /// effort, as saved (`crate::sidecar_settings`): the next question,
    /// check and request use them; the map, the next session's start.
    SetSidecarSettings(Box<crate::SidecarSettings>),
    /// A search provider's key was saved: read `[search]` and its key again.
    ReloadSearch,
    /// `[search]` was chosen in the TUI: the worker's copy, and the
    /// session's search, follow.
    SetSearch(ryter_core::config::SearchConfig),
    /// Load a saved session.
    Resume(String),
    /// Rewind the session to turn `turn` (0.73.0): answered with
    /// [`AgentEvent::Rewound`]. Refused over the user's edits, the same
    /// work with `force` goes ahead. Edit and resend is the screen's: the
    /// turn's words come back in [`AgentEvent::Rewound`], and the user
    /// sends them as any message once edited.
    Rewind {
        /// The turn's number ([`ryter_core::rewind::TurnInfo::number`]).
        turn: u64,
        /// What it takes back.
        scope: ryter_core::rewind::RewindScope,
        /// Even over the user's later edits.
        force: bool,
    },
    /// Fork a session (0.73.0) and go on in the fork: answered with
    /// [`AgentEvent::Forked`], a `Session` event and a notice that the fork
    /// has no checkpoints.
    Fork {
        /// The session to fork, by id or prefix; `None`: this one.
        id: Option<String>,
        /// Fork before this turn; `None`: the whole conversation.
        upto: Option<u64>,
    },
    /// Export a session (0.73.0): answered with [`AgentEvent::Exported`].
    Export {
        /// The session, by id or prefix; `None`: this one.
        id: Option<String>,
        /// `md` or `json`.
        format: ryter_core::rewind::ExportFormat,
        /// Where to write it; `None`: `~/.ryter/exports/<id>-<time>.<ext>`.
        path: Option<PathBuf>,
    },
    /// This session's turns, for the rewind picker: answered with
    /// [`AgentEvent::Turns`].
    ListTurns,
    /// This session's checkpoints: answered with
    /// [`AgentEvent::Checkpoints`].
    ListCheckpoints,
    /// Set the session title: the user's name for it, kept over any
    /// automatic title ([`ryter_core::session::Session::rename`]).
    Rename(String),
    /// The user's marks on a saved session, by its folder (0.76.0): its
    /// name, pin and archive, `None` leaving one as it is. The open
    /// session is changed through its own copy, so the next save of its
    /// index keeps them; any other is changed on disk. Answered with
    /// [`AgentEvent::Session`] when the open session's title changed.
    MarkSession {
        /// The session's folder ([`ryter_core::session::SessionInfo::dir`]).
        dir: PathBuf,
        /// A new name; empty gives the naming back to Ryter.
        title: Option<String>,
        /// Pin or unpin.
        pinned: Option<bool>,
        /// Archive or bring back.
        archived: Option<bool>,
    },
    /// Switch provider / model.
    Reconnect {
        /// Connection name.
        name: String,
        /// Model id.
        model: String,
        /// Resolved key.
        key: String,
    },
    /// Exit the thread.
    Shutdown,
}

/// Everything the worker thread needs at start.
pub struct WorkerInit {
    /// Loaded config.
    pub cfg: Config,
    /// Active connection.
    pub conn: ConnectionConfig,
    /// Resolved key, if any.
    pub key: Option<String>,
    /// Session to drive.
    pub session: Session,
    /// Project root.
    pub cwd: PathBuf,
    /// `~/.ryter`.
    pub home: PathBuf,
    /// Trusted project.
    pub trusted: bool,
    /// Connection name.
    pub conn_name: String,
    /// Model id.
    pub model: String,
    /// Treat `Ask` as `Allow`.
    pub always_approve: bool,
    /// A yes to every question.
    pub yolo: bool,
    /// Landlock profile.
    pub profile: SandboxProfile,
    /// Request channel.
    pub work_rx: mpsc::Receiver<Work>,
    /// Event sink.
    pub ev_tx: mpsc::Sender<AgentEvent>,
    /// Shared cancel flag.
    pub cancel: Arc<Cancel>,
    /// Messages typed while a turn runs, for the agent's next round (#131).
    pub steer: ryter_core::steer::Steer,
    /// Status snapshot for inbound MCP.
    pub live_status: Arc<Mutex<StatusSnapshot>>,
    /// Spend text for inbound MCP.
    pub live_spend: Arc<Mutex<String>>,
    /// Bounded active conversation for inbound MCP.
    pub live_transcript: Arc<Mutex<String>>,
    /// Permission / question channel to the UI.
    pub user_io: UserIo,
}

/// How long a model list may take before the picker says the provider is
/// slow. The download goes on: it is what fills the cache for next time.
const MODELS_SLOW: Duration = Duration::from_secs(30);
/// How long a model list may take at all. OpenRouter's catalog has taken
/// over a minute to trickle in.
const MODELS_TIMEOUT: Duration = Duration::from_secs(300);

/// Model lists fetched off the worker's thread, one per connection.
struct Fetched {
    /// Per connection: its name, the generation of the fetch (the slot's
    /// at the time it started), and the list or the error.
    results: Vec<(String, u64, Result<Vec<ryter_core::ModelInfo>, String>)>,
}

/// Fetch each connection's model list on a thread of its own, so a slow
/// catalog never holds up a turn, and send what came back.
fn fetch_models(targets: Vec<(String, u64, Arc<dyn Provider>)>, tx: mpsc::Sender<Fetched>) {
    std::thread::spawn(move || {
        // A thread that could not report would leave its connections
        // marked as fetching for good, and every later `/models` waiting
        // on a list that never comes.
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                let results = targets
                    .into_iter()
                    .map(|(name, g, _)| (name, g, Err(format!("no runtime for the fetch: {e}"))))
                    .collect();
                let _ = tx.send(Fetched { results });
                return;
            }
        };
        let results = targets
            .into_iter()
            .map(|(name, g, p)| {
                // The timer is made inside the runtime: made outside it, it
                // panicked and took the thread down with no word.
                let got = rt.block_on(async {
                    tokio::time::timeout(MODELS_TIMEOUT, p.list_models()).await
                });
                let r = match got {
                    Ok(Ok(m)) => Ok(m),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(_) => Err(format!("no full answer in {}s", MODELS_TIMEOUT.as_secs())),
                };
                (name, g, r)
            })
            .collect();
        let _ = tx.send(Fetched { results });
    });
}

/// The picker's note after a batch of lists: what stands against any
/// connection (it didn't answer, or its stale list was kept), from this
/// batch or an earlier one; cleared when nothing stands and nothing is in
/// flight, as the "refreshing" note has done its work; left as it is
/// while another connection's list is still coming.
fn note_after(standing: &BTreeMap<String, String>, in_flight: bool) -> Option<Option<String>> {
    if !standing.is_empty() {
        Some(Some(
            standing.values().cloned().collect::<Vec<_>>().join("; "),
        ))
    } else if !in_flight {
        Some(None)
    } else {
        None
    }
}

/// The price book for a session on `connection`: the shipped and pulled
/// tables, with that connection's own model list (as last cached) over
/// them for the models they don't know. One connection's list, not every
/// connection's: the book keeps the first rate it sees for an id, and one
/// id can be on two connections at two prices.
pub fn book_for(cfg: &Config, home: &Path, connection: &str) -> PriceBook {
    let mut book = PriceBook::load(cfg, home);
    if let Some((models, _)) = ryter_core::llm::model_cache::load(home, connection) {
        book.ingest_model_info(&models);
    }
    book
}

/// Rows ready for the picker: priced from the book, tagged with their
/// connection.
fn prepared(
    models: Vec<ryter_core::ModelInfo>,
    connection: &str,
    book: &PriceBook,
) -> Vec<ryter_core::ModelInfo> {
    models
        .into_iter()
        .map(|mut m| {
            enrich(&mut m, book);
            if m.connection.is_none() {
                m.connection = Some(connection.to_string());
            }
            m
        })
        .collect()
}

/// Thread body.
pub fn run(init: WorkerInit) {
    let WorkerInit {
        mut cfg,
        conn,
        key,
        session,
        cwd,
        home,
        trusted,
        conn_name,
        model,
        mut always_approve,
        mut yolo,
        profile,
        work_rx,
        ev_tx,
        cancel,
        steer,
        live_status,
        live_spend,
        live_transcript,
        user_io,
    } = init;
    // Before a provider is connected there is no agent, and the panels can
    // still revert and commit: that Git work gets this scope.
    let idle_scope = sandbox::Scope::for_profile(profile, &home);
    let idle_notes = session.notes_dir();
    if let Some(scope) = &idle_scope {
        if let Err(e) = scope.check(&cwd, &idle_notes) {
            send_err(&ev_tx, e.to_string());
            return;
        }
    }
    let rt = match sandbox::runtime(profile) {
        Ok(rt) => rt,
        Err(e) => {
            send_err(&ev_tx, e.to_string());
            return;
        }
    };
    let mut session_hold = Some(session);
    let mut agent: Option<Agent> = None;
    // `/effort` chosen while the session is held with no agent (no key
    // yet): kept here and handed to the agent a later connection builds,
    // so the screen's confirmation holds.
    let mut held_effort = ryter_core::llm::effort::Override::default();
    // The key the live provider was built with, kept so that a change of
    // routing rules rebuilds it without resolving the key again.
    let mut live_key = String::new();
    // The session is taken for the agent only when there is a key: with
    // none, it is held, for a rename, a rewind of the conversation or a
    // later connection to go on in. (The pair was built first, and the
    // take emptied the hold whatever the key.)
    let start = key.and_then(|key| Some((key, session_hold.take()?)));
    if let Some((key, s)) = start {
        live_key = key.clone();
        let mut a = build_agent(BuildAgent {
            cfg: &cfg,
            profile,
            conn,
            key,
            session: s,
            cwd: &cwd,
            home: &home,
            trusted,
            conn_name: conn_name.clone(),
            model: model.clone(),
            always_approve,
            yolo,
            ev_tx: ev_tx.clone(),
            cancel: cancel.clone(),
            steer: steer.clone(),
            user_io: user_io.clone(),
        });
        if let Err(e) = a.fire_session_start() {
            send_err(&ev_tx, e.to_string());
        }
        refresh_live(&a, &live_status, &live_spend, &live_transcript);
        let _ = ev_tx.send(a.checkpoint_event());
        let _ = ev_tx.send(a.todos_event());
        // A product an earlier session left running is still Ryter's to stop.
        let _ = a.announce_product();
        agent = Some(a);
    }
    let (fetch_tx, fetch_rx) = mpsc::channel::<Fetched>();
    // Fetches in flight, and when each began: a second `/models` waits on
    // the first, and a slow one is said to be slow. One fetch per
    // connection at a time, whichever opening asked (startup's, or a hat's
    // seat): a second answer would overwrite the first's cache, book and
    // note, and an older one could land last. Each fetch has a generation,
    // and only the one the slot holds is current: a connection removed and
    // added again has a new fetch out, and the old thread's answer is
    // nobody's.
    let mut fetching: BTreeMap<String, (std::time::Instant, bool, u64)> = BTreeMap::new();
    let mut generation = 0u64;
    // What the picker's note says of each connection whose last answer was
    // no list or a stale one, until that connection answers again: a later
    // batch that did not include it does not clear it.
    let mut standing: BTreeMap<String, String> = BTreeMap::new();
    loop {
        for (name, (since, told, _)) in fetching.iter_mut() {
            if !*told && since.elapsed() >= MODELS_SLOW {
                *told = true;
                let note = match ryter_core::llm::model_cache::load(&home, name) {
                    Some((_, secs)) => format!(
                        "{name} slow · list from {} ago, still downloading",
                        ryter_core::llm::model_cache::age(secs)
                    ),
                    None => format!("{name} slow · still downloading"),
                };
                let _ = ev_tx.send(AgentEvent::ModelsNote { note: Some(note) });
            }
        }
        match work_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Work::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // Idle: keep the cache warm, when the user turned it on and
                // a ping is due (0.77.0).
                if let Some(a) = agent.as_mut().filter(|a| a.warm_due()) {
                    if let Err(e) = rt.block_on(a.keep_warm()) {
                        send_err(&ev_tx, e.to_string());
                    }
                    refresh_live(a, &live_status, &live_spend, &live_transcript);
                }
            }
            Ok(Work::SetEffort { scope, choice }) => {
                choose_effort(agent.as_mut(), &mut held_effort, scope, choice, &ev_tx);
            }
            Ok(Work::Turn {
                text,
                attachments,
                reply,
                inbound,
            }) => {
                if let Some(a) = &mut agent {
                    if let Some(ticket) = &inbound {
                        if !ticket.start(&a.ctx.cancel) {
                            continue;
                        }
                    } else {
                        a.ctx.cancel.reset();
                    }
                    let out = match rt.block_on(a.turn_with(&text, attachments)) {
                        Ok(r) => r.text,
                        // The agent reported it, before closing the turn.
                        Err(_) => String::new(),
                    };
                    if let Some(ticket) = &inbound {
                        ticket.finish();
                    }
                    refresh_live(a, &live_status, &live_spend, &live_transcript);
                    if let Some(reply) = reply {
                        let _ = reply.send(out);
                    }
                } else {
                    // The message's own failure: its turn never starts.
                    let _ = ev_tx.send(AgentEvent::Error {
                        message: "no API key — /provider set-key".into(),
                        turn: true,
                    });
                    if let Some(reply) = reply {
                        let _ = reply.send(String::new());
                    }
                }
            }
            Ok(Work::McpPrompt { call, attachments }) => {
                let Some(a) = &mut agent else {
                    let _ = ev_tx.send(AgentEvent::Error {
                        message: "no API key — /provider set-key".into(),
                        turn: true,
                    });
                    continue;
                };
                a.ctx.cancel.reset();
                match mcp_prompt_text(a.ctx.mcp.as_ref(), &call, &a.ctx.cancel) {
                    Ok((text, parts)) => {
                        let mut all = attachments;
                        all.extend(parts);
                        let _ = rt.block_on(a.turn_with_server_text(&text, all));
                        refresh_live(a, &live_status, &live_spend, &live_transcript);
                    }
                    Err(message) => {
                        let _ = ev_tx.send(AgentEvent::Error {
                            message,
                            turn: true,
                        });
                    }
                }
            }
            Ok(Work::ReloadSearch) => {
                if let Some(a) = &mut agent {
                    a.ctx.search = ryter_core::tools::Search::from_config(&cfg.search);
                }
            }
            Ok(Work::SetSearch(search)) => {
                cfg.search = search.clone();
                if let Some(a) = &mut agent {
                    a.ctx.search = ryter_core::tools::Search::from_config(&cfg.search);
                    if let Some(c) = &mut a.cfg {
                        c.search = search;
                    }
                }
            }
            Ok(Work::SetTools { mode }) => {
                always_approve = mode != ryter_core::ToolsMode::Ask;
                yolo = mode == ryter_core::ToolsMode::Yolo;
                if let Some(a) = &mut agent {
                    a.ctx.always_approve = always_approve;
                    a.ctx.yolo = yolo;
                }
            }
            Ok(Work::SetPermissions { permissions }) => {
                cfg.permissions = permissions.clone();
                if let Some(a) = &mut agent {
                    a.ctx.permissions = Arc::new(permissions.clone());
                    if let Some(c) = &mut a.cfg {
                        c.permissions = permissions;
                    }
                }
            }
            Ok(Work::New) => {
                if let Some(a) = &mut agent {
                    match Session::create(&home, &cwd, a.connection.clone(), a.model.clone()) {
                        Ok(mut s) => {
                            // A new session stays in the mode the user is in.
                            let _ = s.set_mode(a.role);
                            let _ = s.set_auto(a.auto());
                            swap_session(a, s);
                            let _ = ev_tx.send(session_event(a));
                            let _ = ev_tx.send(a.checkpoint_event());
                            let _ = ev_tx.send(a.todos_event());
                        }
                        Err(e) => send_err(&ev_tx, e.to_string()),
                    }
                }
            }
            Ok(Work::Resume(id)) => {
                if let Some(a) = &mut agent {
                    // Only this project's: `find` falls back to every
                    // project's, as fork and export no longer do (#247).
                    match Session::find_here(&home, &cwd, &id) {
                        Ok(s) => {
                            go_on_in(a, s, &ev_tx, &live_status, &live_spend, &live_transcript);
                        }
                        Err(e) => send_err(&ev_tx, e.to_string()),
                    }
                }
            }
            Ok(Work::Rewind { turn, scope, force }) => {
                use ryter_core::rewind::{RewindOutcome, RewindScope};
                let out = match (&mut agent, &mut session_hold) {
                    (Some(a), _) => a.rewind(turn, scope, force),
                    (None, Some(s)) if scope == RewindScope::Conversation => {
                        ryter_core::rewind::rewind_conversation(s, turn)
                    }
                    (None, _) => Ok(RewindOutcome {
                        message: crate::wording::REWIND_FILES_NEED_AGENT.into(),
                        ..RewindOutcome::default()
                    }),
                };
                let out = out.unwrap_or_else(|e| RewindOutcome {
                    message: format!("not rewound: {e}"),
                    ..RewindOutcome::default()
                });
                let _ = ev_tx.send(AgentEvent::Rewound {
                    turn,
                    scope,
                    message: out.message,
                    done: out.done,
                    clash: out.clash,
                    text: out.text,
                });
                if let Some(a) = &mut agent {
                    if out.done {
                        refresh_live(a, &live_status, &live_spend, &live_transcript);
                        let _ = ev_tx.send(a.checkpoint_event());
                    }
                }
            }
            Ok(Work::Fork { id, upto }) => {
                let forked = match &id {
                    Some(id) => Session::find_here(&home, &cwd, id)
                        .and_then(|src| ryter_core::rewind::fork(&home, &src, upto)),
                    None => match current(&agent, &session_hold) {
                        Some(src) => ryter_core::rewind::fork(&home, src, upto),
                        None => Err(ryter_core::Error::Config("no session to fork".into())),
                    },
                };
                match forked {
                    Ok(f) => {
                        let from = f
                            .meta
                            .forked_from
                            .as_ref()
                            .map(|x| x.id.clone())
                            .unwrap_or_default();
                        let fork_id = f.meta.id.to_string();
                        let _ = ev_tx.send(AgentEvent::Forked {
                            id: fork_id,
                            from,
                            turn: upto,
                        });
                        match &mut agent {
                            Some(a) => {
                                go_on_in(a, f, &ev_tx, &live_status, &live_spend, &live_transcript)
                            }
                            None => {
                                let _ = ev_tx.send(AgentEvent::Session {
                                    id: f.meta.id.to_string(),
                                    title: f.meta.title.clone(),
                                });
                                session_hold = Some(f);
                                // As a live agent's swap does: the effort
                                // chosen for the old session is not this
                                // one's.
                                held_effort = Default::default();
                                let _ = ev_tx.send(effort_event(&held_effort));
                            }
                        }
                        let _ = ev_tx.send(AgentEvent::Notice {
                            message: crate::wording::FORK_NO_CHECKPOINTS.into(),
                        });
                    }
                    Err(e) => send_err(&ev_tx, format!("not forked: {e}")),
                }
            }
            Ok(Work::Export { id, format, path }) => {
                let found;
                let src = match &id {
                    Some(id) => {
                        found = Session::find_here(&home, &cwd, id);
                        found.as_ref().map_err(|e| e.to_string())
                    }
                    None => current(&agent, &session_hold)
                        .ok_or_else(|| "no session to export".to_string()),
                };
                let written = src.and_then(|s| {
                    use ryter_core::rewind::{self, IfThere};
                    // Masked as the session's own results are, a session
                    // from before masking included.
                    let mut redact =
                        ryter_core::redact::Redactor::for_project(cfg.security.redact, &s.meta.cwd);
                    let Some(path) = path.clone() else {
                        // A screen's export: a free name each time, never
                        // over a file already there.
                        return rewind::export_new(&home, s, format, &mut redact)
                            .map_err(|e| e.to_string());
                    };
                    if let Some(dir) = path.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                    }
                    // A path given is not written over.
                    rewind::export_to(s, format, &path, IfThere::Refuse { hint: "" }, &mut redact)
                        .map_err(|e| e.to_string())?;
                    Ok(path)
                });
                let _ = ev_tx.send(match written {
                    Ok(path) => AgentEvent::Exported {
                        path: Some(path.display().to_string()),
                        format,
                        error: None,
                    },
                    Err(why) => AgentEvent::Exported {
                        path: None,
                        format,
                        error: Some(why),
                    },
                });
            }
            Ok(Work::ListTurns) => {
                let items = current(&agent, &session_hold)
                    .map(ryter_core::rewind::turns)
                    .unwrap_or_default();
                let _ = ev_tx.send(AgentEvent::Turns { items });
            }
            Ok(Work::ListCheckpoints) => {
                let items = match (&agent, &session_hold) {
                    (Some(a), _) => a.checkpoint_list(),
                    (None, Some(s)) => scoped(&idle_scope, &cwd, &idle_notes, || {
                        Ok(ryter_core::rewind::checkpoints(s, &cwd))
                    })
                    .unwrap_or_default(),
                    (None, None) => Vec::new(),
                };
                let _ = ev_tx.send(AgentEvent::Checkpoints { items });
            }
            Ok(Work::Rename(title)) => {
                if let Some(a) = &mut agent {
                    let _ = a.session.rename(&title);
                } else if let Some(s) = &mut session_hold {
                    let _ = s.rename(&title);
                }
            }
            Ok(Work::MarkSession {
                dir,
                title,
                pinned,
                archived,
            }) => {
                let open = match (&mut agent, &mut session_hold) {
                    (Some(a), _) => Some(&mut a.session),
                    (None, Some(s)) => Some(s),
                    (None, None) => None,
                };
                let result = match open.filter(|s| same_dir(&s.dir, &dir)) {
                    Some(s) => mark_open(s, title.as_deref(), pinned, archived).map(|renamed| {
                        if renamed {
                            let _ = ev_tx.send(AgentEvent::Session {
                                id: s.meta.id.to_string(),
                                title: s.meta.title.clone(),
                            });
                        }
                    }),
                    None => ryter_core::session::Session::mark_at(
                        &dir,
                        title.as_deref(),
                        pinned,
                        archived,
                    ),
                };
                if let Err(e) = result {
                    send_err(&ev_tx, format!("The session wasn't changed: {e}"));
                }
            }
            Ok(Work::Context) => {
                if let Some(a) = &mut agent {
                    let _ = a.emit_context();
                }
            }
            Ok(Work::Compact) => {
                if let Some(a) = &mut agent {
                    if let Err(e) = a.compact_now() {
                        send_err(&ev_tx, e.to_string());
                    }
                }
            }
            Ok(Work::SetHats { hats }) => {
                // The worker's copy too: an agent rebuilt later (a provider
                // switch) starts from it.
                cfg.hats = hats.clone();
                if let Some(c) = agent.as_mut().and_then(|a| a.cfg.as_mut()) {
                    c.hats = hats;
                }
            }
            Ok(Work::SetMcp { servers }) => {
                // The worker's copy too: an agent rebuilt later (a provider
                // switch) and a reconnect start from it.
                let old = std::mem::replace(&mut cfg.mcp_servers, servers.clone());
                if let Some(a) = &mut agent {
                    // A yes for the session was given to the program a
                    // server ran then: a server repointed or removed asks
                    // again.
                    ryter_core::tools::forget_mcp_allows(&a.ctx.allowed, &old, &servers);
                    if let Some(c) = &mut a.cfg {
                        c.mcp_servers = servers.clone();
                    }
                    a.ctx.mcp = connect_mcp(&servers, &ev_tx);
                } else {
                    // No agent yet: still report per-server status so `/mcp` is honest.
                    probe_mcp(&servers, &ev_tx);
                }
            }
            Ok(Work::ReconnectMcp { name }) => {
                let server = cfg.mcp_servers.get(&name).cloned();
                match agent.as_mut().map(|a| &mut a.ctx.mcp) {
                    Some(Some(hub)) => {
                        ryter_core::McpHub::reconnect(hub, &name, server.as_ref());
                    }
                    Some(none) => *none = connect_mcp(&cfg.mcp_servers, &ev_tx),
                    None => probe_mcp(&cfg.mcp_servers, &ev_tx),
                }
            }
            Ok(Work::SetHooks { hooks }) => {
                if let Some(a) = &mut agent {
                    if let Some(c) = &mut a.cfg {
                        c.hooks = hooks.clone();
                    }
                    a.ctx.hooks = if hooks.is_empty() {
                        None
                    } else {
                        Some(Arc::new(HookSet::from_config(&hooks)))
                    };
                }
            }
            Ok(Work::SetModelReasoning(levels)) => {
                cfg.model_reasoning = levels.clone();
                if let Some(c) = agent.as_mut().and_then(|a| a.cfg.as_mut()) {
                    c.model_reasoning = levels;
                }
            }
            Ok(Work::SetRole(role, auto)) => {
                if let Some(a) = &mut agent {
                    let _ = a.put_on(role);
                    let _ = a.set_auto(auto);
                }
                let _ = ev_tx.send(AgentEvent::HatSet { role });
            }
            Ok(Work::StopProduct { reply }) => {
                let out = match &mut agent {
                    Some(a) => {
                        a.ctx.cancel.reset();
                        a.stop_product().unwrap_or_else(|e| Err(e.to_string()))
                    }
                    None => Err("Ryter has not started this project".to_string()),
                };
                match (&out, &reply) {
                    (Ok(did), _) => {
                        let _ = ev_tx.send(AgentEvent::Notice {
                            message: format!("the project was stopped ({did})"),
                        });
                    }
                    (Err(why), _) => {
                        send_err(&ev_tx, format!("the project was not stopped: {why}"))
                    }
                }
                if let Some(reply) = reply {
                    let _ = reply.send(out);
                }
            }
            Ok(Work::Undo { force }) => {
                let out = match &mut agent {
                    Some(a) => a
                        .undo_checked(force)
                        .unwrap_or_else(|e| format!("undo failed: {e}").into()),
                    None => String::from("nothing to undo yet").into(),
                };
                let _ = ev_tx.send(undo_event(false, out));
            }
            Ok(Work::Redo { force }) => {
                let out = match &mut agent {
                    Some(a) => a
                        .redo_checked(force)
                        .unwrap_or_else(|e| format!("redo failed: {e}").into()),
                    None => String::from("nothing to redo").into(),
                };
                let _ = ev_tx.send(undo_event(true, out));
            }
            Ok(Work::Revert { base, path }) => {
                let result = match &mut agent {
                    Some(a) => a.revert_file(&base, &path),
                    None => scoped(&idle_scope, &cwd, &idle_notes, || {
                        ryter_core::review::revert_file(&cwd, &base, &path)
                    }),
                };
                let _ = ev_tx.send(AgentEvent::Reverted {
                    path,
                    hunk: None,
                    undoable: agent.is_some(),
                    error: result.err().map(|e| e.to_string()),
                });
            }
            Ok(Work::RevertHunk { base, path, hunk }) => {
                let result = match &mut agent {
                    Some(a) => a.revert_hunk(&base, &path, hunk),
                    None => scoped(&idle_scope, &cwd, &idle_notes, || {
                        ryter_core::review::revert_hunk(&cwd, &base, &path, hunk)
                    }),
                };
                let _ = ev_tx.send(AgentEvent::Reverted {
                    path,
                    hunk: Some(hunk),
                    undoable: agent.is_some(),
                    error: result.err().map(|e| e.to_string()),
                });
            }
            Ok(Work::Btw { question, stop }) => {
                let ev = match &mut agent {
                    Some(a) => run_btw(a, &rt, &question, &stop),
                    None => AgentEvent::Btw {
                        question,
                        mode: Role::Plan,
                        model: String::new(),
                        answer: None,
                        error: Some("no model connected: /provider sets one up".into()),
                        usd: None,
                    },
                };
                let _ = ev_tx.send(ev);
            }
            Ok(Work::DraftCommit(paths)) => {
                let (message, error) = match &mut agent {
                    Some(a) => match rt.block_on(a.draft_commit(&paths)) {
                        Ok(m) => (Some(m), None),
                        Err(e) => (None, Some(e.to_string())),
                    },
                    None => (
                        None,
                        Some("no model connected; write the message yourself".into()),
                    ),
                };
                let _ = ev_tx.send(AgentEvent::CommitDraft { message, error });
            }
            Ok(Work::Commit {
                paths,
                message,
                anyway,
            }) => {
                // The secret check first. One that can't read the diff
                // doesn't hold the commit: git says what is wrong there.
                let held = if anyway {
                    Vec::new()
                } else {
                    match &agent {
                        Some(a) => a.secrets_to_commit(&paths),
                        None => scoped(&idle_scope, &cwd, &idle_notes, || {
                            ryter_core::review::secrets_to_commit(&cwd, &paths)
                        }),
                    }
                    .unwrap_or_default()
                };
                if !held.is_empty() {
                    let _ = ev_tx.send(AgentEvent::CommitHeld { findings: held });
                } else {
                    // The repository's hooks run in a commit: scoped like a tool.
                    let result = match &agent {
                        Some(a) => a.commit(&paths, &message),
                        None => scoped(&idle_scope, &cwd, &idle_notes, || {
                            ryter_core::review::commit(&cwd, &paths, &message)
                        }),
                    };
                    let (summary, error) = match result {
                        Ok(s) => (Some(s), None),
                        Err(e) => (None, Some(e.to_string())),
                    };
                    let _ = ev_tx.send(AgentEvent::Committed { summary, error });
                }
            }
            Ok(Work::SetSettings(live)) => apply_settings(&mut cfg, agent.as_mut(), &live),
            Ok(Work::SetSidecarSettings(saved)) => {
                // The worker's copy too, which an agent rebuilt later
                // starts from.
                saved.apply(&mut cfg);
                if let Some(c) = agent.as_mut().and_then(|a| a.cfg.as_mut()) {
                    saved.apply(c);
                }
                // The tools read the ignore files from the next call on,
                // and the map is remade at the next turn to match.
                if let Some(a) = agent.as_mut() {
                    a.set_ignores(saved.ignores());
                    // What the tools return is masked, or not, from the
                    // next call on.
                    a.set_redact(saved.redact);
                }
            }
            Ok(Work::ListAllModels) => {
                let book = PriceBook::load(&cfg, &home);
                let mut shown = Vec::new();
                let mut oldest = 0u64;
                let mut targets: Vec<(String, u64, Arc<dyn Provider>)> = Vec::new();
                let mut keyed = 0usize;
                let mut cached = Vec::new();
                for (name, conn) in &cfg.connections {
                    let Ok(key) = resolve_secret(&cfg, &ConnectionId::new(name)) else {
                        continue;
                    };
                    keyed += 1;
                    if let Some((models, secs)) = ryter_core::llm::model_cache::load(&home, name) {
                        oldest = oldest.max(secs);
                        cached.push(name.clone());
                        shown.extend(prepared(models, name, &book));
                    }
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        fetching.entry(name.clone())
                    {
                        generation += 1;
                        slot.insert((std::time::Instant::now(), false, generation));
                        targets.push((
                            name.clone(),
                            generation,
                            Arc::new(http_provider(conn, key)),
                        ));
                    }
                }
                if !shown.is_empty() {
                    let _ = ev_tx.send(AgentEvent::ModelsListed {
                        models: shown,
                        covered: cached,
                        failed: vec![],
                    });
                    let _ = ev_tx.send(AgentEvent::ModelsNote {
                        note: Some(format!(
                            "from {} ago · refreshing",
                            ryter_core::llm::model_cache::age(oldest)
                        )),
                    });
                } else if keyed == 0 {
                    // No connection with a key: the panel keeps its
                    // built-in rows and stops saying "loading". With keys
                    // and no cache, the lists are on their way (this
                    // opening's, or an earlier one's still in flight), and
                    // the panel keeps saying so until they come.
                    let _ = ev_tx.send(AgentEvent::ModelsListed {
                        models: vec![],
                        covered: vec![],
                        failed: cfg.connections.keys().cloned().collect(),
                    });
                }
                if !targets.is_empty() {
                    fetch_models(targets, fetch_tx.clone());
                }
                // A connection that has no key now is not asked again: a
                // note about its last answer would stand for good.
                standing.retain(|n, _| {
                    cfg.connections.contains_key(n)
                        && resolve_secret(&cfg, &ConnectionId::new(n)).is_ok()
                });
            }
            Ok(Work::SetConnections(connections)) => {
                standing.retain(|n, _| connections.contains_key(n));
                fetching.retain(|n, _| connections.contains_key(n));
                cfg.connections = connections;
            }
            Ok(Work::SetRouting { name, routing }) => {
                apply_routing(&mut cfg, agent.as_mut(), &live_key, &name, routing);
            }
            Ok(Work::ReloadPrices) => {
                if let Some(a) = &mut agent {
                    a.book = book_for(&cfg, &home, &a.connection);
                }
            }
            Ok(Work::SetModelOverrides(o)) => {
                // The worker's copy too: an agent rebuilt later starts from it.
                o.apply(&mut cfg);
                if let Some(a) = &mut agent {
                    if let Some(c) = &mut a.cfg {
                        o.apply(c);
                    }
                    a.book = book_for(&cfg, &home, &a.connection);
                }
            }
            Ok(Work::ListModels) => {
                let Some(a) = &agent else {
                    // No agent: no connection has a key yet, so no list is
                    // coming for any of them.
                    let _ = ev_tx.send(AgentEvent::ModelsListed {
                        models: vec![],
                        covered: vec![],
                        failed: cfg.connections.keys().cloned().collect(),
                    });
                    continue;
                };
                let name = a.connection.clone();
                // The last list at once; the fresh one behind it.
                if let Some((models, secs)) = ryter_core::llm::model_cache::load(&home, &name) {
                    let book = PriceBook::load(&cfg, &home);
                    let _ = ev_tx.send(AgentEvent::ModelsListed {
                        models: prepared(models, &name, &book),
                        covered: vec![name.clone()],
                        failed: vec![],
                    });
                    let _ = ev_tx.send(AgentEvent::ModelsNote {
                        note: Some(format!(
                            "from {} ago · refreshing",
                            ryter_core::llm::model_cache::age(secs)
                        )),
                    });
                }
                if let std::collections::btree_map::Entry::Vacant(slot) =
                    fetching.entry(name.clone())
                {
                    generation += 1;
                    slot.insert((std::time::Instant::now(), false, generation));
                    // A client of its own, made on the thread that uses it. The
                    // agent's client keeps its connections on the worker's
                    // runtime, which only runs while the worker is busy; a
                    // fetch from another thread stalled on them for good.
                    let provider: Arc<dyn Provider> = match cfg.connections.get(&name) {
                        Some(c) => {
                            let key =
                                resolve_secret(&cfg, &ConnectionId::new(&name)).unwrap_or_default();
                            Arc::new(http_provider(c, key))
                        }
                        None => a.provider.clone(),
                    };
                    fetch_models(vec![(name, generation, provider)], fetch_tx.clone());
                }
            }
            Ok(Work::Reconnect {
                name,
                model: new_model,
                key: new_key,
            }) => {
                let Some(c) = cfg.connections.get(&name).cloned() else {
                    send_err(&ev_tx, format!("unknown connection {name}"));
                    continue;
                };
                live_key = new_key.clone();
                if let Some(a) = &mut agent {
                    a.provider = Arc::new(http_provider(&c, new_key));
                    // The session's turns are priced on the connection
                    // they run on: the book takes that connection's list.
                    a.book = book_for(&cfg, &home, &name);
                    a.connection = name.clone();
                    a.model = new_model.clone();
                    let _ = a.session.set_route(name, new_model);
                    refresh_live(a, &live_status, &live_spend, &live_transcript);
                } else if let Some(mut s) = session_hold.take() {
                    let _ = s.set_route(name.clone(), new_model.clone());
                    let mut a = build_agent(BuildAgent {
                        cfg: &cfg,
                        profile,
                        conn: c,
                        key: new_key,
                        session: s,
                        cwd: &cwd,
                        home: &home,
                        trusted,
                        conn_name: name,
                        model: new_model,
                        always_approve,
                        yolo,
                        ev_tx: ev_tx.clone(),
                        cancel: cancel.clone(),
                        steer: steer.clone(),
                        user_io: user_io.clone(),
                    });
                    if let Err(e) = a.fire_session_start() {
                        send_err(&ev_tx, e.to_string());
                    }
                    refresh_live(&a, &live_status, &live_spend, &live_transcript);
                    let _ = ev_tx.send(a.checkpoint_event());
                    // As at startup: a product an earlier session left
                    // running is still this one's to stop.
                    let _ = a.announce_product();
                    hand_held_effort(&mut a, &mut held_effort, &ev_tx);
                    agent = Some(a);
                }
            }
        }
        // The lists that came, after the work: a `SetConnections` sent
        // before a result arrived is applied first, so the result of a
        // fetch for a connection removed meanwhile is nobody's.
        while let Ok(done) = fetch_rx.try_recv() {
            let book = PriceBook::load(&cfg, &home);
            let mut all = Vec::new();
            let mut covered = Vec::new();
            let mut failed = Vec::new();
            for (name, fetched, result) in done.results {
                // Only the fetch the slot holds is current. One whose slot
                // is gone (removed in `/provider` while its list was out)
                // or taken by a newer fetch (added again since) is
                // nobody's: its cache is not written, and it is neither
                // covered nor failed.
                match fetching.get(&name) {
                    Some((_, _, g)) if *g == fetched => {
                        fetching.remove(&name);
                    }
                    _ => continue,
                }
                if !cfg.connections.contains_key(&name) {
                    continue;
                }
                standing.remove(&name);
                match result {
                    Ok(models) => {
                        // An empty list is an answer (an account with no
                        // model that takes tools), not a failure: the last
                        // list goes with it, or the next opening shows it.
                        if models.is_empty() {
                            ryter_core::llm::model_cache::forget(&home, &name);
                        } else {
                            ryter_core::llm::model_cache::save(&home, &name, &models);
                        }
                        covered.push(name.clone());
                        all.extend(prepared(models, &name, &book));
                    }
                    Err(e) => {
                        // Keep what the picker already shows: the cached list.
                        match ryter_core::llm::model_cache::load(&home, &name) {
                            Some((models, secs)) => {
                                standing.insert(
                                    name.clone(),
                                    format!(
                                        "{name} slow · list from {} ago",
                                        ryter_core::llm::model_cache::age(secs)
                                    ),
                                );
                                covered.push(name.clone());
                                all.extend(prepared(models, &name, &book));
                            }
                            None => {
                                failed.push(name.clone());
                                standing.insert(
                                    name.clone(),
                                    format!("{name} didn't answer · try again"),
                                );
                                send_err(
                                    &ev_tx,
                                    format!(
                                        "{name}'s model list didn't come ({e}). Open /models to \
                                         try again."
                                    ),
                                );
                            }
                        }
                    }
                }
            }
            if let Some(a) = &mut agent {
                // The book prices the session's turns. It was built from
                // the last list at startup, and it keeps the first rate it
                // sees for an id, so the fresh list is laid in by building
                // it again from the file just written, from the provider's
                // own rows: ingesting the picker's rows over it would have
                // kept every old rate.
                if covered.contains(&a.connection) {
                    a.book = book_for(&cfg, &home, &a.connection);
                }
            }
            let _ = ev_tx.send(AgentEvent::ModelsListed {
                models: all,
                covered,
                failed,
            });
            if let Some(note) = note_after(&standing, !fetching.is_empty()) {
                let _ = ev_tx.send(AgentEvent::ModelsNote { note });
            }
        }
    }
    // Ryter is closing: the session ends here.
    if let Some(a) = &agent {
        a.fire_session_end("exit");
    }
}

/// Tries a model chosen for a seat in either screen, on a thread of its
/// own, and answers with `AgentEvent::ModelChecked` on the session's event
/// channel, so a model the account can't use fails when it's chosen, not on
/// the first real message. Not a `Work` message: the worker takes those
/// only between turns, and a model chosen while a turn runs is answered
/// now, not when the turn ends.
#[derive(Clone)]
pub struct ModelChecks {
    tx: mpsc::Sender<AgentEvent>,
}

impl ModelChecks {
    /// Checks that answer on `tx`.
    pub fn new(tx: mpsc::Sender<AgentEvent>) -> Self {
        Self { tx }
    }

    /// Try `model` on `connection` with the screen's own config. `seat` is
    /// whose model it is: `all modes`, or a mode (`plan`, `build`).
    pub fn check(&self, cfg: &Config, seat: &str, connection: &str, model: &str) {
        let cfg = cfg.clone();
        let tx = self.tx.clone();
        let (seat, connection, model) =
            (seat.to_string(), connection.to_string(), model.to_string());
        std::thread::spawn(move || {
            let error = check_model(&cfg, &connection, &model).err();
            let _ = tx.send(AgentEvent::ModelChecked {
                seat,
                connection,
                model,
                error,
            });
        });
    }
}

/// One tiny request with a tool to `model` on `connection`
/// ([`ryter_core::probe_model`]): it catches a data policy, missing tool
/// support, no credits or a retired model when the model is chosen. Its
/// own runtime and client, made on the thread that uses them.
pub fn check_model(cfg: &Config, connection: &str, model: &str) -> Result<(), String> {
    check_model_with(cfg, connection, model, |c| {
        resolve_secret(cfg, &ConnectionId::new(c)).ok()
    })
}

/// [`check_model`] with the connection's key found by `key` (tests give
/// one that reads no home, environment or keyring).
fn check_model_with(
    cfg: &Config,
    connection: &str,
    model: &str,
    key: impl Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let Some(conn) = cfg.connections.get(connection) else {
        return Err(format!("unknown connection {connection}"));
    };
    let Some(key) = key(connection) else {
        return Err(format!("no key for {connection}"));
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let p = http_provider(conn, key);
    rt.block_on(ryter_core::probe_model(&p, model))
}

/// Ask a side question, unless it was stopped while it waited: then
/// nothing is sent, and nothing is spent.
fn run_btw(
    a: &mut Agent,
    rt: &tokio::runtime::Runtime,
    question: &str,
    stop: &BtwStop,
) -> AgentEvent {
    a.ctx.cancel.reset();
    let mode = a.role;
    let model = a.mode_model();
    // Read after the reset: a stop that came while it waited is kept.
    let got = if stop.is_stopped() {
        Err(ryter_core::Error::Cancelled)
    } else {
        rt.block_on(a.btw(question))
    };
    btw_event(question, mode, &model, got)
}

/// What a side question came to, as the screens are told it.
fn btw_event(
    question: &str,
    mode: Role,
    model: &str,
    got: ryter_core::Result<ryter_core::BtwAnswer>,
) -> AgentEvent {
    match got {
        Ok(b) => AgentEvent::Btw {
            question: question.to_string(),
            mode: b.mode,
            model: b.model,
            answer: (!b.answer.is_empty()).then_some(b.answer),
            error: b.stopped,
            usd: b.usd,
        },
        Err(e) => AgentEvent::Btw {
            question: question.to_string(),
            mode,
            model: model.to_string(),
            answer: None,
            error: Some(match e {
                ryter_core::Error::Cancelled => "stopped".into(),
                e => e.to_string(),
            }),
            usd: None,
        },
    }
}

/// Whether two session folders are the same one, however they were spelled.
fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(x), Ok(y)) if x == y
        )
}

/// [`Work::MarkSession`] on the open session. Returns whether its title
/// changed.
fn mark_open(
    s: &mut ryter_core::session::Session,
    title: Option<&str>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> ryter_core::Result<bool> {
    let was = s.meta.title.clone();
    if let Some(t) = title {
        s.rename(t)?;
    }
    if let Some(p) = pinned {
        s.set_pinned(p)?;
    }
    if let Some(a) = archived {
        s.set_archived(a)?;
    }
    Ok(s.meta.title != was)
}

fn send_err(tx: &mpsc::Sender<AgentEvent>, message: String) {
    let _ = tx.send(AgentEvent::Error {
        message,
        turn: false,
    });
}

/// The routing rules on `name` changed in `/provider`: every copy of the
/// config learns them (the worker's, and the agent's own, which a hat or
/// the scout on another connection builds its provider from), and the
/// live provider, when `name` is its connection, is rebuilt with the key
/// it was connected with, so the next call carries the rules. The key is
/// not resolved again: it used to be, and a key gone since connect left
/// the old provider live under a screen that showed the new rules.
/// Returns whether the live provider was rebuilt.
fn apply_routing(
    cfg: &mut Config,
    agent: Option<&mut Agent>,
    live_key: &str,
    name: &str,
    routing: Option<Box<ryter_core::RoutingConfig>>,
) -> bool {
    let Some(c) = cfg.connections.get_mut(name) else {
        return false;
    };
    c.routing = routing.clone();
    let Some(a) = agent else {
        return false;
    };
    if let Some(own) = &mut a.cfg {
        if let Some(c) = own.connections.get_mut(name) {
            c.routing = routing;
        }
    }
    if a.connection != name {
        return false;
    }
    a.provider = Arc::new(http_provider(&cfg.connections[name], live_key.to_string()));
    true
}

/// Git work with no agent to scope it: under the profile, when there is one.
fn scoped<T: Send>(
    scope: &Option<sandbox::Scope>,
    cwd: &Path,
    notes: &Path,
    run: impl FnOnce() -> ryter_core::Result<T> + Send,
) -> ryter_core::Result<T> {
    match scope {
        Some(scope) => scope.run(cwd, notes, run),
        None => run(),
    }
}

fn session_event(a: &Agent) -> AgentEvent {
    AgentEvent::Session {
        id: a.session.meta.id.to_string(),
        title: a.session.meta.title.clone(),
    }
}

/// The settings the screen can change while a session runs, as it has
/// them now.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSettings {
    /// Rounds one message may use; `0` lifts the cap.
    pub rounds: u32,
    /// Web tools.
    pub web: bool,
    /// Claude Code's rules and skills (#121).
    pub claude: bool,
    /// Open pages the model shows in the browser.
    pub open_pages: bool,
}

/// Apply the screen's settings to the worker's copy of the config and to
/// the agent, when there is one.
fn apply_settings(cfg: &mut Config, agent: Option<&mut Agent>, live: &LiveSettings) {
    // The worker's copy too: an agent rebuilt later (a provider switch)
    // starts from it, and used to lose live changes.
    let apply = |c: &mut Config| {
        c.limits.rounds = live.rounds;
        c.features.web = live.web;
        c.features.claude = live.claude;
        c.ui.open_pages = live.open_pages;
    };
    apply(cfg);
    if let Some(a) = agent {
        a.max_turns = ryter_core::config::rounds_cap(live.rounds);
        a.ctx.web = live.web;
        if let Some(c) = &mut a.cfg {
            apply(c);
        }
    }
}

fn swap_session(a: &mut Agent, s: Session) {
    a.swap_session(s);
}

/// Go on in session `s` (resumed or forked): its mode, model and
/// connection, and the screens told.
fn go_on_in(
    a: &mut Agent,
    s: Session,
    ev_tx: &mpsc::Sender<AgentEvent>,
    live_status: &Mutex<StatusSnapshot>,
    live_spend: &Mutex<String>,
    live_transcript: &Mutex<String>,
) {
    // A session left in crew mode, before it was removed, opens in build.
    let role = s.meta.mode.map_or(Role::Build, Role::hat);
    swap_session(a, s);
    let _ = a.put_on(role);
    a.model = a.session.meta.model.clone();
    // A session saved under a connection's old name runs on the new one,
    // as at startup.
    a.connection = ryter_core::canonical_connection(&a.session.meta.connection).to_string();
    refresh_live(a, live_status, live_spend, live_transcript);
    let _ = ev_tx.send(session_event(a));
    let _ = ev_tx.send(a.checkpoint_event());
    let _ = ev_tx.send(a.todos_event());
}

/// The session the worker is on: the agent's, or the one held until a
/// connection is set up.
/// `/effort`: the live agent takes the choice and says so; with none (the
/// session held without a key), the worker keeps it for the agent a later
/// connection builds, and says so itself, so the screens show it either
/// way.
fn choose_effort(
    agent: Option<&mut Agent>,
    held: &mut ryter_core::llm::effort::Override,
    scope: ryter_core::llm::effort::Scope,
    choice: Option<String>,
    ev_tx: &mpsc::Sender<AgentEvent>,
) {
    match agent {
        Some(a) => a.set_effort(scope, choice),
        None => {
            held.set(scope, choice);
            let _ = ev_tx.send(effort_event(held));
        }
    }
}

/// An agent built from the held session takes the effort chosen while it
/// was held.
fn hand_held_effort(
    a: &mut Agent,
    held: &mut ryter_core::llm::effort::Override,
    ev_tx: &mpsc::Sender<AgentEvent>,
) {
    let held = std::mem::take(held);
    if held != Default::default() {
        a.controls.effort = held;
        let _ = ev_tx.send(effort_event(&a.controls.effort));
    }
}

/// The effort as the screens are told it.
fn effort_event(o: &ryter_core::llm::effort::Override) -> AgentEvent {
    AgentEvent::Effort {
        next: o.next.clone(),
        session: o.session.clone(),
    }
}

fn current<'a>(agent: &'a Option<Agent>, hold: &'a Option<Session>) -> Option<&'a Session> {
    agent.as_ref().map(|a| &a.session).or(hold.as_ref())
}

fn enrich(m: &mut ryter_core::ModelInfo, book: &PriceBook) {
    if m.input_per_million.is_none() {
        if let Some(r) = book.rates(&m.id) {
            m.input_per_million = Some(r.input_per_million);
            m.output_per_million = Some(r.output_per_million);
        }
    }
    if m.context_length.is_none() {
        m.context_length = Some(ryter_core::window_for(&m.id));
    }
}

/// The text of the MCP prompt `call` names, from its server, with its
/// words bound to the prompt's arguments; or what to say instead.
pub fn mcp_prompt_text(
    hub: Option<&Arc<Mutex<ryter_core::McpHub>>>,
    call: &crate::slash::McpPromptCall,
    cancel: &Cancel,
) -> std::result::Result<(String, Vec<ryter_core::media::Part>), String> {
    let name = ryter_core::mcp::prompt_command(&call.server, &call.prompt);
    let hub = hub.ok_or_else(|| format!("/{name}: no MCP servers are connected"))?;
    let (declared, live) = {
        let h = hub
            .lock()
            .map_err(|_| "the session's MCP hub failed".to_string())?;
        let declared = h
            .prompts()
            .into_iter()
            .find(|p| p.server == call.server && p.name == call.prompt)
            .map(|p| p.arguments)
            .ok_or_else(|| {
                if h.knows(&call.server) {
                    format!(
                        "MCP server {} offers no prompt {}",
                        call.server, call.prompt
                    )
                } else {
                    format!("no MCP server is called {}", call.server)
                }
            })?;
        (declared, h.need(&call.server).map_err(|e| e.to_string())?)
    };
    let args = crate::slash::bind_prompt_args(call, &declared)?;
    ryter_core::mcp::get_prompt(&live, &call.prompt, &args, Some(cancel)).map_err(|e| e.to_string())
}

/// Start the outbound servers, each state told as an `McpStatus` event as
/// it changes, for as long as the hub lives.
fn connect_mcp(
    servers: &BTreeMap<String, McpServerConfig>,
    tx: &mpsc::Sender<AgentEvent>,
) -> Option<Arc<Mutex<ryter_core::McpHub>>> {
    let tx = tx.clone();
    let sink: ryter_core::mcp::StatusSink = Arc::new(move |servers| {
        let _ = tx.send(AgentEvent::McpStatus { servers });
    });
    ryter_core::McpHub::connect_watched(servers, Some(sink))
        .ok()
        .map(|h| Arc::new(Mutex::new(h)))
}

/// With no agent to hold them, start the servers only to learn whether
/// they work, stop them, and say so last: a server that came up is told
/// down, since nothing is running once the probe ends.
fn probe_mcp(servers: &BTreeMap<String, McpServerConfig>, tx: &mpsc::Sender<AgentEvent>) {
    let Some(hub) = connect_mcp(servers, tx) else {
        return;
    };
    let status = hub.lock().map(|h| h.status()).unwrap_or_default();
    drop(hub);
    let _ = tx.send(AgentEvent::McpStatus {
        servers: probed(status),
    });
}

/// The states a probe leaves: up becomes down, with what it found.
fn probed(status: Vec<ryter_core::mcp::McpServerStatus>) -> Vec<ryter_core::mcp::McpServerStatus> {
    use ryter_core::mcp::McpServerState;
    status
        .into_iter()
        .map(|s| match s.state {
            McpServerState::Up { tools } => ryter_core::mcp::McpServerStatus::new(
                &s.name,
                McpServerState::Down {
                    reason: format!(
                        "not running until a provider is set (it started with {tools} tool{})",
                        if tools == 1 { "" } else { "s" }
                    ),
                },
            ),
            _ => s,
        })
        .collect()
}

fn refresh_live(
    agent: &Agent,
    status: &Mutex<StatusSnapshot>,
    spend: &Mutex<String>,
    transcript: &Mutex<String>,
) {
    let text = ryter_core::mcp::transcript_snapshot(&agent.session.transcript);
    if let Ok(mut saved) = transcript.lock() {
        *saved = text;
    }
    if let Ok(mut s) = status.lock() {
        *s = StatusSnapshot {
            model: agent.model.clone(),
            connection: agent.connection.clone(),
            session: agent.session.meta.id.to_string(),
            last_error: String::new(),
        };
    }
    if let Ok(mut s) = spend.lock() {
        *s = ryter_core::format_usd(agent.session.meta.spend_usd_total);
    }
}

struct BuildAgent<'a> {
    cfg: &'a Config,
    profile: sandbox::SandboxProfile,
    conn: ConnectionConfig,
    key: String,
    session: Session,
    cwd: &'a Path,
    home: &'a Path,
    trusted: bool,
    conn_name: String,
    model: String,
    always_approve: bool,
    yolo: bool,
    ev_tx: mpsc::Sender<AgentEvent>,
    cancel: Arc<Cancel>,
    steer: ryter_core::steer::Steer,
    user_io: UserIo,
}

fn build_agent(b: BuildAgent<'_>) -> Agent {
    let provider = http_provider(&b.conn, b.key);
    let notes = b.session.notes_dir();
    // The build hat, unless the session was left in another. A session
    // left in crew mode, before it was removed, opens in build too.
    let role = b.session.meta.mode.map_or(Role::Build, Role::hat);
    let last_input_tokens = b.session.last_input_tokens();
    Agent {
        provider: Arc::new(provider),
        book: book_for(b.cfg, b.home, &b.conn_name),
        session: b.session,
        ctx: ToolContext {
            sandbox: sandbox::Scope::for_profile(b.profile, b.home),
            live: None,
            workspace: b.cwd.to_path_buf(),
            notes_dir: notes,
            role,
            always_approve: b.always_approve,
            yolo: b.yolo,
            permissions: Arc::new(b.cfg.permissions.clone()),
            mcp: connect_mcp(&b.cfg.mcp_servers, &b.ev_tx),
            hooks: if b.cfg.hooks.is_empty() {
                None
            } else {
                Some(Arc::new(HookSet::from_config(&b.cfg.hooks)))
            },
            cancel: b.cancel,
            user_io: Some(b.user_io),
            served: false,
            allowed: Default::default(),
            web: b.cfg.features.web,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: ryter_core::tools::Search::from_config(&b.cfg.search),
            seen: Default::default(),
            ignores: ryter_core::ryterignore::Ignores::from_config(&b.cfg.ignore),
            redact: ryter_core::redact::Redact::new(ryter_core::redact::Redactor::for_project(
                b.cfg.security.redact,
                b.cwd,
            )),
        },
        connection: b.conn_name,
        model: b.model,
        role,
        max_turns: ryter_core::config::rounds_cap(b.cfg.limits.rounds),
        told_dearer: Vec::new(),
        prompt_cache: Default::default(),
        controls: Default::default(),
        sink: Some(b.ev_tx),
        steer: b.steer,
        home: b.home.to_path_buf(),
        project_root: Some(b.cwd.to_path_buf()),
        trusted: b.trusted,
        context_window: 0,
        cfg: Some(b.cfg.clone()),
        machine: ryter_core::prompt::machine_for(b.profile),
        product: None,
        told_no_checkpoints: None,
        turn: 0,
        last_input_tokens,
        project_map: None,
        observed: None,
        session_edits: Vec::new(),
        last_formatted: Vec::new(),
        last_command_took: std::time::Duration::ZERO,
        last_check: None,
        session_turns: 0,
        skills: Default::default(),
        nested_instructions: Vec::new(),
        unanswered: Vec::new(),
    }
}

/// What an `/undo` or `/redo` tells the screens: a plain notice, or a
/// refusal over the user's edits that they can force.
fn undo_event(redo: bool, out: ryter_core::UndoOutcome) -> AgentEvent {
    if out.clash.is_empty() {
        AgentEvent::Notice {
            message: out.message,
        }
    } else {
        AgentEvent::UndoRefused {
            redo,
            message: out.message,
            paths: out.clash,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MCP prompt that can't be had says why, and starts no turn.
    #[test]
    fn an_mcp_prompt_that_cant_be_had_says_why() {
        let call = |line: &str| match crate::slash::resolve(&Default::default(), line) {
            crate::slash::Slash::McpPrompt(c) => c,
            other => panic!("{other:?}"),
        };
        let cancel = Cancel::new();
        assert_eq!(
            mcp_prompt_text(None, &call("/mcp__gh__review 1"), &cancel).unwrap_err(),
            "/mcp__gh__review: no MCP servers are connected"
        );
        let hub = Arc::new(Mutex::new(ryter_core::McpHub::new()));
        assert_eq!(
            mcp_prompt_text(Some(&hub), &call("/mcp__gh__review"), &cancel).unwrap_err(),
            "no MCP server is called gh"
        );
    }

    /// A routing change reaches the live provider whole, without the key
    /// being resolved again: with no key resolvable anywhere, the live
    /// provider is still rebuilt with the rules and both copies of the
    /// config carry them. A key gone since connect used to leave the old
    /// provider live under a screen that showed the new rules. Another
    /// connection's rules reach the copies and leave the live provider.
    #[test]
    fn routing_applies_whole_without_resolving_the_key() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut cfg = Config::default();
        // A connection whose key is nowhere: not in the environment, not
        // in a file, so the test does not depend on the machine's keys.
        let mut ghost = cfg.connections["openrouter"].clone();
        ghost.env_key = Some("RYTER_TEST_KEY_THAT_IS_NOT_SET".into());
        ghost.api_key = None;
        cfg.connections.insert("ghost".into(), ghost.clone());
        cfg.connections.insert("other".into(), ghost.clone());
        assert!(
            resolve_secret(&cfg, &ConnectionId::new("ghost")).is_err(),
            "no key must be resolvable for the ghost connection"
        );
        let session = Session::create(home.path(), cwd.path(), "ghost".into(), "m".into()).unwrap();
        let (ev_tx, _ev_rx) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let mut a = build_agent(BuildAgent {
            cfg: &cfg,
            profile: SandboxProfile::Off,
            conn: ghost,
            key: "the-key-at-connect".into(),
            session,
            cwd: cwd.path(),
            home: home.path(),
            trusted: false,
            conn_name: "ghost".into(),
            model: "m".into(),
            always_approve: false,
            yolo: false,
            ev_tx,
            cancel: Cancel::new(),
            steer: Default::default(),
            user_io,
        });
        let rules = Box::new(ryter_core::RoutingConfig {
            order: vec!["cerebras".into()],
            ..ryter_core::RoutingConfig::default()
        });
        let before = a.provider.clone();
        assert!(apply_routing(
            &mut cfg,
            Some(&mut a),
            "the-key-at-connect",
            "ghost",
            Some(rules.clone())
        ));
        assert!(
            !Arc::ptr_eq(&before, &a.provider),
            "the live provider is rebuilt with the rules"
        );
        assert_eq!(cfg.connections["ghost"].routing, Some(rules.clone()));
        assert_eq!(
            a.cfg.as_ref().unwrap().connections["ghost"].routing,
            Some(rules.clone())
        );
        // Another connection: the copies learn, the live provider stays.
        let live = a.provider.clone();
        assert!(!apply_routing(
            &mut cfg,
            Some(&mut a),
            "the-key-at-connect",
            "other",
            Some(rules.clone())
        ));
        assert!(Arc::ptr_eq(&live, &a.provider));
        assert_eq!(cfg.connections["other"].routing, Some(rules.clone()));
        assert_eq!(
            a.cfg.as_ref().unwrap().connections["other"].routing,
            Some(rules)
        );
        // A clear is applied the same way.
        assert!(apply_routing(
            &mut cfg,
            Some(&mut a),
            "the-key-at-connect",
            "ghost",
            None
        ));
        assert_eq!(cfg.connections["ghost"].routing, None);
        assert_eq!(a.cfg.as_ref().unwrap().connections["ghost"].routing, None);
    }

    /// `/effort` while the session is held with no agent (no key yet) is
    /// kept, said to the screens, and handed to the agent a later
    /// connection builds: the screen's confirmation holds. It used to be
    /// dropped, and the agent started with nothing chosen.
    #[test]
    fn effort_chosen_with_no_agent_is_kept_for_the_one_built_later() {
        use ryter_core::llm::effort::{Override, Scope};
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut cfg = Config::default();
        let mut ghost = cfg.connections["openrouter"].clone();
        ghost.env_key = Some("RYTER_TEST_KEY_THAT_IS_NOT_SET".into());
        ghost.api_key = None;
        cfg.connections.insert("ghost".into(), ghost.clone());
        let (ev_tx, ev_rx) = mpsc::channel();
        let mut held = Override::default();
        choose_effort(None, &mut held, Scope::Session, Some("high".into()), &ev_tx);
        choose_effort(None, &mut held, Scope::Next, Some("low".into()), &ev_tx);
        let told: Vec<_> = ev_rx
            .try_iter()
            .map(|e| match e {
                AgentEvent::Effort { next, session } => (next, session),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            told,
            vec![
                (None, Some("high".into())),
                (Some("low".into()), Some("high".into()))
            ]
        );
        // The agent a later connection builds takes it.
        let session = Session::create(home.path(), cwd.path(), "ghost".into(), "m".into()).unwrap();
        let (user_io, _asks) = UserIo::pair();
        let mut a = build_agent(BuildAgent {
            cfg: &cfg,
            profile: SandboxProfile::Off,
            conn: ghost,
            key: "k".into(),
            session,
            cwd: cwd.path(),
            home: home.path(),
            trusted: false,
            conn_name: "ghost".into(),
            model: "m".into(),
            always_approve: false,
            yolo: false,
            ev_tx: ev_tx.clone(),
            cancel: Cancel::new(),
            steer: Default::default(),
            user_io,
        });
        assert_eq!(a.controls.effort, Override::default());
        hand_held_effort(&mut a, &mut held, &ev_tx);
        assert_eq!(a.controls.effort.session.as_deref(), Some("high"));
        assert_eq!(a.controls.effort.next.as_deref(), Some("low"));
        assert_eq!(held, Override::default(), "handed over, not kept twice");
        assert!(ev_rx.try_iter().any(|e| matches!(
            e,
            AgentEvent::Effort { next: Some(n), session: Some(s) } if n == "low" && s == "high"
        )));
        // With a live agent, the agent takes the choice itself.
        choose_effort(Some(&mut a), &mut held, Scope::Next, None, &ev_tx);
        assert_eq!(a.controls.effort.next, None);
        assert_eq!(held, Override::default());
        // Nothing held: the agent is left as it is, and nothing is said.
        hand_held_effort(&mut a, &mut held, &ev_tx);
        assert_eq!(a.controls.effort.session.as_deref(), Some("high"));
    }

    /// A side question stopped while it waited behind other work is not
    /// sent: the worker's reset of the shared cancel flag, when it takes
    /// the question up, does not wipe the stop. One not stopped is asked.
    #[test]
    fn a_side_question_stopped_while_it_waits_is_never_sent() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let mut cfg = Config::default();
        let mut ghost = cfg.connections["openrouter"].clone();
        ghost.env_key = Some("RYTER_TEST_KEY_THAT_IS_NOT_SET".into());
        ghost.api_key = None;
        cfg.connections.insert("ghost".into(), ghost.clone());
        let session = Session::create(home.path(), cwd.path(), "ghost".into(), "m".into()).unwrap();
        let (ev_tx, _ev_rx) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let cancel = Cancel::new();
        let mut a = build_agent(BuildAgent {
            cfg: &cfg,
            profile: SandboxProfile::Off,
            conn: ghost,
            key: "k".into(),
            session,
            cwd: cwd.path(),
            home: home.path(),
            trusted: false,
            conn_name: "ghost".into(),
            model: "m".into(),
            always_approve: false,
            yolo: false,
            ev_tx,
            cancel: cancel.clone(),
            steer: Default::default(),
            user_io,
        });
        let asked = Arc::new(ryter_core::llm::ReplayProvider::new(vec![
            ryter_core::llm::StreamDelta::Text("a side answer".into()),
            ryter_core::llm::StreamDelta::Done,
        ]));
        a.provider = asked;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Stopped before the worker took it up: nothing goes out.
        let stop = BtwStop::new();
        stop.stop(&cancel, false);
        assert!(cancel.is_cancelled());
        match run_btw(&mut a, &rt, "what is this?", &stop) {
            AgentEvent::Btw { answer, error, .. } => {
                assert_eq!(answer, None);
                assert_eq!(error.as_deref(), Some("stopped"));
            }
            other => panic!("{other:?}"),
        }
        assert!(
            a.session.spend_log().unwrap().is_empty(),
            "nothing was sent, so nothing was spent"
        );
        // A stop while a turn runs marks the question, and leaves the
        // turn's flag alone.
        let held = BtwStop::new();
        cancel.reset();
        held.stop(&cancel, true);
        assert!(held.is_stopped());
        assert!(!cancel.is_cancelled());
        // A question not stopped is asked, after an earlier stop.
        match run_btw(&mut a, &rt, "what is this?", &BtwStop::new()) {
            AgentEvent::Btw { answer, error, .. } => {
                assert_eq!(answer.as_deref(), Some("a side answer"));
                assert_eq!(error, None);
            }
            other => panic!("{other:?}"),
        }
    }

    /// A model on a connection Ryter doesn't have, or one with no key,
    /// fails the check with the words both screens show, without a
    /// request leaving the machine. The key is looked for nowhere real: no
    /// home, environment or keyring.
    #[test]
    fn a_check_without_a_connection_or_a_key_says_why() {
        let mut cfg = Config::default();
        let ghost = cfg.connections["openrouter"].clone();
        cfg.connections.insert("ghost".into(), ghost);
        let nowhere = |_: &str| None;
        assert_eq!(
            check_model_with(&cfg, "nowhere", "m", |_| panic!("no key is looked for")),
            Err("unknown connection nowhere".into())
        );
        assert_eq!(
            check_model_with(&cfg, "ghost", "m", nowhere),
            Err("no key for ghost".into())
        );
    }

    /// A chosen model is answered on the event channel by a thread of its
    /// own: no worker takes the check, so a turn running can't hold it.
    #[test]
    fn a_model_check_answers_without_the_worker() {
        let (tx, rx) = mpsc::channel();
        let checks = ModelChecks::new(tx);
        checks.check(&Config::default(), "plan", "nowhere", "m");
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the check answered");
        match got {
            AgentEvent::ModelChecked {
                seat,
                connection,
                model,
                error,
            } => {
                assert_eq!(seat, "plan");
                assert_eq!(connection, "nowhere");
                assert_eq!(model, "m");
                assert_eq!(error.as_deref(), Some("unknown connection nowhere"));
            }
            other => panic!("expected ModelChecked, got {other:?}"),
        }
    }

    /// A fake stdio MCP server in `sh`: it writes its pid to `pid`, then
    /// answers `initialize` and `tools/list` with one tool, whatever it is
    /// sent, and waits. A builtin-only loop, so killing it ends it.
    fn fake_server(pid: &Path) -> McpServerConfig {
        let init = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{}}}"#;
        let list = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"says it back"}]}}"#;
        McpServerConfig {
            command: "sh".into(),
            args: vec![
                "-c".into(),
                format!(
                    "echo $$ > '{}'; printf '%s\\n%s\\n' '{init}' '{list}'; while read -r _; do :; done",
                    pid.display()
                ),
            ],
            enabled: true,
            env: BTreeMap::new(),
            timeout_secs: None,
            project: false,
        }
    }

    /// The next `McpStatus` in which `fake` is as `want` says.
    fn status_of(
        events: &mpsc::Receiver<AgentEvent>,
        want: impl Fn(&ryter_core::McpServerState) -> bool,
    ) -> ryter_core::McpServerState {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match events.recv_timeout(left).expect("an MCP status in time") {
                AgentEvent::McpStatus { servers } => {
                    if let Some(s) = servers.iter().find(|s| s.name == "fake") {
                        if want(&s.state) {
                            return s.state.clone();
                        }
                    }
                }
                _ => continue,
            }
        }
    }

    /// The acceptance for #217 through the engine both screens share: kill
    /// a server, the session says it is down; `Work::ReconnectMcp` brings
    /// it back with its tools.
    #[test]
    fn a_killed_server_is_down_and_reconnect_brings_it_back() {
        use ryter_core::McpServerState as St;
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let pid_file = home.path().join("fake.pid");
        let mut cfg = Config::default();
        cfg.mcp_servers
            .insert("fake".into(), fake_server(&pid_file));
        let conn = cfg.connections["openrouter"].clone();
        let session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: Some("a-key-never-used".into()),
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        status_of(&events, |s| *s == St::Up { tools: 1 });
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let killed = std::process::Command::new("sh")
            .args(["-c", &format!("kill -9 {}", pid.trim())])
            .status()
            .unwrap();
        assert!(killed.success());
        let down = status_of(&events, |s| matches!(s, St::Down { .. }));
        assert!(down.text().starts_with("down: exited"), "{}", down.text());

        work_tx
            .send(Work::ReconnectMcp {
                name: "fake".into(),
            })
            .unwrap();
        status_of(&events, |s| *s == St::Connecting);
        status_of(&events, |s| *s == St::Up { tools: 1 });
        let again = std::fs::read_to_string(&pid_file).unwrap();
        assert_ne!(again.trim(), pid.trim(), "a new process");
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// With no key there is no agent to hold the servers: `SetMcp` and
    /// `ReconnectMcp` start them only to check them, and the last word is
    /// that they aren't running, not "up".
    #[test]
    fn without_an_agent_a_checked_server_is_not_left_up() {
        use ryter_core::McpServerState as St;
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let pid_file = home.path().join("fake.pid");
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: None,
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        let mut servers = BTreeMap::new();
        servers.insert("fake".to_string(), fake_server(&pid_file));
        work_tx.send(Work::SetMcp { servers }).unwrap();
        for nudge in [
            None,
            Some(Work::ReconnectMcp {
                name: "fake".into(),
            }),
        ] {
            if let Some(w) = nudge {
                work_tx.send(w).unwrap();
            }
            status_of(&events, |s| *s == St::Up { tools: 1 });
            let last = status_of(&events, |s| matches!(s, St::Down { .. }));
            assert!(
                last.text().contains("not running until a provider is set"),
                "{}",
                last.text()
            );
            let pid = std::fs::read_to_string(&pid_file).unwrap();
            let alive = std::process::Command::new("sh")
                .args(["-c", &format!("kill -0 {} 2>/dev/null", pid.trim())])
                .status()
                .unwrap();
            assert!(!alive.success(), "the checked server was stopped");
        }
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// Rewind, fork, export and the lists, before a connection is set up:
    /// the conversation can be rewound, the files wait for the agent, and
    /// each answers with its own event.
    #[test]
    fn rewind_fork_and_export_answer_without_an_agent() {
        use ryter_core::rewind::{ExportFormat, RewindScope};
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let mut session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        for i in 1..=2 {
            session
                .push_message(ryter_core::Message::plain("user", format!("ask {i}")))
                .unwrap();
            session
                .push_message(ryter_core::Message::plain("assistant", format!("said {i}")))
                .unwrap();
        }
        let first = session.meta.id.to_string();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: None,
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        let next = |want: fn(&AgentEvent) -> bool| loop {
            let ev = events.recv_timeout(Duration::from_secs(10)).unwrap();
            if want(&ev) {
                return ev;
            }
        };
        work_tx.send(Work::ListTurns).unwrap();
        let AgentEvent::Turns { items } = next(|e| matches!(e, AgentEvent::Turns { .. })) else {
            unreachable!()
        };
        assert_eq!(items.len(), 2);
        work_tx
            .send(Work::Rewind {
                turn: 2,
                scope: RewindScope::Both,
                force: false,
            })
            .unwrap();
        let AgentEvent::Rewound { done, message, .. } =
            next(|e| matches!(e, AgentEvent::Rewound { .. }))
        else {
            unreachable!()
        };
        assert!(!done);
        assert_eq!(message, crate::wording::REWIND_FILES_NEED_AGENT);
        work_tx
            .send(Work::Rewind {
                turn: 2,
                scope: RewindScope::Conversation,
                force: false,
            })
            .unwrap();
        let AgentEvent::Rewound { done, text, .. } =
            next(|e| matches!(e, AgentEvent::Rewound { .. }))
        else {
            unreachable!()
        };
        assert!(done);
        assert_eq!(text, "ask 2");
        let out = home.path().join("x.json");
        work_tx
            .send(Work::Export {
                id: None,
                format: ExportFormat::Json,
                path: Some(out.clone()),
            })
            .unwrap();
        let AgentEvent::Exported { path, error, .. } =
            next(|e| matches!(e, AgentEvent::Exported { .. }))
        else {
            unreachable!()
        };
        assert_eq!(error, None);
        assert_eq!(path.as_deref(), Some(out.to_str().unwrap()));
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(json["messages"].as_array().unwrap().len(), 2);
        // The same path again is refused, with no --force the screens lack.
        work_tx
            .send(Work::Export {
                id: None,
                format: ExportFormat::Json,
                path: Some(out.clone()),
            })
            .unwrap();
        let AgentEvent::Exported { path, error, .. } =
            next(|e| matches!(e, AgentEvent::Exported { .. }))
        else {
            unreachable!()
        };
        assert_eq!(path, None);
        let why = error.unwrap();
        assert!(
            why.ends_with("is already there, so nothing was written.") && !why.contains("--force"),
            "{why}"
        );
        // A screen's export takes a free name each time, beside the others.
        let mut screens = Vec::new();
        for _ in 0..2 {
            work_tx
                .send(Work::Export {
                    id: None,
                    format: ExportFormat::Md,
                    path: None,
                })
                .unwrap();
            let AgentEvent::Exported { path, error, .. } =
                next(|e| matches!(e, AgentEvent::Exported { .. }))
            else {
                unreachable!()
            };
            assert_eq!(error, None);
            screens.push(std::path::PathBuf::from(path.unwrap()));
        }
        assert_ne!(screens[0], screens[1]);
        for p in &screens {
            assert!(
                p.starts_with(home.path().join("exports")),
                "{}",
                p.display()
            );
            assert!(!std::fs::read_to_string(p).unwrap().is_empty());
        }
        work_tx
            .send(Work::Fork {
                id: None,
                upto: None,
            })
            .unwrap();
        let AgentEvent::Forked { id, from, .. } = next(|e| matches!(e, AgentEvent::Forked { .. }))
        else {
            unreachable!()
        };
        assert_eq!(from, first);
        let AgentEvent::Session { id: now, .. } = next(|e| matches!(e, AgentEvent::Session { .. }))
        else {
            unreachable!()
        };
        assert_eq!(now, id);
        let AgentEvent::Notice { message } = next(|e| matches!(e, AgentEvent::Notice { .. }))
        else {
            unreachable!()
        };
        assert_eq!(message, crate::wording::FORK_NO_CHECKPOINTS);
        work_tx.send(Work::ListCheckpoints).unwrap();
        let AgentEvent::Checkpoints { items } =
            next(|e| matches!(e, AgentEvent::Checkpoints { .. }))
        else {
            unreachable!()
        };
        assert!(items.is_empty());
        // Another project's session, by its id: neither forked nor
        // exported from here (#247).
        let elsewhere = tempfile::TempDir::new().unwrap();
        let theirs = Session::create(
            home.path(),
            elsewhere.path(),
            "openrouter".into(),
            "m".into(),
        )
        .unwrap();
        let theirs = theirs.meta.id.to_string();
        work_tx
            .send(Work::Fork {
                id: Some(theirs.clone()),
                upto: None,
            })
            .unwrap();
        let AgentEvent::Error { message, .. } = next(|e| matches!(e, AgentEvent::Error { .. }))
        else {
            unreachable!()
        };
        assert!(
            message.starts_with("not forked") && message.contains("belongs to another directory"),
            "{message}"
        );
        work_tx
            .send(Work::Export {
                id: Some(theirs),
                format: ExportFormat::Md,
                path: None,
            })
            .unwrap();
        let AgentEvent::Exported { path, error, .. } =
            next(|e| matches!(e, AgentEvent::Exported { .. }))
        else {
            unreachable!()
        };
        assert_eq!(path, None);
        assert!(
            error
                .as_deref()
                .is_some_and(|e| e.contains("belongs to another directory")),
            "{error:?}"
        );
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// The pre-commit secret check (0.80.0), as both screens' /commit send
    /// it: a staged AWS key holds the commit and names file, line and kind
    /// (never the value); Back (sending nothing) leaves it staged and
    /// uncommitted; the yes commits it; a clean diff commits at once.
    #[test]
    fn a_commit_holding_a_secret_waits_for_the_yes() {
        use ryter_core::git::git;
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let p = cwd.path();
        git(p, &["init", "-q"]).unwrap();
        git(p, &["config", "user.email", "t@t"]).unwrap();
        git(p, &["config", "user.name", "t"]).unwrap();
        git(p, &["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(p.join("a.txt"), "one\n").unwrap();
        git(p, &["add", "."]).unwrap();
        git(p, &["commit", "-qm", "first"]).unwrap();
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let session = Session::create(home.path(), p, "openrouter".into(), "m".into()).unwrap();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = p.to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: None,
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        let next = || loop {
            let ev = events.recv_timeout(Duration::from_secs(10)).unwrap();
            if matches!(
                ev,
                AgentEvent::CommitHeld { .. } | AgentEvent::Committed { .. }
            ) {
                return ev;
            }
        };
        let commit = |anyway: bool| Work::Commit {
            paths: vec!["conf.py".into()],
            message: "Add the config\n".into(),
            anyway,
        };
        let key = format!("AKIA{}", "Q7ZK3M2N8P4R6T1V");
        std::fs::write(p.join("conf.py"), format!("region = 'eu'\nkey = '{key}'\n")).unwrap();
        git(p, &["add", "conf.py"]).unwrap();
        let head = || git(p, &["rev-parse", "HEAD"]).unwrap();
        let first = head();
        work_tx.send(commit(false)).unwrap();
        let AgentEvent::CommitHeld { findings } = next() else {
            panic!("the commit should be held")
        };
        let rows = crate::wording::commit_held_rows(&findings);
        assert_eq!(rows, vec!["conf.py:2 · AWS access key".to_string()]);
        assert!(!format!("{findings:?}").contains(&key));
        // Back: the screens send nothing more.
        assert_eq!(head(), first, "nothing committed");
        assert_eq!(
            git(p, &["diff", "--cached", "--name-only"]).unwrap(),
            "conf.py\n",
            "still staged"
        );
        // The yes.
        work_tx.send(commit(true)).unwrap();
        let AgentEvent::Committed { summary, error } = next() else {
            panic!("the yes commits")
        };
        assert_eq!(error, None);
        assert!(summary.unwrap().ends_with("Add the config"));
        assert_ne!(head(), first);
        // A clean diff commits with no warning.
        std::fs::write(p.join("conf.py"), "region = 'us'\n").unwrap();
        let before = head();
        work_tx.send(commit(false)).unwrap();
        let AgentEvent::Committed { summary, error } = next() else {
            panic!("a clean commit is not held")
        };
        assert_eq!(error, None, "{summary:?}");
        assert_ne!(head(), before);
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// `/effort` before there is a key: the worker says it back, and the
    /// agent a key later builds runs on it, as the screens' confirmation
    /// said (0.77.0).
    #[test]
    fn effort_chosen_without_an_agent_reaches_the_agent_built_later() {
        use ryter_core::llm::effort::Scope;
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: None,
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        let effort = || loop {
            let ev = events.recv_timeout(Duration::from_secs(10)).unwrap();
            if let AgentEvent::Effort { next, session } = ev {
                return (next, session);
            }
        };
        work_tx
            .send(Work::SetEffort {
                scope: Scope::Session,
                choice: Some("high".into()),
            })
            .unwrap();
        assert_eq!(effort(), (None, Some("high".into())));
        work_tx
            .send(Work::Reconnect {
                name: "openrouter".into(),
                model: "m".into(),
                key: "k".into(),
            })
            .unwrap();
        // The new agent says what it took over: the session's choice.
        assert_eq!(effort(), (None, Some("high".into())));
        // Its own answer to the next choice keeps the session's.
        work_tx
            .send(Work::SetEffort {
                scope: Scope::Next,
                choice: Some("low".into()),
            })
            .unwrap();
        assert_eq!(effort(), (Some("low".into()), Some("high".into())));
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// A resume opens only this project's sessions: another project's,
    /// named by its id, is refused, and the open session stays (#247's
    /// sibling, as fork and export).
    #[test]
    fn a_resume_opens_only_this_projects_sessions() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let elsewhere = tempfile::TempDir::new().unwrap();
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let ours =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let ours = ours.meta.id.to_string();
        let theirs = Session::create(
            home.path(),
            elsewhere.path(),
            "openrouter".into(),
            "m".into(),
        )
        .unwrap();
        let theirs = theirs.meta.id.to_string();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: Some("k".into()),
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        let next = |want: fn(&AgentEvent) -> bool| loop {
            let ev = events.recv_timeout(Duration::from_secs(10)).unwrap();
            if want(&ev) {
                return ev;
            }
        };
        work_tx.send(Work::Resume(theirs)).unwrap();
        let AgentEvent::Error { message, .. } = next(|e| matches!(e, AgentEvent::Error { .. }))
        else {
            unreachable!()
        };
        assert!(
            message.contains("belongs to another directory"),
            "{message}"
        );
        work_tx.send(Work::Resume(ours.clone())).unwrap();
        let AgentEvent::Session { id, .. } = next(|e| matches!(e, AgentEvent::Session { .. }))
        else {
            unreachable!()
        };
        assert_eq!(id, ours);
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
    }

    /// A note about a connection that didn't answer stands until that
    /// connection answers again: a batch that did not include it leaves it,
    /// and the note is cleared only when nothing stands and nothing is in
    /// flight.
    /// Marks on the open session go through its own copy (a later save
    /// keeps them, and the screens hear the new name); another session's
    /// are written on disk.
    #[test]
    fn marks_reach_the_open_session_and_any_other() {
        let home = tempfile::TempDir::new().unwrap();
        let cwd = tempfile::TempDir::new().unwrap();
        let cfg = Config::default();
        let conn = cfg.connections["openrouter"].clone();
        let other =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let session =
            Session::create(home.path(), cwd.path(), "openrouter".into(), "m".into()).unwrap();
        let open_dir = session.dir.clone();
        let (work_tx, work_rx) = mpsc::channel();
        let (ev_tx, events) = mpsc::channel();
        let (user_io, _asks) = UserIo::pair();
        let worker = std::thread::spawn({
            let home = home.path().to_path_buf();
            let cwd = cwd.path().to_path_buf();
            move || {
                run(WorkerInit {
                    cfg,
                    conn,
                    key: None,
                    session,
                    cwd,
                    home,
                    trusted: false,
                    conn_name: "openrouter".into(),
                    model: "m".into(),
                    always_approve: false,
                    yolo: false,
                    profile: SandboxProfile::Off,
                    work_rx,
                    ev_tx,
                    cancel: Cancel::new(),
                    steer: Default::default(),
                    live_status: Default::default(),
                    live_spend: Default::default(),
                    live_transcript: Default::default(),
                    user_io,
                })
            }
        });
        work_tx
            .send(Work::MarkSession {
                dir: open_dir.clone(),
                title: Some("mine".into()),
                pinned: Some(true),
                archived: None,
            })
            .unwrap();
        work_tx
            .send(Work::MarkSession {
                dir: other.dir.clone(),
                title: None,
                pinned: None,
                archived: Some(true),
            })
            .unwrap();
        // The open session saves its index again: the marks stay.
        work_tx.send(Work::Rename("mine again".into())).unwrap();
        work_tx.send(Work::Shutdown).unwrap();
        worker.join().unwrap();
        let renamed = events
            .try_iter()
            .any(|e| matches!(e, AgentEvent::Session { title, .. } if title == "mine"));
        assert!(renamed, "the screens hear the open session's new name");
        let open = Session::open(&open_dir).unwrap().meta;
        assert_eq!(open.title, "mine again");
        assert!(open.pinned && open.renamed && !open.archived);
        let other = Session::open(&other.dir).unwrap().meta;
        assert!(other.archived && !other.pinned);
    }

    #[test]
    fn a_failure_note_outlives_another_connections_batch() {
        let mut standing = BTreeMap::new();
        standing.insert(
            "beta".to_string(),
            "beta didn't answer · try again".to_string(),
        );
        // Alpha's list came while beta's earlier failure stands.
        assert_eq!(
            note_after(&standing, false),
            Some(Some("beta didn't answer · try again".into()))
        );
        assert_eq!(
            note_after(&standing, true),
            Some(Some("beta didn't answer · try again".into()))
        );
        // Beta answered: nothing stands. Cleared only once nothing is in
        // flight; the "refreshing" note holds meanwhile.
        standing.remove("beta");
        assert_eq!(note_after(&standing, true), None);
        assert_eq!(note_after(&standing, false), Some(None));
    }
}
