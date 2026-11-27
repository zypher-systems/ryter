//! Live terminal loop: startup wiring, 30 fps coalesced redraw (`R-PERF-06`),
//! input routing, and the agent worker thread.

mod actions;
#[cfg(test)]
pub(crate) use actions::fill_view_from_session;
#[cfg(test)]
pub(crate) use actions::load_project_spend;
pub(crate) mod events;
pub(crate) mod keys;
mod worker;

use std::io::{self, Write, stdout};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::ExecutableCommand;
use crossterm::cursor::{Hide, SetCursorStyle, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, MouseButton, MouseEvent, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ryter_core::config::{self, resolve_secret};
use ryter_core::ids::ConnectionId;
use ryter_core::sandbox::{self, SandboxProfile};
use ryter_core::session::Session;
use ryter_core::{AgentEvent, Cancel, HookSet, InboundHost, StatusSnapshot, UserIo, UserRequest};

use crate::action::Action;
use crate::activity::Mode as ActivityMode;
use crate::draw::{Hit, draw};
use crate::panel::modal::{AskModal, PermissionModal, TrustModal};
use crate::panel::{self, Notice};
use crate::theme::{ColorMode, Theme};
use crate::view::{ConnRow, View, resolve_username};
use actions::Ctx;
use worker::{Work, WorkerInit};

pub use actions::display_home_path;

/// Redraw budget: 30 fps.
const FRAME: Duration = Duration::from_millis(33);

/// Launch flags from the CLI.
pub struct TuiOpts {
    /// Treat Ask as Allow.
    pub always_approve: bool,
    /// A yes to every question (`--yolo`).
    pub yolo: bool,
    /// `--rounds`: the rounds one message may use, for this run.
    pub rounds: Option<u32>,
    /// Connection override.
    pub connection: Option<String>,
    /// Model override.
    pub model: Option<String>,
    /// Landlock profile override (`off`/`workspace`/`read-only`).
    pub sandbox: Option<String>,
    /// Resume this session id (`latest` = most recent for cwd). `None` creates a new session.
    pub session: Option<String>,
    /// The mode to open in (`--mode`), whatever `[ui] start_mode` and the
    /// session say, and whether that is auto (#129).
    pub hat: Option<(ryter_core::Role, bool)>,
}

#[derive(Default)]
struct InboundState {
    cancelled: bool,
    running: bool,
}

/// A queued MCP turn owns cancellation independently of the UI's current turn.
#[derive(Default)]
pub(super) struct InboundTurn(Mutex<InboundState>);

impl InboundTurn {
    fn start(&self, cancel: &Cancel) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.cancelled {
            return false;
        }
        cancel.reset();
        state.running = true;
        true
    }
    fn finish(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    }
    fn cancel(&self, cancel: &Cancel) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        if state.running {
            cancel.cancel();
        }
    }
    fn cancelled(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).cancelled
    }
}

struct TuiAttach {
    prompting: Mutex<()>,
    inbound: Mutex<Arc<InboundTurn>>,
    work: mpsc::Sender<Work>,
    cancel: Arc<Cancel>,
    status: Arc<Mutex<StatusSnapshot>>,
    spend: Arc<Mutex<String>>,
    transcript: Arc<Mutex<String>>,
}

impl InboundHost for TuiAttach {
    fn prepare_prompt(&self) {
        *self.inbound.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(InboundTurn::default());
    }

