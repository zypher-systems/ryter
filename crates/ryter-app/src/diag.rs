//! The diagnostic log, the crash file and the bug report, as both screens
//! use them (0.68.0): the TUI's `/doctor` and `/settings`, the window's
//! Settings > Doctor. The words they show are here, so the two say the
//! same. Nothing leaves the machine.

use std::path::{Path, PathBuf};

use ryter_core::AgentEvent;
use ryter_core::config::{self, Config};
use ryter_core::diag::{self, Level, log};
use ryter_core::sandbox::SandboxProfile;

/// The bug report's button, in both screens.
pub const SAVE_LABEL: &str = "Save a bug report";

/// The transcript's box, in both screens.
pub const TRANSCRIPT_LABEL: &str = "Include this session's transcript";

/// What a report holds, under its button in both screens.
pub const ABOUT: &str = "Version, OS, your config with keys and tokens taken out, the \
     doctor's report, the recent log and crash files. Nothing is sent: you choose \
     whom to send the file to.";

/// What the transcript's box adds, in both screens.
pub const TRANSCRIPT_NOTE: &str =
    "Your messages and the model's replies, with keys taken out. Off unless you tick it.";

/// What the log-level setting does, in both screens.
pub const LOG_NOTE: &str = "A log in ~/.ryter/logs, kept to 5 files of 2 MB. \
     Never keys or message text; nothing is sent.";

/// Start the process's log for a prepared session in `home`, at the level
/// `cfg` sets, knowing the user's keys, and say what started. `program`
/// is `tui` or `window`.
pub fn start(home: &Path, cfg: &Config, program: &str) {
    log::init(
        home,
        cfg.logs.level(),
        config::known_secrets(cfg, home),
        program,
    );
    log::info(
        "start",
        &format!(
            "ryter {} ({program}) on {}",
            ryter_core::VERSION,
            diag::platform()
        ),
    );
}

/// Put a debug build's forced panic where both screens can ask for it:
/// `RYTER_TEST_PANIC=1` panics, in a debug build only, to try the crash
/// file and the terminal's restore by hand.
pub fn forced_panic() {
    if cfg!(debug_assertions) && std::env::var_os("RYTER_TEST_PANIC").is_some_and(|v| v == "1") {
        panic!("RYTER_TEST_PANIC=1: a crash asked for, to try the crash file");
    }
}

/// The line `ev` writes to the log, and at what level: what happened,
/// never what was said. `None` for what isn't logged (a streamed token,
/// a tool's output).
pub fn event_line(ev: &AgentEvent) -> Option<(Level, &'static str, String)> {
    Some(match ev {
        AgentEvent::TurnStarted { turn, role, .. } => (
            Level::Info,
            "turn",
            format!("turn {turn} started · {}", role.as_str()),
        ),
        AgentEvent::TurnFinished {
            turn,
            tools,
            duration_ms,
        } => (
            Level::Info,
            "turn",
            format!("turn {turn} finished · {tools} tools · {duration_ms} ms"),
        ),
        AgentEvent::Cancelled => (Level::Info, "turn", "turn stopped".into()),
        AgentEvent::Error { message, .. } => (Level::Error, "error", message.clone()),
        AgentEvent::ToolCall { name, turn, .. } => {
            (Level::Debug, "tool", format!("turn {turn} · {name}"))
        }
        AgentEvent::ToolResult {
            is_error: true,
            duration_ms,
            ..
        } => (
            Level::Warn,
            "tool",
            format!(
                "a tool call failed{}",
                duration_ms.map_or(String::new(), |d| format!(" after {d} ms"))
            ),
        ),
        AgentEvent::Spend {
            connection,
            model,
            input_tokens,
            output_tokens,
            incomplete,
            host,
            ..
        } => (
            Level::Debug,
            "call",
            format!(
                "{connection} · {model}{} · {input_tokens} in · {output_tokens} out{}",
                host.as_deref()
                    .map_or(String::new(), |h| format!(" via {h}")),
                if *incomplete { " · incomplete" } else { "" }
            ),
        ),
        AgentEvent::Compacted {
            before,
            after,
            window,
        } => (
            Level::Info,
            "context",
            format!("compacted {before} → {after} tokens of {window}"),
        ),
        AgentEvent::ModelsListed { models, .. } => (
            Level::Debug,
            "models",
            format!("{} models listed", models.len()),
        ),
        AgentEvent::McpStatus { servers } => (
            Level::Debug,
            "mcp",
            servers
                .iter()
                .map(|s| format!("{} {}", s.name, s.text))
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        AgentEvent::Session { id, .. } => (Level::Info, "session", format!("session {id}")),
        _ => return None,
    })
}

/// Write `ev` to the log, as [`event_line`] says it. Both screens call this
/// for each event they read.
pub fn note_event(ev: &AgentEvent) {
    if log::level() == Level::Off {
        return;
    }
    if let Some((level, area, text)) = event_line(ev) {
        log::write(level, area, &text);
    }
}

/// An error the window's page reported (`window.onerror`, an unhandled
/// rejection), to the log: at most [`MAX_PAGE_ERRORS`] a run.
pub fn page_error(text: &str) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    if SEEN.fetch_add(1, Ordering::Relaxed) < MAX_PAGE_ERRORS {
        log::error("window", text);
    }
}

