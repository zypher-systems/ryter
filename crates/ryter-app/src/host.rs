//! The session as inbound MCP sees it: prompts queued on the worker, the
//! live status, spend and transcript, and cancellation that belongs to the
//! MCP caller's turn, never to the turn a person started in the front end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ryter_core::{Cancel, InboundHost, StatusSnapshot};

use crate::worker::Work;

#[derive(Default)]
struct InboundState {
    cancelled: bool,
    running: bool,
}

/// A queued MCP turn owns cancellation independently of the UI's current turn.
#[derive(Default)]
pub struct InboundTurn(Mutex<InboundState>);

impl InboundTurn {
    /// The worker is about to run this turn: false when it was cancelled
    /// while queued, and the turn is dropped.
    pub fn start(&self, cancel: &Cancel) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.cancelled {
            return false;
        }
        cancel.reset();
        state.running = true;
        true
    }
    /// The worker finished this turn.
    pub fn finish(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).running = false;
    }
    /// Cancel this turn: the shared flag only while it runs.
    pub fn cancel(&self, cancel: &Cancel) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        if state.running {
            cancel.cancel();
        }
    }
    /// Whether this turn was cancelled.
    pub fn cancelled(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).cancelled
    }
}

/// The running session behind the inbound MCP listeners.
pub struct SessionHost {
    prompting: Mutex<()>,
    inbound: Mutex<Arc<InboundTurn>>,
    work: mpsc::Sender<Work>,
    cancel: Arc<Cancel>,
    status: Arc<Mutex<StatusSnapshot>>,
    spend: Arc<Mutex<String>>,
    transcript: Arc<Mutex<String>>,
    commands: crate::slash::CatalogAt,
}

impl SessionHost {
    /// A host over the worker's request channel and its live copies. A
    /// prompt that is a slash line is read as the screens read it, with the
    /// commands and skills at `commands`.
    pub fn new(
        work: mpsc::Sender<Work>,
        cancel: Arc<Cancel>,
        status: Arc<Mutex<StatusSnapshot>>,
        spend: Arc<Mutex<String>>,
        transcript: Arc<Mutex<String>>,
        commands: crate::slash::CatalogAt,
    ) -> Self {
        Self {
            prompting: Mutex::new(()),
            inbound: Mutex::new(Arc::new(InboundTurn::default())),
            work,
            cancel,
            status,
            spend,
            transcript,
            commands,
        }
    }
}

impl InboundHost for SessionHost {
    fn prepare_prompt(&self) {
        *self.inbound.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(InboundTurn::default());
    }

