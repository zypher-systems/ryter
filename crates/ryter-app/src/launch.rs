//! Starting a session, the same for every front end: the config and the
//! route, the sandbox check, a new or resumed session in the right mode,
//! and the worker with the threads that run beside it.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use ryter_core::config::{self, Config, LastRoute, resolve_secret};
use ryter_core::ids::ConnectionId;
use ryter_core::sandbox::{self, SandboxProfile};
use ryter_core::session::Session;
use ryter_core::{
    AgentEvent, Cancel, ConnectionConfig, Role, StatusSnapshot, ToolsMode, UserIo, UserRequest,
};

use crate::host::SessionHost;
use crate::worker::{self, ModelChecks, Work, WorkerInit};

/// Launch flags from the CLI.
#[derive(Debug, Clone, Default)]
pub struct StartOpts {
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
    /// The mode to open in (`--mode`), whatever `[ui] start_in` and the
    /// session say, and whether that is auto (#129).
    pub hat: Option<(Role, bool)>,
}

/// Everything read before the worker starts: what a front end shows on
/// its first frame, and what [`spawn`] takes.
pub struct Prepared {
    /// Project root.
    pub cwd: PathBuf,
    /// `~/.ryter`.
    pub home: PathBuf,
    /// Trusted project.
    pub trusted: bool,
    /// The loaded config: what a later save writes. Flags are not in it.
    pub cfg: Config,
    /// The route saved at the last exit.
    pub last: Option<LastRoute>,
    /// Connection name.
    pub conn_name: String,
    /// Model id.
    pub model: String,
    /// Active connection.
    pub conn: ConnectionConfig,
    /// Landlock profile.
    pub profile: SandboxProfile,
    /// Session to drive.
    pub session: Session,
    /// Whether the session was resumed rather than created.
    pub resumed: bool,
    /// The mode this run opened in, when it set one (a new session, or
    /// `--mode`); a resumed session otherwise keeps its own.
    pub start: Option<(Role, bool)>,
    /// Resolved key, if any.
    pub key: Option<String>,
    /// Whether any connection has a key.
    pub any_key: bool,
}

fn io_err(e: impl std::fmt::Display) -> ryter_core::Error {
    ryter_core::Error::Io(e.to_string())
}

/// Read the config and the route, check the sandbox, and create or resume
/// the session in the current directory.
pub fn prepare(opts: &StartOpts) -> ryter_core::Result<Prepared> {
    let cwd = std::env::current_dir().map_err(io_err)?;
    let trusted = config::is_trusted(&cwd);
    let mut cfg = config::load(Some(&cwd), trusted)?;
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
        // Only this project's (#247): `find` falls back to every project's.
        Some(id) => (Session::find_here(&home, &cwd, id)?, true),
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
    // The line about an old saved plan read as auto is for a new session
    // that opens in auto by the setting, not for a resumed one or `--mode`.
    cfg.ui.start_reset &= opts.hat.is_none() && !resumed && matches!(start, Some((_, true)));
    let key = resolve_secret(&cfg, &ConnectionId::new(&conn_name)).ok();
    let any_key = cfg.connections.keys().any(|c| config::has_secret(&cfg, c));
    Ok(Prepared {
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
    })
}

/// The session `id` (a full id or a unique prefix) names among `cwd`'s own
/// sessions: its full id. A front end told to open one session (the
/// window's `--resume`) opens it only in the project it belongs to. `Err`
/// is the notice to show when it doesn't, and a new session opens instead.
pub fn session_here(home: &Path, cwd: &Path, id: &str) -> Result<String, String> {
    let q = id.trim();
    let fresh = "a new session opened instead";
    if q.is_empty() {
        return Err(format!("No session id was given: {fresh}."));
    }
    let listed = Session::list(home, cwd).unwrap_or_default();
    if let Some(hit) = listed.iter().find(|s| s.meta.id.as_str() == q) {
        return Ok(hit.meta.id.to_string());
    }
    let hits: Vec<_> = listed
        .iter()
        .filter(|s| s.meta.id.as_str().starts_with(q))
        .collect();
    match hits.as_slice() {
        [one] => Ok(one.meta.id.to_string()),
        [] => Err(format!(
            "Session {q} isn't one of this project's ({}): {fresh}.",
            cwd.display()
        )),
        _ => Err(format!(
            "Session id {q} matches {} of this project's sessions: {fresh}. Give more of it.",
            hits.len()
        )),
    }
}

/// The config the worker runs with: the loaded one, with `--rounds` on
/// top for this run. The loaded config is what a later save writes, so
/// the flag never lands in `settings.toml`.
pub fn worker_config(cfg: &Config, rounds: Option<u32>) -> Config {
    let mut c = cfg.clone();
    if let Some(r) = rounds {
        c.limits.rounds = r;
    }
    c
}