    fn prompt(&self, text: &str) -> ryter_core::Result<String> {
        let _turn = self.prompting.try_lock().map_err(|_| {
            ryter_core::Error::Config("busy; an MCP prompt is already running".into())
        })?;
        let inbound = self
            .inbound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (tx, rx) = mpsc::channel();
        self.work
            .send(Work::Turn {
                text: text.to_string(),
                reply: Some(tx),
                inbound: Some(inbound.clone()),
            })
            .map_err(|e| ryter_core::Error::Io(e.to_string()))?;
        loop {
            if inbound.cancelled() {
                return Err(ryter_core::Error::Cancelled);
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(text) => return Ok(text),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) if inbound.cancelled() => return Err(ryter_core::Error::Cancelled),
                Err(e) => return Err(ryter_core::Error::Io(e.to_string())),
            }
        }
    }

    fn status(&self) -> StatusSnapshot {
        self.status.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn spend(&self) -> String {
        self.spend.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn transcript(&self) -> String {
        self.transcript
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }

    fn cancel(&self) {
        self.cancel_prompt();
        self.cancel.cancel();
    }

    fn cancel_prompt(&self) {
        self.inbound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel(&self.cancel);
    }
}

fn io_err(e: impl std::fmt::Display) -> ryter_core::Error {
    ryter_core::Error::Io(e.to_string())
}

/// A first run with no key on any connection opens `/provider` by itself,
/// so the first thing seen is where the key goes, not a session that
/// cannot answer. Returns whether it did.
pub(crate) fn open_first_run(view: &mut View, any_key: bool) -> bool {
    if any_key {
        return false;
    }
    view.warn(
        "no API key on any connection — pick one below and press k to add it, or export \
         ANTHROPIC_API_KEY, OPENAI_API_KEY, OPENROUTER_API_KEY or XAI_API_KEY and start again",
    );
    view.panels
        .push(Box::new(panel::providers::Providers::new(view)));
    true
}

/// Run the fullscreen TUI. Restores the terminal on exit.
pub fn run(opts: TuiOpts) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(io_err)?;
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted)?;
    let home = config::home_dir();
    let last = config::load_last_route(&home);
    let (mut conn_name, mut model) = config::resolve_route(
        &cfg,
        last.as_ref(),
        opts.connection.as_deref(),
        opts.model.as_deref(),
        |c| config::has_secret(&cfg, c),
    );
    let mut conn = cfg
        .connections
        .get(&conn_name)
        .ok_or_else(|| ryter_core::Error::Config(format!("unknown connection {conn_name}")))?
        .clone();
    let profile: SandboxProfile = if let Some(s) = opts.sandbox.as_deref() {
        s.parse()?
    } else {
        cfg.sandbox.profile()?
    };
    if profile != SandboxProfile::Off {
        let probe = sandbox::probe();
        if probe != "available" {
            return Err(ryter_core::Error::Config(format!(
                "sandbox {profile} requested but Landlock is unavailable ({probe})"
            )));
        }
    }

    // Read before a session is made: the new one would be the latest.
    let last_hat = Session::latest_hat(&home, &cwd);
    let last_auto = Session::latest_auto(&home, &cwd);
    let (mut session, resumed) = match opts.session.as_deref() {
        Some("latest") | Some("") => match Session::latest(&home, &cwd)? {
            Some(s) => (s, true),
            None => (
                Session::create(&home, &cwd, conn_name.clone(), model.clone())?,
                false,
            ),
        },
        Some(id) => (Session::find(&home, Some(&cwd), id)?, true),
        None => (
            Session::create(&home, &cwd, conn_name.clone(), model.clone())?,
            false,
        ),
    };
    // A session saved before a connection was renamed resumes on its new name.
    let saved_conn = ryter_core::canonical_connection(&session.meta.connection).to_string();
    if resumed && cfg.connections.contains_key(&saved_conn) {
        conn_name = saved_conn;
        model = session.meta.model.clone();
        if let Some(c) = cfg.connections.get(&conn_name) {
            conn = c.clone();
        }
    }
    // A new session opens in the hat the setting names; a resumed one in
    // the hat it was left in. `--hat` overrides either, for this run.
    let start = match (opts.hat, resumed) {
        (Some(choice), _) => Some(choice),
        (None, false) => Some((
            ryter_core::role::start_hat(&cfg.ui.start_hat, last_hat),
            ryter_core::role::start_auto(&cfg.ui.start_hat, last_auto),
        )),
        (None, true) => None,
    };
    if let Some((hat, auto)) = start {
        session.set_mode(hat)?;
        session.set_auto(auto)?;
    }
    let key = resolve_secret(&cfg, &ConnectionId::new(&conn_name)).ok();

    // -- view -----------------------------------------------------------------
    let mut view = View::new(conn_name.clone(), model.clone(), display_home_path(&cwd));
    view.bench_sandbox = ryter_bench::default_sandbox();
    populate_view(
        &mut view,
        &cfg,
        &home,
        &cwd,
        trusted,
        &session,
        key.is_some(),
        &opts,
    );
    // The window the last session's list gave the model, until this one's
    // list lands. The price is not taken from the route: the header is
    // priced from the book the agent is built with (`populate_view`).
    if let Some(last) = &last {
        if last.model == model {
            if let Some(w) = last.context_length {
                view.ctx_window = Some(w);
            }
        }
    }
    if resumed {
        actions::fill_view_from_session(&mut view, &session);
    }
    if let Some((hat, _)) = start {
        view.set_mode(hat);
        view.agent_hat = hat;
    }
    view.auto = session.meta.auto;
    for w in cfg.warnings.clone() {
        view.warn(w);
    }
    let any_key = cfg.connections.keys().any(|c| config::has_secret(&cfg, c));
    if key.is_none() && any_key {
        view.warn(format!(
            "no API key for {conn_name} — /provider set-key, or export XAI_API_KEY / OPENROUTER_API_KEY"
        ));
    }
    actions::load_project_spend(&mut view, &home, &cwd);
    view.refresh_uncommitted();
    open_first_run(&mut view, any_key);
    // Asked first, over the provider list: a folder is trusted before
    // anything else is read from it.
    if config::asks_for_trust(&cwd, cfg.features.claude) && !trusted {
        view.panels.push(Box::new(TrustModal));
    }

    // -- theme ----------------------------------------------------------------
    let color_mode = ColorMode::detect(&cfg.ui.colors, |k| std::env::var(k).ok());
    let theme = match Theme::load_named(&home, &cfg.ui.theme) {
        Ok(t) => {
            view.theme_name = cfg.ui.theme.clone();
            t.degrade(color_mode)
        }
        Err(e) => {
            view.warn(format!("{e} — using dark"));
            Theme::truecolor_dark().degrade(color_mode)
        }
    };

    // -- channels & worker ------------------------------------------------------
    let (user_io, prompt_rx) = UserIo::pair();
    let (ev_tx, ev_rx) = mpsc::channel::<AgentEvent>();
    let (work_tx, work_rx) = mpsc::channel::<Work>();
    let (notice_tx, notice_rx) = mpsc::channel::<Notice>();
    let cancel = Cancel::new();
    let steer = ryter_core::steer::Steer::default();
    let live_status = Arc::new(Mutex::new(StatusSnapshot {
        model: model.clone(),
        connection: conn_name.clone(),
        session: session.meta.id.to_string(),
        last_error: String::new(),
    }));
    let live_spend = Arc::new(Mutex::new(String::new()));
    let live_transcript = Arc::new(Mutex::new(String::new()));

    // A newer release: checked at most once a day on a thread of its own,
    // never the worker's, which may be sandboxed.
    {
        let tx = ev_tx.clone();
        let home = home.clone();
        let mode = cfg.update.mode;
        std::thread::spawn(move || {
            if let Some(message) = ryter_core::update::on_launch(&home, mode) {
                let _ = tx.send(AgentEvent::Notice { message });
            }
        });
    }

    // The price catalog: pulled at most once a day, on its own thread; the
    // worker prices with it once it is in.
    {
        let work = work_tx.clone();
        let home = home.clone();
        let enabled = cfg.spend.catalog;
        std::thread::spawn(move || {
            if ryter_core::prices::on_launch(&home, enabled).is_some() {
                let _ = work.send(Work::ReloadPrices);
            }
        });
    }

    let start_mode = start_tools_mode(&opts, &cfg);
    // `--rounds` is for this run: the worker gets it, the loaded config
    // that `/settings` and `/theme` save does not.
    let init = WorkerInit {
        cfg: worker_config(&cfg, opts.rounds),
        conn,
        key,
        session,
        cwd: cwd.clone(),
        home: home.clone(),
        trusted,
        conn_name: conn_name.clone(),
        model: model.clone(),
        always_approve: start_mode != ryter_core::ToolsMode::Ask,
        yolo: start_mode == ryter_core::ToolsMode::Yolo,
        profile,
        work_rx,
        ev_tx,
        cancel: cancel.clone(),
        steer: steer.clone(),
        live_status: live_status.clone(),
        live_spend: live_spend.clone(),
        live_transcript: live_transcript.clone(),
        user_io,
    };
    let _ = work_tx.send(Work::ListModels);
    std::thread::spawn(move || worker::run(init));

    let attach_host: Arc<dyn InboundHost> = Arc::new(TuiAttach {
        prompting: Mutex::new(()),
        inbound: Mutex::new(Arc::new(InboundTurn::default())),
        work: work_tx.clone(),
        cancel: cancel.clone(),
        status: live_status,
        spend: live_spend,
        transcript: live_transcript,
    });
    let sock_path = start_inbound(&mut view, &cfg, &home, attach_host.clone());

    // -- terminal -------------------------------------------------------------
    let mouse = cfg.ui.mouse;
    let mut cx = Ctx {
        work_tx: work_tx.clone(),
        notice_tx,
        cancel,
        steer,
        bench: None,
        bench_thread: None,
        home: home.clone(),
        workspace: cwd,
        trusted,
        sandbox: profile,
        cfg,
        mcp_host: attach_host,
        perm_reply: None,
        ask_reply: None,
        plan_reply: None,
        mouse_grabbed: mouse,
        theme,
        theme_before_preview: None,
        color_mode,
        last_doctor: None,
        want_redraw: false,
        want_quit: false,
        quit_after_turn: false,
        stop_reply: None,
        want_edit: None,
        bells: 0,
        frame: None,
        clip: None,
    };
    // The trust prompt opened before the loop: its bell, if one is wanted.
    if view.panels.has_modal() {
        cx.bells += bells_for(view.ui.bell);
    }
    enter_terminal(mouse)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout())).map_err(io_err)?;
    let result = loop_ui(
        &mut terminal,
        &mut view,
        &mut cx,
        &ev_rx,
        &notice_rx,
        &prompt_rx,
        mouse,
    );
    // The user may have released it mid-session (`Ctrl+G`).
    leave_terminal(cx.mouse_grabbed);
    if let Some(p) = sock_path {
        let _ = std::fs::remove_file(p);
    }
    let _ = config::save_route(
        &home,
        &config::LastRoute {
            connection: view.connection.clone(),
            model: view.model.clone(),
            context_length: view.ctx_window,
            input_per_million: view.price_in,
            output_per_million: view.price_out,
        },
    );
    let _ = work_tx.send(Work::Shutdown);
    result
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn populate_view(
    view: &mut View,
    cfg: &ryter_core::Config,
    home: &Path,
    cwd: &Path,
    trusted: bool,
    session: &Session,
    has_key: bool,
    opts: &TuiOpts,
) {
    view.ui = cfg.ui.clone();
    // The terminal is asked once, here, whether it has the round caps;
    // the file's `auto` stays `auto`, so a save keeps it, and the drawing
    // never asks the environment, so a frame is the same anywhere.
    view.caps_terminal = crate::glyphs::caps_terminal(|k| std::env::var(k).ok());
    // `[ui] panel`: the instruments beside the conversation. ^b and F2
    // show and hide them.
    view.panel_visible = cfg.ui.panel;
    view.activity = crate::activity::Activity::new(ActivityMode::parse(&cfg.ui.reasoning));
    view.username = resolve_username(
        &cfg.ui.username,
        ryter_core::git::git(cwd, &["config", "user.name"]).ok(),
        std::env::var("USER").ok(),
    );
    view.tz_offset = ryter_core::clock::local_offset();
    view.git_branch = ryter_core::git::branch(cwd).ok();
    view.perm_mode = start_tools_mode(opts, cfg).as_str().into();
    view.permissions = cfg.permissions.clone();
    view.catalog =
        ryter_core::skill::load_catalog_with(home, Some(cwd), trusted, cfg.features.claude);
    view.hooks = cfg.hooks.clone();
    view.theme_names = Theme::list(home);
    view.has_key = has_key;
    view.hats = cfg.hats.clone();
    view.rounds = opts.rounds.unwrap_or(cfg.limits.rounds);
    view.rounds_from_flag = opts.rounds.is_some();
    view.model_reasoning = cfg.model_reasoning.clone();
    view.sandbox_profile = cfg.sandbox.profile.clone();
    view.update_mode = cfg.update.mode;
    view.web = cfg.features.web;
    view.claude = cfg.features.claude;
    view.search = crate::view::SearchRow {
        provider: cfg.search.provider.clone(),
        url: cfg.search.url.clone(),
        has_key: config::has_search_key(&cfg.search),
    };
    view.mcp_inbound = cfg.mcp.inbound;
    view.mcp_bind = cfg.mcp.bind.clone();
    view.mcp_servers = cfg.mcp_servers.clone();
    view.mcp_tokens = config::list_mcp_tokens(home).into_iter().collect();
    view.session_id = session.meta.id.to_string();
    view.session_title = session.meta.title.clone();
    // How many earlier sessions this project has, for the opening screen:
    // the one just created is not one to go back to. The count is read
    // from the home and the project, so both are set here, first.
    view.ryter_home = Some(home.to_path_buf());
    view.workspace = Some(cwd.to_path_buf());
    view.refresh_sessions_count();
    view.ctx_tokens = Some(0);
    view.ctx_pct = Some(0);
    view.ctx_window = Some(ryter_core::window_for(&view.model));
    // The book the agent is built with: this connection's last list over
    // the shipped and pulled tables. The header shows what the turns are
    // charged at from the first frame, not the tables' price alone.
    let book = worker::book_for(cfg, home, &view.connection);
    view.price_label = book.format_model_rates(&view.model);
    if let Some(r) = book.rates(&view.model) {
        view.price_in = Some(r.input_per_million);
        view.price_out = Some(r.output_per_million);
    }
    view.connections = cfg
        .connections
        .iter()
        .map(|(n, c)| ConnRow {
            name: n.clone(),
            kind: c.kind.clone(),
            model: c.default_model.clone().unwrap_or_default(),
            has_key: config::has_secret(cfg, n),
            openrouter: c.is_openrouter(),
            routing: c.routing.clone(),
        })
        .collect();
    let _ = HookSet::from_config(&cfg.hooks);
}