/// The most page errors logged in one run: a script failing in a loop
/// fills no disk.
pub const MAX_PAGE_ERRORS: usize = 200;

/// What a bug report is made from.
#[derive(Debug, Clone)]
pub struct Report<'a> {
    /// `~/.ryter`.
    pub home: &'a Path,
    /// The project.
    pub cwd: &'a Path,
    /// The project is trusted.
    pub trusted: bool,
    /// The sandbox a run applies, for the doctor.
    pub sandbox: SandboxProfile,
    /// The config in effect.
    pub cfg: &'a Config,
    /// `tui` or `window`.
    pub program: &'a str,
    /// The open session's id, for its transcript.
    pub session_id: &'a str,
    /// The box was ticked: the transcript goes in.
    pub transcript: bool,
    /// The folder typed; empty is [`default_folder`].
    pub folder: &'a str,
}

/// Where a report goes when no folder is given: `~/.ryter/bug-reports`.
pub fn default_folder(home: &Path) -> PathBuf {
    diag::bundle::default_folder(home)
}

/// A folder as typed: `~/` is the home folder; empty is the default.
fn folder_of(typed: &str, home: &Path) -> PathBuf {
    let t = typed.trim();
    if t.is_empty() {
        return default_folder(home);
    }
    if let Some(rest) = t.strip_prefix("~/").or_else(|| (t == "~").then_some("")) {
        if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(t)
}

/// Run the doctor and write the bug report. `Ok` is the report written;
/// `Err` says why not, in words both screens show.
pub fn save_report(r: &Report<'_>) -> Result<diag::bundle::Saved, String> {
    let doctor = ryter_core::doctor::run(ryter_core::doctor::DoctorOpts {
        home: r.home,
        cwd: r.cwd,
        trusted: r.trusted,
        sandbox: r.sandbox,
    })
    .render();
    let effective = toml::to_string(r.cfg).ok();
    let session_dir = if r.transcript {
        Some(
            ryter_core::Session::find(r.home, Some(r.cwd), r.session_id)
                .map_err(|e| format!("The session's transcript wasn't found: {e}"))?
                .dir,
        )
    } else {
        None
    };
    let mut scrub = log::scrubber();
    scrub.add(config::known_secrets(r.cfg, r.home));
    let folder = folder_of(r.folder, r.home);
    let saved = diag::bundle::write(&diag::bundle::Input {
        home: r.home,
        cwd: r.cwd,
        trusted: r.trusted,
        program: r.program,
        doctor: &doctor,
        effective_config: effective,
        transcript: session_dir.as_deref(),
        folder: &folder,
        scrub: &scrub,
        at: diag::now_secs(),
    })
    .map_err(|e| format!("The bug report wasn't saved in {}: {e}", folder.display()))?;
    log::info(
        "report",
        &format!("bug report saved: {}", saved.path.display()),
    );
    Ok(saved)
}

/// What both screens say once a report is saved.
pub fn saved_line(saved: &diag::bundle::Saved) -> String {
    format!(
        "Bug report saved to {} ({} files). Nothing was sent: attach it yourself.",
        shown_path(&saved.path),
        saved.files.len()
    )
}

/// `path` with the home folder as `~`.
fn shown_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        if let Ok(rest) = path.strip_prefix(PathBuf::from(home)) {
            return format!("~/{}", rest.display());
        }
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_logged_without_what_was_said() {
        let said = AgentEvent::Token {
            text: "secret plans".into(),
        };
        assert!(event_line(&said).is_none(), "a token is never logged");
        let out = AgentEvent::ToolResult {
            id: "c1".into(),
            output: "the file's text".into(),
            is_error: true,
            duration_ms: Some(12),
            diff: None,
        };
        let (level, _, line) = event_line(&out).unwrap();
        assert_eq!(level, Level::Warn);
        assert!(!line.contains("the file's text"), "{line}");
        let call = AgentEvent::ToolCall {
            id: "c1".into(),
            name: "read_file".into(),
            args: serde_json::json!({ "path": "secret.txt" }),
            role: ryter_core::Role::Build,
            summary: Some("read secret.txt".into()),
            turn: 2,
            at: 0,
        };
        let (_, _, line) = event_line(&call).unwrap();
        assert_eq!(line, "turn 2 · read_file", "the name, never the arguments");
    }

    /// A report from a real home, with and without the transcript: what
    /// both screens save.
    #[test]
    fn a_report_is_saved_with_the_transcript_only_when_ticked() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            "[connections.mine]\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
             api_key = \"sk-test-key-for-the-report-000000\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                home.path().join("config.toml"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
        let cfg = config::load_at(home.path(), Some(cwd.path()), false).unwrap();
        let mut session =
            ryter_core::Session::create(home.path(), cwd.path(), "mine".into(), "m".into())
                .unwrap();
        session
            .push_message(
                serde_json::from_value(serde_json::json!({
                    "role": "user",
                    "content": "my message, with sk-test-key-for-the-report-000000",
                }))
                .unwrap(),
            )
            .unwrap();
        let id = session.meta.id.to_string();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().display().to_string();
        let mut r = Report {
            home: home.path(),
            cwd: cwd.path(),
            trusted: false,
            sandbox: SandboxProfile::Off,
            cfg: &cfg,
            program: "tui",
            session_id: &id,
            transcript: false,
            folder: &folder,
        };
        let without = save_report(&r).unwrap();
        assert!(without.path.starts_with(out.path()));
        assert!(!without.files.iter().any(|f| f.starts_with("session/")));
        assert!(without.files.iter().any(|f| f == "config/effective.toml"));
        r.transcript = true;
        let with = save_report(&r).unwrap();
        assert!(with.files.iter().any(|f| f == "session/transcript.jsonl"));
        // Nothing in either holds the key.
        for saved in [&without, &with] {
            let text = ryter_core::diag::bundle::read_all(&saved.path).unwrap();
            assert!(!text.contains("sk-test-key-for-the-report-000000"));
        }
        let with_text = ryter_core::diag::bundle::read_all(&with.path).unwrap();
        assert!(with_text.contains("my message, with [redacted]"));
        assert!(saved_line(&with).contains("Nothing was sent"));
        // No folder typed: the default one.
        let empty = String::new();
        r.folder = &empty;
        r.transcript = false;
        let default = save_report(&r).unwrap();
        assert!(default.path.starts_with(default_folder(home.path())));
    }
}
