//! PreToolUse / PostToolUse / SessionStart hooks (command or HTTP).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::HookConfig;
use crate::role::Role;

const TIMEOUT: Duration = Duration::from_secs(5);

/// Which lifecycle event a hook listens for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    /// Before a tool runs. Exit 2 / HTTP 403 denies.
    PreToolUse,
    /// After a tool runs. Cannot deny.
    PostToolUse,
    /// New session. Exit 2 denies starting work.
    SessionStart,
}

impl HookEvent {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pretooluse" | "pre_tool_use" => Some(Self::PreToolUse),
            "posttooluse" | "post_tool_use" => Some(Self::PostToolUse),
            "sessionstart" | "session_start" => Some(Self::SessionStart),
            _ => None,
        }
    }

    /// Canonical config name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::SessionStart => "SessionStart",
        }
    }

    /// Events the `/hooks` add menu offers.
    pub fn all() -> &'static [Self] {
        &[Self::PreToolUse, Self::PostToolUse, Self::SessionStart]
    }
}

/// Allow or deny from a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookDecision {
    /// Continue.
    Allow,
    /// Stop this action. Reason is shown to the model / user.
    Deny(String),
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

/// Loaded hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookSet {
    /// In config order.
    pub hooks: Vec<Hook>,
    /// When they changed the project, while that is being noted.
    pub writes: HookWrites,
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
                })
            })
            .collect();
        Self {
            hooks,
            writes: HookWrites::default(),
        }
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
            s.push('\n');
        }
        s
    }

    /// PreToolUse. First deny wins.
    pub fn pre_tool(&self, tool: &str, args: &Value, cwd: &Path, role: Role) -> HookDecision {
        self.run_matching(
            HookEvent::PreToolUse,
            tool,
            json!({
                "event": "PreToolUse",
                "tool": tool,
                "arguments": args,
                "cwd": cwd.to_string_lossy(),
                "role": role.as_str(),
            }),
            cwd,
            true,
        )
    }

    /// PostToolUse. Errors ignored.
    pub fn post_tool(&self, tool: &str, args: &Value, output: &str, cwd: &Path, role: Role) {
        let _ = self.run_matching(
            HookEvent::PostToolUse,
            tool,
            json!({
                "event": "PostToolUse",
                "tool": tool,
                "arguments": args,
                "output": output,
                "cwd": cwd.to_string_lossy(),
                "role": role.as_str(),
            }),
            cwd,
            false,
        );
    }

    /// SessionStart.
    pub fn session_start(&self, cwd: &Path, hat: Role) -> HookDecision {
        self.run_event(
            HookEvent::SessionStart,
            json!({
                "event": "SessionStart",
                "cwd": cwd.to_string_lossy(),
                // `mode` is the word now; `hat` stays for the hooks
                // written against it.
                "mode": hat.as_str(),
                "hat": hat.as_str(),
            }),
            cwd,
            true,
        )
    }

    fn run_matching(
        &self,
        event: HookEvent,
        tool: &str,
        payload: Value,
        cwd: &Path,
        can_deny: bool,
    ) -> HookDecision {
        let matching: Vec<&Hook> = self
            .hooks
            .iter()
            .filter(|h| h.event == event && matcher_ok(h.matcher.as_deref(), tool))
            .collect();
        let tree = || crate::git::tree_now(cwd).ok().flatten();
        let before = (!matching.is_empty() && self.writes.on())
            .then(tree)
            .flatten();
        let mut decision = HookDecision::Allow;
        for h in matching {
            decision = fire(h, &payload, cwd, can_deny);
            if matches!(decision, HookDecision::Deny(_)) {
                break;
            }
        }
        if let Some(before) = before {
            if let Some(after) = tree().filter(|after| *after != before) {
                self.writes.add(before, after);
            }
        }
        decision
    }

    fn run_event(
        &self,
        event: HookEvent,
        payload: Value,
        cwd: &Path,
        can_deny: bool,
    ) -> HookDecision {
        for h in &self.hooks {
            if h.event != event {
                continue;
            }
            match fire(h, &payload, cwd, can_deny) {
                HookDecision::Deny(m) => return HookDecision::Deny(m),
                HookDecision::Allow => {}
            }
        }
        HookDecision::Allow
    }
}

fn matcher_ok(matcher: Option<&str>, tool: &str) -> bool {
    let Some(m) = matcher.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if m == "*" {
        return true;
    }
    glob::Pattern::new(m)
        .map(|p| p.matches(tool))
        .unwrap_or(m == tool)
}

fn fire(h: &Hook, payload: &Value, cwd: &Path, can_deny: bool) -> HookDecision {
    let body = payload.to_string();
    if let Some(cmd) = &h.command {
        match run_command(cmd, &body, cwd) {
            Ok((2, text)) if can_deny => {
                let reason = text.trim();
                return HookDecision::Deny(if reason.is_empty() {
                    "hook denied".into()
                } else {
                    reason.to_string()
                });
            }
            Err(e) if can_deny => return HookDecision::Deny(e),
            _ => {}
        }
    } else if let Some(url) = &h.url {
        match run_http(url, payload) {
            Ok((status, text)) if can_deny && matches!(status, 401 | 403 | 409) => {
                let reason = text.trim();
                return HookDecision::Deny(if reason.is_empty() {
                    format!("hook HTTP {status}")
                } else {
                    reason.to_string()
                });
            }
            Err(e) if can_deny => return HookDecision::Deny(e),
            _ => {}
        }
    }
    HookDecision::Allow
}

/// Run a hook command. A script written a moment ago can fail to start with
/// "Text file busy": another thread of this process forked while the writer
/// still held the file open, and the child keeps that descriptor until its
/// own exec. The shell then exits 126 having run nothing, which read as an
/// allow, so a deny hook was skipped. It is tried again, a few times, when
/// the file that was busy is the hook's own program. The shell's message is
/// read in English; a translated one is not retried.
fn run_command(command: &str, input: &str, cwd: &Path) -> Result<(i32, String), String> {
    let mut tries = 0;
    loop {
        let (code, text, busy) = run_once(command, input, cwd)?;
        tries += 1;
        if !busy || tries >= 4 {
            return Ok((code, text));
        }
        std::thread::sleep(Duration::from_millis(25 * tries));
    }
}

fn run_once(command: &str, input: &str, cwd: &Path) -> Result<(i32, String, bool), String> {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(filtered_env())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pid = child.id();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(TIMEOUT) {
        Ok(Ok(out)) => {
            let code = out.status.code().unwrap_or(1);
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            // Only when the busy file is the hook's own program: a hook of
            // several commands may have run some before one failed to start.
            let program = command.split_whitespace().next().unwrap_or_default();
            let busy = code == 126
                && stderr.contains("Text file busy")
                && !program.is_empty()
                && stderr.contains(&format!("{program}: "));
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            if text.trim().is_empty() {
                text = stderr;
            }
            Ok((code, text, busy))
        }
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
            Err("hook timed out".into())
        }
    }
}

fn run_http(url: &str, payload: &Value) -> Result<(u16, String), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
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
    use std::fs;
    use tempfile::TempDir;

    fn write_script(dir: &Path, name: &str, body: &str) -> String {
        let p = dir.join(name);
        fs::write(&p, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        p.to_string_lossy().into_owned()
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
        }]);
        assert!(set.summary().contains("SessionStart"));
    }
}