/// Start inbound MCP listeners (unix socket, optional TCP) if enabled.
fn start_inbound(
    view: &mut View,
    cfg: &ryter_core::Config,
    home: &Path,
    host: Arc<dyn InboundHost>,
) -> Option<PathBuf> {
    if !cfg.mcp.inbound {
        return None;
    }
    let mut sock_path = None;
    #[cfg(unix)]
    {
        let path = cfg
            .mcp
            .socket
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| ryter_core::default_socket_path(home));
        match ryter_core::bind_unix(&path) {
            Ok(listener) => {
                view.mcp_listen = Some(path.display().to_string());
                sock_path = Some(path);
                let host = host.clone();
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        let Ok(stream) = stream else {
                            continue;
                        };
                        let host = host.clone();
                        std::thread::spawn(move || {
                            let Ok(clone) = stream.try_clone() else {
                                return;
                            };
                            let _ = ryter_core::serve_session(clone, stream, host.as_ref(), &[]);
                        });
                    }
                });
            }
            Err(e) => view.warn(format!("inbound MCP socket: {e}")),
        }
    }
    #[cfg(not(unix))]
    let _ = home;
    if let Some(bind) = cfg.mcp.bind.as_deref() {
        if let Ok(addr) = bind.parse::<std::net::SocketAddr>() {
            let tokens: Vec<String> = view.mcp_tokens.iter().map(|(_, t)| t.clone()).collect();
            if !tokens.is_empty() && ryter_core::check_tcp(addr, &tokens[0], false).is_ok() {
                view.mcp_tcp_listen = Some(bind.to_string());
                std::thread::spawn(move || {
                    let _ = ryter_core::serve_tcp(addr, host, tokens);
                });
            }
        }
    }
    sock_path
}