/// The tools mode a session starts in: the flags win; otherwise the mode
/// `/settings` saved.
pub fn start_tools_mode(opts: &StartOpts, cfg: &Config) -> ToolsMode {
    if opts.yolo {
        ToolsMode::Yolo
    } else if opts.always_approve {
        ToolsMode::Always
    } else {
        ToolsMode::parse(&cfg.tools_mode).unwrap_or(ToolsMode::Ask)
    }
}

/// What [`spawn`] takes: the prepared session, moved into the worker.
pub struct Spawn<'a> {
    /// The loaded config.
    pub cfg: &'a Config,
    /// The launch flags.
    pub opts: &'a StartOpts,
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
    /// Landlock profile.
    pub profile: SandboxProfile,
}

/// A running session: the worker, and the ends a front end holds.
pub struct Engine {
    /// Requests to the worker.
    pub work: mpsc::Sender<Work>,
    /// The worker's events, and the update check's notice.
    pub events: mpsc::Receiver<AgentEvent>,
    /// Permission asks, questions and passwords for the person.
    pub prompts: mpsc::Receiver<UserRequest>,
    /// Stops the running turn.
    pub cancel: Arc<Cancel>,
    /// Messages typed while a turn runs, for the agent's next round (#131).
    pub steer: ryter_core::steer::Steer,
    /// The session as inbound MCP sees it.
    pub host: Arc<SessionHost>,
    /// Tries a chosen model and answers on `events`, even while a turn runs.
    pub checks: ModelChecks,
    /// Set when the worker has stopped, its session's end heard.
    pub stopped: Stopped,
}