    fn prompt(&self, text: &str) -> ryter_core::Result<String> {
        let _turn = self.prompting.try_lock().map_err(|_| {
            ryter_core::Error::Config("busy; an MCP prompt is already running".into())
        })?;
        // `/tidy x` runs the user's command, as typed in either screen; a
        // screen's own command or an unknown one is refused, unsent. The
        // notices (a model key ignored) have no screen to go to here.
        let (text, _notices) = crate::slash::headless(&self.commands.load(), text)
            .map_err(ryter_core::Error::Config)?;
        let text = text.as_str();
        let inbound = self
            .inbound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (tx, rx) = mpsc::channel();
        self.work
            .send(Work::Turn {
                text: text.to_string(),
                attachments: Vec::new(),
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

/// What [`start_inbound`] opened, for the front end to show.
#[derive(Debug, Default)]
pub struct Listening {
    /// The unix socket, to remove at exit.
    pub socket: Option<PathBuf>,
    /// The TCP address it listens on.
    pub tcp: Option<String>,
    /// What went wrong, in words for the user.
    pub warnings: Vec<String>,
}

/// Start inbound MCP listeners (unix socket, optional TCP) if enabled.
/// `tokens` are the saved MCP tokens; TCP listens only when there is one.
pub fn start_inbound(
    cfg: &ryter_core::Config,
    home: &Path,
    tokens: Vec<String>,
    host: Arc<dyn InboundHost>,
) -> Listening {
    let mut out = Listening::default();
    if !cfg.mcp.inbound {
        return out;
    }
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
                out.socket = Some(path);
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
            Err(e) => out.warnings.push(format!("inbound MCP socket: {e}")),
        }
    }
    #[cfg(not(unix))]
    let _ = home;
    if let Some(bind) = cfg.mcp.bind.as_deref() {
        match check_bind(bind) {
            Ok(_) if tokens.is_empty() => out.warnings.push(format!(
                "inbound MCP over TCP on {bind}: make an inbound token first"
            )),
            Ok(addr) => {
                out.tcp = Some(bind.to_string());
                std::thread::spawn(move || {
                    let _ = ryter_core::serve_tcp(addr, host, tokens);
                });
            }
            Err(e) => out.warnings.push(format!("inbound MCP over TCP: {e}")),
        }
    }
    out
}

/// The address inbound TCP would listen on, or why Ryter won't: it doesn't
/// read as an address and port, or it is every address (`0.0.0.0`, `::`).
/// Checked before an address is saved, so a refused one never is.
pub fn check_bind(bind: &str) -> Result<std::net::SocketAddr, String> {
    let addr = bind
        .trim()
        .parse::<std::net::SocketAddr>()
        .map_err(|_| format!("{bind} isn't an address and port, like {DEFAULT_BIND}"))?;
    // The token is checked apart, where there is one; any will do here.
    ryter_core::check_tcp(addr, "-", false).map_err(|e| e.to_string())?;
    Ok(addr)
}

/// The stdio command another agent's MCP client runs to reach a session.
pub const STDIO_COMMAND: &str = "ryter mcp serve";

/// The same, as an `mcp.json` entry for Cursor, Claude and the like.
pub const CLIENT_SNIPPET: &str =
    r#"{"mcpServers":{"ryter":{"command":"ryter","args":["mcp","serve"]}}}"#;

/// The TCP address offered when inbound TCP is first turned on.
pub const DEFAULT_BIND: &str = "127.0.0.1:8765";

/// The inbound token both screens show, reveal and rotate.
pub const DEFAULT_TOKEN: &str = "default";

/// Give the inbound token `name` a new value, made if it isn't there, and
/// save it. Returns the new value and every token. A client using the old
/// value is refused from the next start.
pub fn rotate_token(home: &Path, name: &str) -> Result<(String, BTreeMap<String, String>), String> {
    let token = ryter_core::new_inbound_token();
    let mut tokens = ryter_core::config::list_mcp_tokens(home);
    tokens.insert(name.to_string(), token.clone());
    ryter_core::config::save_mcp_tokens(home, &tokens).map_err(|e| e.to_string())?;
    Ok((token, tokens))
}

/// Every inbound token, with [`DEFAULT_TOKEN`] made first when there is
/// none: TCP listens only with one. Says whether one was made.
pub fn ensure_token(home: &Path) -> Result<(BTreeMap<String, String>, bool), String> {
    let tokens = ryter_core::config::list_mcp_tokens(home);
    if !tokens.is_empty() {
        return Ok((tokens, false));
    }
    rotate_token(home, DEFAULT_TOKEN).map(|(_, all)| (all, true))
}

/// Listen for inbound MCP over TCP on `bind` now, for clients with one of
/// `tokens`. Refused, in words for the user, when the address doesn't read,
/// there is no token, or the address is one Ryter won't listen on.
pub fn listen_tcp(
    bind: &str,
    tokens: Vec<String>,
    host: Arc<dyn InboundHost>,
) -> Result<(), String> {
    let addr = check_bind(bind)?;
    let Some(first) = tokens.first() else {
        return Err("make an inbound token first".into());
    };
    ryter_core::check_tcp(addr, first, false).map_err(|e| e.to_string())?;
    // Bound here, so a port already taken is said now, not lost in the
    // listening thread.
    std::net::TcpListener::bind(addr)
        .map_err(|e| format!("can't listen on {bind}: {e}"))
        .map(drop)?;
    std::thread::spawn(move || {
        let _ = ryter_core::serve_tcp(addr, host, tokens);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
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
        let host = Arc::new(SessionHost::new(
            work,
            Cancel::new(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        ));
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

    /// An inbound `ryter_prompt` of `/tidy x` runs the user's command, as
    /// typed in either screen; `/review` is refused with the audit hint,
    /// and nothing reaches the worker.
    #[test]
    fn an_inbound_prompt_reads_slash_lines_as_the_screens_do() {
        let home = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(home.path().join("commands")).unwrap();
        std::fs::write(home.path().join("commands/tidy.md"), "Tidy $ARGUMENTS.\n").unwrap();
        std::fs::write(home.path().join("commands/review.md"), "mine\n").unwrap();
        let (work, queued) = mpsc::channel();
        let host = Arc::new(SessionHost::new(
            work,
            Cancel::new(),
            Default::default(),
            Default::default(),
            Default::default(),
            crate::slash::CatalogAt {
                home: home.path().to_path_buf(),
                ..Default::default()
            },
        ));
        let e = host.prompt("/review").unwrap_err().to_string();
        assert!(e.contains("audit and scribe modes"), "{e}");
        assert!(queued.try_recv().is_err(), "nothing was sent");
        host.prepare_prompt();
        let caller = host.clone();
        let waiting = std::thread::spawn(move || caller.prompt("/tidy x"));
        let Work::Turn {
            text,
            reply: Some(reply),
            ..
        } = queued.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected a turn")
        };
        assert_eq!(text, "Tidy x.\n");
        reply.send("done".into()).unwrap();
        assert_eq!(waiting.join().unwrap().unwrap(), "done");
    }

    #[test]
    fn rotate_makes_a_new_token_and_keeps_the_others() {
        let home = tempfile::tempdir().unwrap();
        let (made, created) = ensure_token(home.path()).unwrap();
        assert!(created);
        let first = made[DEFAULT_TOKEN].clone();
        let (again, created) = ensure_token(home.path()).unwrap();
        assert!(!created);
        assert_eq!(again[DEFAULT_TOKEN], first);
        rotate_token(home.path(), "cursor").unwrap();
        let (new, all) = rotate_token(home.path(), DEFAULT_TOKEN).unwrap();
        assert_ne!(new, first);
        assert_eq!(all.len(), 2);
        assert_eq!(ryter_core::config::list_mcp_tokens(home.path()), all);
    }

    #[test]
    fn listen_tcp_says_why_it_refuses() {
        let host: Arc<dyn InboundHost> = Arc::new(ryter_core::EchoHost::default());
        let e = listen_tcp("nowhere", vec!["t".into()], host.clone()).unwrap_err();
        assert!(e.contains("isn't an address"), "{e}");
        let e = listen_tcp("127.0.0.1:0", Vec::new(), host).unwrap_err();
        assert!(e.contains("token"), "{e}");
    }

    /// An address Ryter won't listen on is refused before anything saves
    /// it, and one already in `mcp.toml` is said at start, not skipped.
    #[test]
    fn a_refused_address_is_said_not_skipped() {
        assert!(check_bind("127.0.0.1:8765").is_ok());
        let e = check_bind("localhost:8765").unwrap_err();
        assert!(e.contains("isn't an address"), "{e}");
        let e = check_bind("0.0.0.0:8765").unwrap_err();
        assert!(e.contains("refusing"), "{e}");

        let home = tempfile::TempDir::new().unwrap();
        let host: Arc<dyn InboundHost> = Arc::new(ryter_core::EchoHost::default());
        for (bind, why) in [
            ("0.0.0.0:8765", "refusing"),
            ("localhost:8765", "isn't an address"),
            ("127.0.0.1:0", "token"),
        ] {
            let mut cfg = ryter_core::Config::default();
            cfg.mcp.inbound = true;
            cfg.mcp.socket = Some(home.path().join("in.sock").display().to_string());
            cfg.mcp.bind = Some(bind.into());
            let tokens = if why == "token" {
                Vec::new()
            } else {
                vec!["t".into()]
            };
            let out = start_inbound(&cfg, home.path(), tokens, host.clone());
            assert_eq!(out.tcp, None, "{bind}");
            assert!(
                out.warnings.iter().any(|w| w.contains(why)),
                "{bind}: {:?}",
                out.warnings
            );
        }
    }
}