fn enter_terminal(mouse: bool) -> ryter_core::Result<()> {
    enable_raw_mode().map_err(io_err)?;
    let mut out = stdout();
    out.execute(EnterAlternateScreen)
        .and_then(|s| s.execute(Hide))
        .and_then(|s| s.execute(SetCursorStyle::SteadyBlock))
        .and_then(|s| s.execute(EnableBracketedPaste))
        .map_err(io_err)?;
    if mouse {
        let _ = out.execute(EnableMouseCapture);
    }
    // Best effort: lets Shift+Enter / Alt+Enter reach us on kitty-protocol terminals.
    let _ = out.execute(PushKeyboardEnhancementFlags(
        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
    ));
    Ok(())
}

fn leave_terminal(mouse: bool) {
    let mut out = stdout();
    let _ = out.execute(PopKeyboardEnhancementFlags);
    if mouse {
        let _ = out.execute(DisableMouseCapture);
    }
    let _ = out.execute(DisableBracketedPaste);
    let _ = out.execute(SetCursorStyle::DefaultUserShape);
    let _ = out.execute(Show);
    let _ = disable_raw_mode();
    let _ = out.execute(LeaveAlternateScreen);
    let _ = out.flush();
}

fn loop_ui(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    view: &mut View,
    cx: &mut Ctx,
    ev_rx: &mpsc::Receiver<AgentEvent>,
    notice_rx: &mpsc::Receiver<Notice>,
    prompt_rx: &mpsc::Receiver<UserRequest>,
    mouse: bool,
) -> ryter_core::Result<()> {
    let epoch = Instant::now();
    let mut last_draw = epoch.checked_sub(FRAME).unwrap_or(epoch);
    let mut motion = crate::motion::Motion::default();
    let mut hit = Hit::default();
    let mut dirty = true;
    let mut paint_now = false;
    loop {
        // Drain what arrived since the last frame (`R-EVT-05`), pausing to
        // paint after a tool's result or a run of events, so a batch of
        // tool calls lands as rows arriving, not one flash.
        let (applied, paused) = drain_events(view, ev_rx);
        actions::reprice(view, &cx.cfg, &cx.home);
        if applied > 0 {
            dirty = true;
        }
        if paused {
            paint_now = true;
        }
        while let Ok(n) = notice_rx.try_recv() {
            if let Notice::ModelChecked {
                seat,
                model,
                result: Err(why),
                ..
            } = &n
            {
                // Fail at choose time: the chat says so before a turn spends
                // on a model the account can't use.
                view.error(format!("{seat} · {model} · can't use: {why}"));
            }
            if let Notice::BenchDone(report) = &n {
                // The run's headline reaches the chat whether or not the
                // panel is still open.
                view.bench_running = false;
                cx.bench = None;
                cx.bench_thread = None;
                view.system(format!(
                    "benchmark done · {} · the table is in {}",
                    report.headline(),
                    report.directory.join("RESULTS.md").display()
                ));
            }
            panel::on_notice(view, &n);
            dirty = true;
        }
        if drain_user_prompts(view, cx, prompt_rx, ev_rx) {
            dirty = true;
        }
        // What was typed to steer a turn that ended before its next round
        // is the next message (#131).
        if !view.busy {
            let left = cx.steer.take();
            if !left.is_empty() {
                let text = left.join("\n\n");
                let shown = if view.steering.is_empty() {
                    text.clone()
                } else {
                    view.steering.drain(..).collect::<Vec<_>>().join("\n\n")
                };
                let a = view.submit_user(shown, text);
                actions::perform(view, cx, a);
                dirty = true;
            }
            view.steering.clear();
        }
        if !view.busy {
            if let Some(q) = view.queued_prompt.take() {
                let a = view.submit_user(q.clone(), q);
                actions::perform(view, cx, a);
                dirty = true;
            }
        }
        if cx.quit_after_turn && !view.busy {
            cx.want_quit = true;
        }
        // A quit that asked for the product to be stopped leaves once it
        // is; if it could not be stopped, the user is told and stays.
        if let Some(rx) = &cx.stop_reply {
            match rx.try_recv() {
                Ok(Ok(_)) => cx.want_quit = true,
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                    cx.stop_reply = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if cx.want_quit {
            if may_quit(view, cx) {
                return Ok(());
            }
            dirty = true;
        }
        if let Some(path) = cx.want_edit.take() {
            edit_with_editor(terminal, view, mouse, &path);
            dirty = true;
        }
        if cx.want_redraw {
            cx.want_redraw = false;
            terminal.clear().map_err(io_err)?;
            dirty = true;
        }

        let now = Instant::now();
        let animating = view.busy
            || motion.active()
            || view.quit_armed_until.is_some()
            || view.flash.is_some()
            || view.selection.as_ref().is_some_and(|s| s.pull != 0);
        let since = now.duration_since(last_draw);
        // Draw when something changed or a spinner is running, but never more
        // than once per FRAME; idle screens still repaint every 500 ms for the clock.
        let due = if paint_now {
            true
        } else if animating {
            since >= FRAME
        } else {
            dirty || since >= Duration::from_millis(500)
        };
        if cx.bells > 0 {
            let n = std::mem::take(&mut cx.bells);
            let _ = ring(terminal.backend_mut(), n);
        }
        if let Some(text) = cx.clip.take() {
            let _ = crate::clipboard::copy(terminal.backend_mut(), &text);
        }
        if due {
            paint_now = false;
            view.tick(now.duration_since(epoch).as_millis() as u64);
            let theme = cx.theme;
            let mut painted = Hit::default();
            let now_ms = now.duration_since(epoch).as_millis() as u64;
            let drawn = terminal
                .draw(|f| {
                    painted = draw(f, view, theme);
                    motion.render(f, &painted, view, theme, now_ms);
                })
                .map_err(io_err)?;
            // A selection reads its text from what was on the screen.
            if cx.mouse_grabbed {
                match &mut cx.frame {
                    Some(kept) => kept.clone_from(drawn.buffer),
                    None => cx.frame = Some(drawn.buffer.clone()),
                }
            }
            hit = painted;
            last_draw = Instant::now();
            dirty = false;
        }

        // Sleep until the next frame is due or input arrives.
        let until_frame = FRAME.saturating_sub(Instant::now().duration_since(last_draw));
        let wait = if animating || dirty {
            until_frame.max(Duration::from_millis(1))
        } else {
            Duration::from_millis(250)
        };
        if !event::poll(wait).map_err(io_err)? {
            continue;
        }
        // The clock moves on with each frame drawn; after a pause none was,
        // and a key is timed against its cards and the last one typed.
        view.tick(Instant::now().duration_since(epoch).as_millis() as u64);
        // Coalesce all pending terminal events before the next draw.
        loop {
            let ev = event::read().map_err(io_err)?;
            dirty = true;
            let action = match ev {
                Event::Key(key)
                    if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat =>
                {
                    keys::handle(view, key)
                }
                Event::Key(_) => Action::None,
                Event::Paste(text) => {
                    on_paste(view, &text);
                    Action::None
                }
                Event::Mouse(m) => on_mouse(view, m, &hit),
                Event::Resize(_, _) => {
                    // The text is laid out again: the rows it named are gone.
                    view.selection = None;
                    Action::None
                }
                Event::FocusGained | Event::FocusLost => Action::None,
            };
            actions::perform(view, cx, action);
            if cx.want_quit && may_quit(view, cx) {
                return Ok(());
            }
            if !event::poll(Duration::ZERO).map_err(io_err)? {
                break;
            }
        }
    }
}

/// Whether a wanted quit may happen now. A benchmark run going is stopped
/// first and waited for: its build hat is a paid process in a group of its
/// own, which a quit alone would leave running, and its copy stays trusted
/// until the run cleans up. The first ask cancels the run and says so; the
/// loop keeps drawing until the run's thread is done.
fn may_quit(view: &mut View, cx: &mut Ctx) -> bool {
    let bench_going = cx.bench_thread.as_ref().is_some_and(|h| !h.is_finished());
    if !bench_going {
        return true;
    }
    if let Some(cancel) = &cx.bench {
        if !cancel.is_cancelled() {
            cancel.cancel();
            view.system(
                "quitting once the benchmark run has stopped: its task in progress is being ended",
            );
        }
    }
    false
}

/// Apply the agent's events that have arrived, stopping after a tool's
/// result or after [`DRAIN_BATCH`] events so the screen is painted
/// between them. Returns how many were applied and whether it stopped
/// early (more may be waiting).
pub(crate) fn drain_events(view: &mut View, rx: &mpsc::Receiver<AgentEvent>) -> (usize, bool) {
    let mut n = 0;
    while let Ok(ev) = rx.try_recv() {
        let result = matches!(ev, AgentEvent::ToolResult { .. });
        events::apply(view, ev);
        n += 1;
        if result || n >= DRAIN_BATCH {
            return (n, true);
        }
    }
    (n, false)
}

/// Events applied between two paints, at most.
const DRAIN_BATCH: usize = 32;

/// Bracketed paste → composer (`R-COMP-10`). Panels that own the composer get it too.
fn on_paste(view: &mut View, text: &str) {
    // A password goes to its own field, never through the composer.
    if view.panels.paste(text) {
        return;
    }
    if view.panels.has_modal() && view.panels.wants_input(view).is_none() {
        return;
    }
    view.composer.paste(text);
    crate::palette::refresh(view);
}

/// A paste, as the loop hands it on.
#[cfg(test)]
pub(crate) fn paste_handle(view: &mut View, text: &str) {
    on_paste(view, text);
}

/// A mouse event with nothing under it but the screen: for tests of the
/// wheel on a panel.
#[cfg(test)]
pub(crate) fn mouse_handle(view: &mut View, m: MouseEvent) -> Action {
    let hit = Hit {
        chat: Rect::default(),
        chat_text: Rect::default(),
        covers: Vec::new(),
        welcome: None,
        chip: None,
        hat_row: None,
        activity: Rect::default(),
        composer: Rect::default(),
        clicks: Vec::new(),
    };
    on_mouse(view, m, &hit)
}

/// [`mouse_handle`] against a frame's real hit test (`draw::render_hit`).
#[cfg(test)]
pub(crate) fn mouse_handle_with(view: &mut View, m: MouseEvent, hit: &Hit) -> Action {
    on_mouse(view, m, hit)
}

/// Wheel scrolls the chat; clicks open info cards or, on the status row or
/// the reasoning pane's header, toggle the pane (`R-SCROLL-11`). Nothing
/// else is captured.
fn on_mouse(view: &mut View, m: MouseEvent, hit: &Hit) -> Action {
    let inside = |r: Rect| -> bool {
        m.column >= r.x && m.column < r.x + r.width && m.row >= r.y && m.row < r.y + r.height
    };
    // Wheel anywhere over the chat column (pane or its gutter) scrolls the chat;
    // over the composer it is ignored so a wheel flick never moves the transcript
    // out from under the cursor while typing. Not left of the column: the rail
    // is there between three panes, and a wheel over the hats is not a wheel
    // over the conversation.
    let over_chat = inside(hit.chat)
        || (m.row >= hit.chat.y
            && m.row < hit.chat.y + hit.chat.height
            && m.column >= hit.chat.x
            && m.column < hit.chat.x + hit.chat.width + 1);
    let over_composer = inside(hit.composer);
    // A panel that is open owns the wheel: three rows a notch, as `↑`/`↓`.
    if !view.panels.is_empty() {
        let code = match m.kind {
            MouseEventKind::ScrollUp => Some(crossterm::event::KeyCode::Up),
            MouseEventKind::ScrollDown => Some(crossterm::event::KeyCode::Down),
            _ => None,
        };
        if let Some(code) = code {
            let mut last = Action::None;
            for _ in 0..3 {
                last = crate::panel::handle_key(
                    view,
                    crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE),
                );
                if !matches!(last, Action::None) {
                    break;
                }
            }
            return last;
        }
    }
    match m.kind {
        MouseEventKind::ScrollUp => {
            if view.panels.is_empty() && over_chat && !over_composer {
                view.scroll.wheel(true, view.busy);
            }
            Action::None
        }
        MouseEventKind::ScrollDown => {
            if view.panels.is_empty() && over_chat && !over_composer {
                view.scroll.wheel(false, view.busy);
            }
            Action::None
        }
        MouseEventKind::Down(MouseButton::Left) => {
            view.selection = None;
            // What the press does if it turns out to be a click: decided
            // on the release, since a press is also how a drag begins. Done
            // on the press, a drag that began on a card or the status row
            // opened the panel and never selected.
            let click = if !view.panels.is_empty() {
                None
            } else if let Some((kind, _)) = hit.clicks.iter().find(|(_, rect)| inside(*rect)) {
                Some(crate::select::Click::Workspace(*kind))
            } else if inside(hit.activity) && hit.activity.height > 0 {
                Some(crate::select::Click::Pane)
            } else {
                None
            };
            // The press may be the start of a selection: it is one once the
            // pointer leaves this cell with the button down. It stays in
            // the pane it began in; with a panel open, that is the screen.
            // Something drawn over the conversation is a pane of its own:
            // a press on the pinned question or the palette selects what
            // is drawn there, not the conversation under it.
            let (w, h) = view.screen.get();
            let screen = Rect::new(0, 0, w, h);
            let (area, chat) = if !view.panels.is_empty() {
                (screen, None)
            } else if let Some(cover) = hit.covers.iter().find(|c| inside(**c)) {
                (*cover, None)
            } else if inside(hit.chat_text) {
                (hit.chat_text, Some(hit.chat))
            } else if inside(hit.composer) {
                // Its text, not the rule drawn above it.
                let rule = u16::from(hit.composer.height > 1);
                let text = Rect {
                    y: hit.composer.y + rule,
                    height: hit.composer.height - rule,
                    ..hit.composer
                };
                (text, None)
            } else {
                (screen, None)
            };
            if area.width > 0 && area.height > 0 {
                let mut sel = crate::select::Selection::begin(
                    area,
                    chat,
                    m.modifiers.contains(crossterm::event::KeyModifiers::ALT),
                    m.column,
                    m.row,
                    view.scroll.effective.get(),
                );
                sel.click = click;
                view.selection = Some(sel);
            }
            Action::None
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            let top = view.scroll.effective.get();
            // A panel has opened over the conversation since the press:
            // what was being selected is no longer what is on the screen.
            if !view.panels.is_empty() && view.selection.as_ref().is_some_and(|s| s.chat.is_some())
            {
                view.selection = None;
            }
            if let Some(sel) = &mut view.selection {
                match hit.covers.iter().find(|c| inside(**c)) {
                    Some(cover) if sel.chat.is_some() => sel.drag_onto(m.column, *cover, top),
                    _ => sel.drag(m.column, m.row, top),
                }
            }
            Action::None
        }
        MouseEventKind::Up(MouseButton::Left) => {
            let sel = view.selection.take();
            let over_a_panel =
                !view.panels.is_empty() && sel.as_ref().is_some_and(|s| s.chat.is_some());
            match sel {
                Some(_) if over_a_panel => Action::None,
                Some(sel) if sel.moved => Action::CopySelection(sel),
                Some(sel) => match sel.click {
                    Some(crate::select::Click::Pane) => {
                        view.activity.toggle();
                        Action::None
                    }
                    Some(crate::select::Click::Open(id)) => Action::OpenPanel(id),
                    Some(crate::select::Click::Workspace(kind)) => crate::workspace::click(kind),
                    None => Action::None,
                },
                None => Action::None,
            }
        }
        _ => Action::None,
    }
}

/// Surface one pending permission / question as a modal (`R-POP-75..`).
fn drain_user_prompts(
    view: &mut View,
    cx: &mut Ctx,
    prompt_rx: &mpsc::Receiver<UserRequest>,
    ev_rx: &mpsc::Receiver<AgentEvent>,
) -> bool {
    if view.panels.has_modal() {
        return false;
    }
    let Ok(req) = prompt_rx.try_recv() else {
        return false;
    };
    // Everything the agent said before it asked is on its way or here:
    // apply it first. The events are paced for painting ([`drain_events`]),
    // so a question could open on a screen a response behind, and its card
    // gave as the model's reason what it had said two messages earlier.
    while let Ok(ev) = ev_rx.try_recv() {
        events::apply(view, ev);
    }
    actions::reprice(view, &cx.cfg, &cx.home);
    let ask = ask_for(&req);
    // What the question is about, for the sidebar's row under the verb:
    // a card's own words for what it asks.
    let mut about = match &req {
        UserRequest::Permission { .. } => String::new(),
        UserRequest::Plan { title, .. } => title.clone(),
        // The first line: the rest is what the commands reach, for the card.
        UserRequest::Run { note, .. } => note
            .as_deref()
            .and_then(|n| n.lines().next())
            .unwrap_or_default()
            .to_string(),
        UserRequest::Question {
            title, question, ..
        } => title.clone().unwrap_or_else(|| question.clone()),
        UserRequest::Password { prompt, .. } => prompt.clone(),
    };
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
        } => {
            cx.perm_reply = Some(reply);
            let why = view.last_words();
            let opened = view.now_ms;
            let card = PermissionModal::new(tool, summary)
                .with_preview(preview)
                .with_answers(strict, scope)
                .showing_whole(whole)
                .asking(asks)
                .reaching(reads_only, no_undo)
                .with_context(why, opened);
            about = card.what();
            view.panels.push(Box::new(card));
        }
        UserRequest::Plan { title, plan, reply } => {
            cx.plan_reply = Some(reply);
            let opened = view.now_ms;
            view.panels
                .push(Box::new(crate::panel::plan::PlanModal::new(
                    title, plan, opened,
                )));
        }
        UserRequest::Run { rows, note, reply } => {
            cx.plan_reply = Some(reply);
            let opened = view.now_ms;
            view.panels
                .push(Box::new(crate::panel::plan::PlanModal::run(
                    rows, note, opened,
                )));
        }
        UserRequest::Question {
            title,
            question,
            options,
            reply,
        } => {
            cx.ask_reply = Some(reply);
            view.panels
                .push(Box::new(AskModal::new(question, options).titled(title)));
        }
        UserRequest::Password {
            prompt,
            again,
            reply,
        } => {
            let opened = view.now_ms;
            view.panels
                .push(Box::new(crate::panel::modal::PasswordModal::new(
                    prompt, again, reply, opened,
                )));
        }
    }
    panel::sync_composer(view);
    if view.activity.busy() {
        view.activity.note_ask_about(ask, &about);
    }
    cx.bells += bells_for(view.ui.bell);
    true
}

