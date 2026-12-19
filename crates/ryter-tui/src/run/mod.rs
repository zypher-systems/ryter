//! Live terminal loop: startup wiring, 30 fps coalesced redraw (`R-PERF-06`),
//! input routing, and the agent worker thread.

mod actions;
pub(crate) use actions::fill_view_from_session;
#[cfg(test)]
pub(crate) use actions::load_project_spend;
#[cfg(test)]
pub(crate) use actions::rewind_work;
pub(crate) mod events;
pub(crate) mod keys;

use std::io::{self, Write, stdout};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::ExecutableCommand;
use crossterm::cursor::{Hide, SetCursorStyle, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyEventKind, KeyboardEnhancementFlags,
    MouseButton, MouseEvent, MouseEventKind, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ryter_app::Work;
use ryter_core::config;
use ryter_core::session::Session;
use ryter_core::{AgentEvent, HookSet, InboundHost, UserRequest};

use crate::action::Action;
use crate::activity::Mode as ActivityMode;
use crate::draw::{Hit, draw};
use crate::panel::modal::{AskModal, PermissionModal, TrustModal};
use crate::panel::{self, Notice};
use crate::theme::{ColorMode, Theme};
use crate::view::{ConnRow, View, resolve_username};
use actions::Ctx;

pub use actions::display_home_path;

/// Redraw budget: 30 fps.
const FRAME: Duration = Duration::from_millis(33);

/// Launch flags from the CLI: the ones every front end takes.
pub use ryter_app::StartOpts as TuiOpts;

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
    let ryter_app::Prepared {
        cwd,
        home,
        trusted,
        cfg,
        last,
        conn_name,
        model,
        conn,
        profile,
        session,
        resumed,
        start,
        key,
        any_key,
    } = ryter_app::prepare(&opts)?;
    // The crash file and the log (0.68.0): both stay in ~/.ryter/logs.
    ryter_core::diag::crash::install(&home, "tui");
    ryter_app::diag::start(&home, &cfg, "tui");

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
    let (notice_tx, notice_rx) = mpsc::channel::<Notice>();
    let ryter_app::Engine {
        work: work_tx,
        events: ev_rx,
        prompts: prompt_rx,
        cancel,
        steer,
        host,
        checks,
        stopped,
    } = ryter_app::spawn(ryter_app::Spawn {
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
    let attach_host: Arc<dyn InboundHost> = host;
    let sock_path = start_inbound(&mut view, &cfg, &home, attach_host.clone());

    // -- terminal -------------------------------------------------------------
    let mouse = cfg.ui.mouse;
    let mut cx = Ctx {
        work_tx: work_tx.clone(),
        checks,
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
        btw_stop: None,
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
        focused: None,
        term: crate::notify::Term::detect(),
        frame: None,
        clip: None,
    };
    // The trust prompt opened before the loop: its bell, if one is wanted.
    if view.panels.has_modal() {
        cx.bells += bells_for(view.ui.bell);
        view.alerts.push(ryter_app::notify::Alert::Question);
    }
    // A panic puts the terminal back before the crash is told.
    ryter_core::diag::crash::set_restore(Some(restore_terminal));
    enter_terminal(mouse)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout())).map_err(io_err)?;
    // A debug build's crash on purpose (`RYTER_TEST_PANIC=1`), with the
    // screen taken: the terminal comes back and the crash file is written.
    ryter_app::diag::forced_panic();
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
    ryter_core::diag::crash::set_restore(None);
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
    // The session's end is heard before the program goes: a short wait,
    // and none without a SessionEnd hook.
    stopped.wait(ryter_core::hooks::end_wait(&cx.cfg.hooks));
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
    view.sidecar = ryter_app::SidecarSettings::from_config(cfg);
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
    view.perm_mode = ryter_app::start_tools_mode(opts, cfg).as_str().into();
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
    view.context_windows = cfg.context_windows.clone();
    view.pricing = cfg.pricing.clone();
    view.spend_catalog = cfg.spend.catalog;
    view.sandbox_profile = cfg.sandbox.profile.clone();
    view.update_mode = cfg.update.mode;
    view.update_window = cfg.update.window;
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
    let book = ryter_app::book_for(cfg, home, &view.connection);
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

/// Start inbound MCP listeners (unix socket, optional TCP) if enabled,
/// and show where they listen.
fn start_inbound(
    view: &mut View,
    cfg: &ryter_core::Config,
    home: &Path,
    host: Arc<dyn InboundHost>,
) -> Option<PathBuf> {
    let tokens: Vec<String> = view.mcp_tokens.iter().map(|(_, t)| t.clone()).collect();
    let listening = ryter_app::start_inbound(cfg, home, tokens, host);
    view.mcp_listen = listening.socket.as_ref().map(|p| p.display().to_string());
    view.mcp_tcp_listen = listening.tcp;
    for w in listening.warnings {
        view.warn(w);
    }
    listening.socket
}

fn enter_terminal(mouse: bool) -> ryter_core::Result<()> {
    enable_raw_mode().map_err(io_err)?;
    let mut out = stdout();
    out.execute(EnterAlternateScreen)
        .and_then(|s| s.execute(Hide))
        .and_then(|s| s.execute(SetCursorStyle::SteadyBlock))
        .and_then(|s| s.execute(EnableBracketedPaste))
        .map_err(io_err)?;
    // Focus reports, for `[ui] notify_unfocused_only`; a terminal that
    // doesn't send them ignores the request.
    let _ = out.execute(EnableFocusChange);
    if mouse {
        let _ = out.execute(EnableMouseCapture);
    }
    // Best effort: lets Shift+Enter / Alt+Enter reach us on kitty-protocol terminals.
    let _ = out.execute(PushKeyboardEnhancementFlags(
        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
    ));
    Ok(())
}

/// [`leave_terminal`] for the panic hook, which can't know whether the
/// mouse was held: letting it go when it wasn't does no harm.
fn restore_terminal() {
    leave_terminal(true);
}

fn leave_terminal(mouse: bool) {
    let mut out = stdout();
    let _ = out.execute(PopKeyboardEnhancementFlags);
    if mouse {
        let _ = out.execute(DisableMouseCapture);
    }
    let _ = out.execute(DisableBracketedPaste);
    let _ = out.execute(DisableFocusChange);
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
            // Kept whether or not /provider is still open.
            if let Notice::RuntimeState { name, line } = &n {
                view.runtime_states.insert(name.clone(), line.clone());
            }
            if let Notice::Updated(said) = &n {
                view.updating = false;
                match said {
                    Ok(text) => view.system(format!("update: {text}")),
                    Err(why) => view.error(format!("update: {why}")),
                }
            }
            // The doctor's late row goes into the report `c` saves too.
            if let Notice::DoctorRow(c) = &n {
                if let Some(r) = cx.last_doctor.as_mut() {
                    ryter_app::doctor::answer(r, c.clone());
                }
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
        // is the next message (#131), once that turn has closed: a failed
        // turn drops `busy` before its close arrives (#203).
        if !view.busy && !view.turn_open {
            let left = cx.steer.take();
            if !left.is_empty() {
                let text = left.join("\n\n");
                let shown = if view.steering.is_empty() {
                    text.clone()
                } else {
                    view.steering.drain(..).collect::<Vec<_>>().join("\n\n")
                };
                let a = view.send_steer_leftover(shown, text);
                actions::perform(view, cx, a);
                dirty = true;
            }
            view.steering.clear();
        }
        // The list under an `@` shows a walk of the project once it ends.
        if crate::mention::poll(view) {
            dirty = true;
        }
        if let Some(a) = view.send_queued() {
            actions::perform(view, cx, a);
            dirty = true;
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
        if let Some((path, line)) = cx.want_edit.take() {
            edit_with_editor(terminal, view, mouse, &path, line);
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
        // A notification carries its own bell: `[ui] bell` needn't ring
        // with it.
        if !view.alerts.is_empty() {
            let sent = crate::notify::flush_alerts(
                terminal.backend_mut(),
                &mut view.alerts,
                &cx.cfg.ui,
                cx.focused,
                &view.session_title,
                cx.term,
            );
            if sent {
                cx.bells = cx.bells.saturating_sub(1);
            }
        }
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
            // A `Ctrl+F` jump scrolls to its match in this frame.
            crate::find::settle(view, hit.chat, theme);
            let mut painted = Hit::default();
            let now_ms = now.duration_since(epoch).as_millis() as u64;
            let drawn = terminal
                .draw(|f| {
                    painted = draw(f, view, theme);
                    motion.render(f, &painted, view, theme, now_ms);
                    crate::links::apply(f.buffer_mut(), &painted.links);
                })
                .map_err(io_err)?;
            // A selection reads its text from what was on the screen, and
            // copies the text, not the links around it.
            if cx.mouse_grabbed {
                match &mut cx.frame {
                    Some(kept) => kept.clone_from(drawn.buffer),
                    None => cx.frame = Some(drawn.buffer.clone()),
                }
                if !painted.links.is_empty() {
                    if let Some(kept) = cx.frame.as_mut() {
                        crate::links::plain(kept);
                    }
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
                // Kept for `[ui] notify_unfocused_only` (0.78.0).
                Event::FocusGained => {
                    cx.focused = Some(true);
                    Action::None
                }
                Event::FocusLost => {
                    cx.focused = Some(false);
                    Action::None
                }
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
        ryter_app::diag::note_event(&ev);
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
    // A pasted path to an image or PDF, as a terminal pastes a file dropped
    // on it, goes on the tray as a chip instead of into the text. A drop is
    // always a whole path, so a relative one (`public/logo.png`, named in a
    // sentence) stays text; so does any path typed after a command
    // (`/attach `), which takes it as its argument.
    if view.panels.is_empty()
        && matches!(view.composer.mode, crate::composer::Mode::Normal)
        && !view.composer.text().trim_start().starts_with('/')
        && looks_dropped(text)
        && let Some(path) = ryter_app::attach::pasted_path(text, &view.attach_dir())
    {
        crate::palette::registry::attach(view, &path);
        return;
    }
    view.composer.paste(text);
    crate::palette::refresh(view);
    crate::mention::refresh(view);
}

/// Whether a paste is a whole path, as a terminal pastes a dropped file:
/// absolute, under `~/` or a `file://` URL, quoted or not.
fn looks_dropped(text: &str) -> bool {
    let t = text.trim().trim_start_matches(['\'', '"']);
    t.starts_with('/') || t.starts_with("~/") || t.starts_with("file://")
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
        links: Vec::new(),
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
        UserRequest::Form { title, message, .. } => {
            title.clone().unwrap_or_else(|| message.clone())
        }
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
        // The question card with fields: an MCP server's elicitation, or
        // `ask_user` with fields. The reply goes back from the card.
        UserRequest::Form {
            title,
            message,
            form,
            reply,
        } => {
            let opened = view.now_ms;
            let state = ryter_app::form::FormState::new(title, message, form);
            view.panels
                .push(Box::new(crate::panel::modal::FormModal::new(
                    state, reply, opened,
                )));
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
    view.alerts.push(ryter_app::notify::Alert::Question);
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
        UserRequest::Question { .. } | UserRequest::Form { .. } => "question",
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

/// Release the terminal, run `$EDITOR <path>` (at `line` when given), and
/// take it back.
fn edit_with_editor(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    view: &mut View,
    mouse: bool,
    path: &Path,
    line: Option<usize>,
) {
    let editor = editor_from(|name| std::env::var(name).ok());
    open_in_editor(view, &editor, path, line, |cmd| {
        leave_terminal(mouse);
        let status = cmd.status();
        let _ = enter_terminal(mouse);
        status
    });
    let _ = terminal.clear();
}

/// The editor the user named: `$VISUAL`, then `$EDITOR`, then `vi`. An
/// empty `VISUAL` is not an editor: it used to win over `EDITOR`, and the
/// file itself was run as the command.
pub(crate) fn editor_from(var: impl Fn(&str) -> Option<String>) -> String {
    let set = |name: &str| var(name).filter(|v| !v.trim().is_empty());
    set("VISUAL")
        .or_else(|| set("EDITOR"))
        .unwrap_or_else(|| "vi".into())
}

/// How an editor takes a line: ryter-app's table, shared with the window.
pub(crate) use ryter_app::open::LineForm as LineArg;

/// The form `editor`'s program takes a line in ([`ryter_app::open::line_form`]).
pub(crate) fn line_arg(editor: &str) -> LineArg {
    ryter_app::open::line_form(editor)
}

/// The command that opens `path` in `editor`, at `line` in the form that
/// editor takes ([`line_arg`]); an editor Ryter doesn't know gets the file
/// alone. Through `sh`, since an editor is often a command with words
/// (`code -w`); the path goes as an argument, never into the script.
pub(crate) fn editor_command(
    editor: &str,
    path: &Path,
    line: Option<usize>,
) -> std::process::Command {
    let script = match (line, line_arg(editor)) {
        (Some(n), LineArg::Plus) => format!("{editor} +{n} \"$1\""),
        (Some(n), LineArg::Goto) => format!("{editor} -g \"$1:{n}\""),
        (Some(n), LineArg::Suffix) => format!("{editor} \"$1:{n}\""),
        (Some(n), LineArg::DashL) => format!("{editor} -l {n} \"$1\""),
        (None, _) | (Some(_), LineArg::None) => format!("{editor} \"$1\""),
    };
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c").arg(script).arg("ryter").arg(path);
    cmd
}

/// Run the editor on `path` with `run` (which, on the screen, lets the
/// terminal go around it), and say in the chat how it went.
pub(crate) fn open_in_editor(
    view: &mut View,
    editor: &str,
    path: &Path,
    line: Option<usize>,
    run: impl FnOnce(&mut std::process::Command) -> io::Result<std::process::ExitStatus>,
) {
    let mut cmd = editor_command(editor, path, line);
    // Only claim the line when the editor was told it.
    let line = line.filter(|_| line_arg(editor) != LineArg::None);
    match run(&mut cmd) {
        Ok(s) if s.success() => view.system(match line {
            Some(n) => format!("edited {}:{n}", path.display()),
            None => format!("edited {}", path.display()),
        }),
        Ok(s) => view.warn(format!("{editor} exited with {s}")),
        Err(e) => view.error(format!("{editor}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_is_visual_then_editor_then_vi() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| (*v).to_string())
            }
        };
        assert_eq!(
            editor_from(env(&[("VISUAL", "nvim"), ("EDITOR", "nano")])),
            "nvim"
        );
        assert_eq!(
            editor_from(env(&[("VISUAL", " "), ("EDITOR", "nano")])),
            "nano"
        );
        assert_eq!(editor_from(env(&[])), "vi");
    }

    /// The file is an argument of its own: a name with a space or a `$`
    /// is never read by the shell.
    #[test]
    fn the_editor_opens_the_file_at_its_line() {
        let path = Path::new("/p/src/a $b.rs");
        let cmd = editor_command("nvim", path, Some(42));
        assert_eq!(cmd.get_program(), "sh");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-c", "nvim +42 \"$1\"", "ryter", "/p/src/a $b.rs"]);
        let cmd = editor_command("vi", path, None);
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[1], "vi \"$1\"");
    }

    /// Each editor gets the line in the form it reads; `+N` to VS Code
    /// would open a second, empty file named `+N`. An editor Ryter
    /// doesn't know gets the file alone.
    #[test]
    fn the_line_goes_in_the_form_the_editor_takes() {
        let script = |editor: &str| {
            editor_command(editor, Path::new("/p/a.rs"), Some(12))
                .get_args()
                .nth(1)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(script("vim"), "vim +12 \"$1\"");
        assert_eq!(
            script("/usr/bin/emacsclient -t"),
            "/usr/bin/emacsclient -t +12 \"$1\""
        );
        assert_eq!(script("code -w"), "code -w -g \"$1:12\"");
        assert_eq!(script("codium --wait"), "codium --wait -g \"$1:12\"");
        assert_eq!(script("subl -w"), "subl -w \"$1:12\"");
        assert_eq!(script("zed --wait"), "zed --wait \"$1:12\"");
        assert_eq!(script("hx"), "hx \"$1:12\"");
        assert_eq!(script("kate -b"), "kate -b -l 12 \"$1\"");
        assert_eq!(script("TERM=xterm nano"), "TERM=xterm nano +12 \"$1\"");
        assert_eq!(script("my-editor --flag"), "my-editor --flag \"$1\"");
    }

    /// An editor told no line is not reported as having opened at one.
    #[cfg(unix)]
    #[test]
    fn an_unknown_editor_is_not_said_to_have_jumped() {
        use std::os::unix::process::ExitStatusExt;
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        open_in_editor(&mut v, "my-editor", Path::new("/p/a.rs"), Some(7), |_| {
            Ok(std::process::ExitStatus::from_raw(0))
        });
        assert_eq!(v.messages.last().unwrap().body, "edited /p/a.rs");
    }

    #[cfg(unix)]
    #[test]
    fn running_the_editor_says_how_it_went() {
        use std::os::unix::process::ExitStatusExt;
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let mut seen = Vec::new();
        open_in_editor(&mut v, "hx", Path::new("/p/a.rs"), Some(7), |cmd| {
            seen = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            Ok(std::process::ExitStatus::from_raw(0))
        });
        assert_eq!(seen, ["-c", "hx \"$1:7\"", "ryter", "/p/a.rs"]);
        assert_eq!(v.messages.last().unwrap().body, "edited /p/a.rs:7");
        open_in_editor(&mut v, "hx", Path::new("/p/a.rs"), None, |_| {
            Err(io::Error::new(io::ErrorKind::NotFound, "not found"))
        });
        assert_eq!(v.messages.last().unwrap().body, "hx: not found");
    }
}