/// Whether the worker has stopped: a closing screen waits on it, a short
/// while, so the SessionEnd hooks run before the program is gone.
#[derive(Clone, Default)]
pub struct Stopped(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl Stopped {
    fn set(&self) {
        let (done, cv) = &*self.0;
        if let Ok(mut d) = done.lock() {
            *d = true;
        }
        cv.notify_all();
    }

    /// Wait up to `most` for the worker to stop; whether it did.
    pub fn wait(&self, most: std::time::Duration) -> bool {
        let (done, cv) = &*self.0;
        let Ok(d) = done.lock() else {
            return false;
        };
        cv.wait_timeout_while(d, most, |d| !*d)
            .map(|(d, _)| *d)
            .unwrap_or(false)
    }
}

/// Start the worker on the prepared session, ask it for the model list,
/// and start the once-a-day update check and price-catalog pull beside it.
pub fn spawn(s: Spawn<'_>) -> Engine {
    let (user_io, prompts) = UserIo::pair();
    let (ev_tx, events) = mpsc::channel::<AgentEvent>();
    let checks = ModelChecks::new(ev_tx.clone());
    let (work, work_rx) = mpsc::channel::<Work>();
    let cancel = Cancel::new();
    let steer = ryter_core::steer::Steer::default();
    let live_status = Arc::new(Mutex::new(StatusSnapshot {
        model: s.model.clone(),
        connection: s.conn_name.clone(),
        session: s.session.meta.id.to_string(),
        last_error: String::new(),
    }));
    let live_spend = Arc::new(Mutex::new(String::new()));
    let live_transcript = Arc::new(Mutex::new(String::new()));

    // A newer release: checked at most once a day on a thread of its own,
    // never the worker's, which may be sandboxed.
    {
        let tx = ev_tx.clone();
        let home = s.home.clone();
        let mode = s.cfg.update.mode;
        let window = s.cfg.update.window;
        std::thread::spawn(move || {
            if let Some(message) = ryter_core::update::on_launch(&home, mode, window) {
                let _ = tx.send(AgentEvent::Notice { message });
            }
        });
    }

    // A `plan` saved before 0.61.2 opened this session in auto: said once.
    if s.cfg.ui.start_reset && ryter_core::config::start_reset_notice_due(&s.home) {
        let _ = ev_tx.send(AgentEvent::Notice {
            message: ryter_core::config::START_RESET_NOTICE.into(),
        });
    }

    // The price catalog: pulled at most once a day, on its own thread; the
    // worker prices with it once it is in.
    {
        let work = work.clone();
        let home = s.home.clone();
        let enabled = s.cfg.spend.catalog;
        std::thread::spawn(move || {
            if ryter_core::prices::on_launch(&home, enabled).is_some() {
                let _ = work.send(Work::ReloadPrices);
            }
        });
    }

    let commands = crate::slash::CatalogAt {
        home: s.home.clone(),
        root: Some(s.cwd.clone()),
        trusted: s.trusted,
        claude: s.cfg.features.claude,
    };
    let start_mode = start_tools_mode(s.opts, s.cfg);
    // `--rounds` is for this run: the worker gets it, the loaded config
    // that `/settings` and `/theme` save does not.
    let init = WorkerInit {
        cfg: worker_config(s.cfg, s.opts.rounds),
        conn: s.conn,
        key: s.key,
        session: s.session,
        cwd: s.cwd,
        home: s.home,
        trusted: s.trusted,
        conn_name: s.conn_name,
        model: s.model,
        always_approve: start_mode != ToolsMode::Ask,
        yolo: start_mode == ToolsMode::Yolo,
        profile: s.profile,
        work_rx,
        ev_tx,
        cancel: cancel.clone(),
        steer: steer.clone(),
        live_status: live_status.clone(),
        live_spend: live_spend.clone(),
        live_transcript: live_transcript.clone(),
        user_io,
    };
    let _ = work.send(Work::ListModels);
    let stopped = Stopped::default();
    let done = stopped.clone();
    std::thread::spawn(move || {
        worker::run(init);
        done.set();
    });

    let host = Arc::new(SessionHost::new(
        work.clone(),
        cancel.clone(),
        live_status,
        live_spend,
        live_transcript,
        commands,
    ));
    Engine {
        work,
        events,
        prompts,
        cancel,
        steer,
        host,
        checks,
        stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A close waits for the worker's stop, and no longer than it says.
    #[test]
    fn a_close_waits_for_the_worker_to_stop() {
        let stopped = Stopped::default();
        assert!(!stopped.wait(std::time::Duration::from_millis(20)));
        let done = stopped.clone();
        let t = std::thread::spawn(move || done.set());
        assert!(stopped.wait(std::time::Duration::from_secs(10)));
        t.join().unwrap();
        assert!(stopped.wait(std::time::Duration::ZERO));
    }

    /// A session opens by id only in its own project: another project's,
    /// an unknown id and an ambiguous prefix are each said, and the caller
    /// opens a new session.
    #[test]
    fn a_session_opens_by_id_only_in_its_own_project() {
        let home = tempfile::tempdir().unwrap();
        let here = tempfile::tempdir().unwrap();
        let there = tempfile::tempdir().unwrap();
        let mine = Session::create(home.path(), here.path(), "c".into(), "m".into()).unwrap();
        let other = Session::create(home.path(), there.path(), "c".into(), "m".into()).unwrap();
        let id = mine.meta.id.to_string();
        assert_eq!(session_here(home.path(), here.path(), &id), Ok(id.clone()));
        let short: String = id.chars().take(8).collect();
        assert_eq!(
            session_here(home.path(), here.path(), &short),
            Ok(id.clone())
        );
        let said = session_here(home.path(), here.path(), other.meta.id.as_str()).unwrap_err();
        assert!(said.contains("isn't one of this project's"), "{said}");
        assert!(said.contains("a new session opened instead"), "{said}");
        assert!(session_here(home.path(), here.path(), "nope").is_err());
        assert!(session_here(home.path(), here.path(), "  ").is_err());
        // Two of this project's: a prefix both start with is refused.
        // (UUIDv7: made a moment apart, they share their first characters.)
        let second = Session::create(home.path(), here.path(), "c".into(), "m".into()).unwrap();
        let shared: String = id
            .chars()
            .zip(second.meta.id.as_str().chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect();
        assert!(!shared.is_empty());
        let said = session_here(home.path(), here.path(), &shared).unwrap_err();
        assert!(said.contains("matches 2"), "{said}");
    }

    /// `--rounds` reaches the worker and never the config a save writes.
    #[test]
    fn the_rounds_flag_is_for_this_run_only() {
        let mut cfg = Config::default();
        cfg.limits.rounds = 150;
        let w = worker_config(&cfg, Some(0));
        assert_eq!(w.limits.rounds, 0);
        assert_eq!(cfg.limits.rounds, 150, "the loaded config keeps its value");
        assert_eq!(worker_config(&cfg, None).limits.rounds, 150);
    }

    /// The flags win over the saved tools mode, yolo over always.
    #[test]
    fn flags_choose_the_tools_mode_before_the_setting() {
        let mut cfg = Config {
            tools_mode: "always".into(),
            ..Default::default()
        };
        let mut opts = StartOpts::default();
        assert_eq!(start_tools_mode(&opts, &cfg), ToolsMode::Always);
        cfg.tools_mode = "nonsense".into();
        assert_eq!(start_tools_mode(&opts, &cfg), ToolsMode::Ask);
        opts.always_approve = true;
        assert_eq!(start_tools_mode(&opts, &cfg), ToolsMode::Always);
        opts.yolo = true;
        assert_eq!(start_tools_mode(&opts, &cfg), ToolsMode::Yolo);
    }
}