/// What a question asks, in a word or two, for the status row under the
/// model: `waiting for you · allow?`.
pub fn ask_for(req: &UserRequest) -> &'static str {
    match req {
        UserRequest::Permission { tool, .. } if tool == "audit" => "audit?",
        UserRequest::Permission { .. } => "allow?",
        UserRequest::Plan { .. } => "plan?",
        UserRequest::Run { .. } => "run?",
        UserRequest::Question { .. } => "question",
        UserRequest::Password { .. } => "password",
    }
}

/// Bells a question opening earns: one when `[ui] bell` is on.
pub fn bells_for(bell_on: bool) -> u32 {
    u32::from(bell_on)
}

/// Ring `n` bells through the terminal: `BEL` itself, written to what is
/// drawn to, so it reaches the terminal and not a log.
pub fn ring(out: &mut impl std::io::Write, n: u32) -> std::io::Result<()> {
    if n == 0 {
        return Ok(());
    }
    for _ in 0..n {
        out.write_all(b"\x07")?;
    }
    out.flush()
}

/// Release the terminal, run `$EDITOR <path>`, and take it back.
fn edit_with_editor(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    view: &mut View,
    mouse: bool,
    path: &Path,
) {
    // An empty `VISUAL` is not an editor: it used to win over `EDITOR`,
    // and the file itself was run as the command.
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let editor = set("VISUAL")
        .or_else(|| set("EDITOR"))
        .unwrap_or_else(|| "vi".into());
    leave_terminal(mouse);
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("ryter")
        .arg(path)
        .status();
    let _ = enter_terminal(mouse);
    let _ = terminal.clear();
    match status {
        Ok(s) if s.success() => view.system(format!("edited {}", path.display())),
        Ok(s) => view.warn(format!("{editor} exited with {s}")),
        Err(e) => view.error(format!("{editor}: {e}")),
    }
}

/// The config the worker runs with: the loaded one, with `--rounds` on
/// top for this run. The loaded config is what a later save writes, so
/// the flag never lands in `settings.toml`.
fn worker_config(
    cfg: &ryter_core::config::Config,
    rounds: Option<u32>,
) -> ryter_core::config::Config {
    let mut c = cfg.clone();
    if let Some(r) = rounds {
        c.limits.rounds = r;
    }
    c
}

/// The tools mode a session starts in: the flags win; otherwise the mode
/// `/settings` saved.
fn start_tools_mode(opts: &TuiOpts, cfg: &ryter_core::config::Config) -> ryter_core::ToolsMode {
    if opts.yolo {
        ryter_core::ToolsMode::Yolo
    } else if opts.always_approve {
        ryter_core::ToolsMode::Always
    } else {
        ryter_core::ToolsMode::parse(&cfg.tools_mode).unwrap_or(ryter_core::ToolsMode::Ask)
    }
}

#[cfg(test)]
mod rounds_flag_tests {
    use super::*;

    /// `--rounds` reaches the worker and never the config a save writes.
    #[test]
    fn the_rounds_flag_is_for_this_run_only() {
        let mut cfg = ryter_core::config::Config::default();
        cfg.limits.rounds = 150;
        let w = worker_config(&cfg, Some(0));
        assert_eq!(w.limits.rounds, 0);
        assert_eq!(cfg.limits.rounds, 150, "the loaded config keeps its value");
        assert_eq!(worker_config(&cfg, None).limits.rounds, 150);
    }
}

#[cfg(test)]
mod inbound_cancel_tests {
    use super::*;

    #[test]
    fn queued_and_finished_mcp_cancellation_does_not_cancel_ui_work() {
        let cancel = Cancel::new();
        let queued = InboundTurn::default();
        queued.cancel(&cancel);
        assert!(!cancel.is_cancelled());
        assert!(!queued.start(&cancel));
        let active = InboundTurn::default();
        assert!(active.start(&cancel));
        active.cancel(&cancel);
        assert!(cancel.is_cancelled());
        active.finish();
        cancel.reset();
        active.cancel(&cancel);
        assert!(!cancel.is_cancelled());
    }

    #[test]
    fn disconnected_queued_prompt_returns_without_waiting_for_the_ui_worker() {
        let (work, queued) = mpsc::channel();
        let host = Arc::new(TuiAttach {
            prompting: Mutex::new(()),
            inbound: Mutex::new(Arc::new(InboundTurn::default())),
            work,
            cancel: Cancel::new(),
            status: Default::default(),
            spend: Default::default(),
            transcript: Default::default(),
        });
        host.prepare_prompt();
        let caller = host.clone();
        let waiting = std::thread::spawn(move || caller.prompt("queued"));
        let work = queued.recv_timeout(Duration::from_secs(1)).unwrap();
        let Work::Turn {
            inbound: Some(ticket),
            ..
        } = &work
        else {
            panic!("expected turn")
        };
        *host.transcript.lock().unwrap() = "completed conversation".into();
        assert_eq!(host.transcript(), "completed conversation");
        host.cancel_prompt();
        assert!(matches!(
            waiting.join().unwrap(),
            Err(ryter_core::Error::Cancelled)
        ));
        assert!(!host.cancel.is_cancelled());
        assert!(!ticket.start(&host.cancel));
    }
}
