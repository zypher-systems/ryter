//! Outbound MCP client: spawn stdio servers, search_tool / use_tool.
//!
//! Each server's stdout is read by its own thread into a channel, so a call
//! can wait with a deadline and a cancel, and pick its reply out by id.
//! Reading the next line and calling it the reply hung forever on a server
//! that never answered, and a notification shifted every later result by one.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cancel::Cancel;
use crate::config::McpServerConfig;
use crate::error::{Error, Result};
use crate::mcp::rpc::{Frame, RpcRequest, RpcResponse, read_frame};

/// How long a server has to start and list its tools. `npx` fetching a
/// package on first run takes a while.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a tool call may run when the server's config doesn't say.
pub const CALL_TIMEOUT_SECS: u64 = 120;
/// How much of a server's stderr is kept, for when it exits.
const STDERR_TAIL: usize = 2_000;
/// Longest line read from a server. A tool can answer with a screenshot in
/// base64, so this is far above any sane message and below what hurts.
const MAX_LINE: usize = if cfg!(test) {
    1024 * 1024
} else {
    32 * 1024 * 1024
};
/// Lines read from a server and not yet looked at. A server that floods its
/// stdout between calls waits on its pipe instead of filling memory.
const QUEUED_LINES: usize = 64;

/// A tool discovered on a connected server.
#[derive(Debug, Clone)]
pub struct RemoteTool {
    /// `server__tool` catalog key.
    pub key: String,
    /// Server config name.
    pub server: String,
    /// Raw MCP tool name.
    pub name: String,
    /// Description.
    pub description: String,
    /// The tool's arguments, `name: type` (`?` when optional).
    pub args: Vec<String>,
}

/// Where one outbound server stands. Both screens show it, in the words
/// [`McpServerState::text`] gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpServerState {
    /// Turned off in `mcp.toml`.
    Disabled,
    /// Starting, and listing its tools.
    Connecting,
    /// Running, with this many tools.
    Up {
        /// Tools it listed.
        tools: usize,
    },
    /// Didn't start, or stopped.
    Down {
        /// Why, in words for the user.
        reason: String,
    },
}

impl McpServerState {
    /// The state in a few words: `up · 3 tools`, `down: exited (…)`.
    pub fn text(&self) -> String {
        match self {
            Self::Disabled => "disabled".into(),
            Self::Connecting => "connecting…".into(),
            Self::Up { tools: 1 } => "up · 1 tool".into(),
            Self::Up { tools } => format!("up · {tools} tools"),
            Self::Down { reason } => format!("down: {reason}"),
        }
    }

    /// Running.
    pub fn is_up(&self) -> bool {
        matches!(self, Self::Up { .. })
    }
}

/// One server's name and state, as the status event carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    /// The server's name in `mcp.toml`.
    pub name: String,
    /// Where it stands.
    #[serde(flatten)]
    pub state: McpServerState,
    /// [`McpServerState::text`], so every screen says the same.
    #[serde(default)]
    pub text: String,
}

impl McpServerStatus {
    /// `name` in `state`, with its words.
    pub fn new(name: &str, state: McpServerState) -> Self {
        Self {
            name: name.to_string(),
            text: state.text(),
            state,
        }
    }
}

/// `2/3 up`: the servers running out of those turned on; `None` when none
/// is turned on.
pub fn mcp_summary(servers: &[McpServerStatus]) -> Option<String> {
    let on = servers
        .iter()
        .filter(|s| s.state != McpServerState::Disabled)
        .count();
    if on == 0 {
        return None;
    }
    let up = servers.iter().filter(|s| s.state.is_up()).count();
    Some(format!("{up}/{on} up"))
}

/// Told every server's state whenever one changes, from whichever thread
/// saw the change.
pub type StatusSink = Arc<dyn Fn(Vec<McpServerStatus>) + Send + Sync>;

/// The servers' states, shared with the threads that watch them.
#[derive(Clone, Default)]
struct Board {
    states: Arc<Mutex<BTreeMap<String, McpServerState>>>,
    sink: Option<StatusSink>,
}

impl Board {
    fn list(&self) -> Vec<McpServerStatus> {
        self.states
            .lock()
            .map(|m| {
                m.iter()
                    .map(|(n, s)| McpServerStatus::new(n, s.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn tell(&self) {
        if let Some(sink) = &self.sink {
            sink(self.list());
        }
    }

    /// Set a state without telling anyone yet.
    fn put(&self, name: &str, state: McpServerState) {
        if let Ok(mut m) = self.states.lock() {
            m.insert(name.to_string(), state);
        }
    }

    fn set(&self, name: &str, state: McpServerState) {
        self.put(name, state);
        self.tell();
    }

    /// Mark a running server down; a state set since (a reconnect) stands.
    fn fell(&self, name: &str, reason: String) {
        let changed = self.states.lock().is_ok_and(|mut m| match m.get_mut(name) {
            Some(s) if s.is_up() => {
                *s = McpServerState::Down { reason };
                true
            }
            _ => false,
        });
        if changed {
            self.tell();
        }
    }

    fn remove(&self, name: &str) {
        if let Ok(mut m) = self.states.lock() {
            m.remove(name);
        }
    }
}

/// Connected outbound servers.
#[derive(Default)]
pub struct McpHub {
    servers: BTreeMap<String, Arc<Mutex<LiveServer>>>,
    tools: Vec<RemoteTool>,
    board: Board,
}

impl std::fmt::Debug for McpHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpHub")
            .field("servers", &self.servers.keys().collect::<Vec<_>>())
            .field("tools", &self.tools.len())
            .finish_non_exhaustive()
    }
}

/// One running server. Its lock is held for a call; the hub's is not, so a
/// slow server doesn't stall calls to the others.
pub struct LiveServer {
    name: String,
    /// Shared with the thread that watches for the server stopping.
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    lines: Receiver<Frame>,
    stderr: Arc<Mutex<VecDeque<u8>>>,
    /// The server's stderr reached its end: the tail is all it said.
    stderr_done: Arc<AtomicBool>,
    /// The server's stdout reached its end.
    stdout_done: Arc<AtomicBool>,
    /// Ryter is stopping it: its end is no news.
    closing: Arc<AtomicBool>,
    /// Why Ryter stopped it, when it did so for a fault.
    stopped_for: Arc<Mutex<Option<String>>>,
    next_id: i64,
    timeout: Duration,
}

impl std::fmt::Debug for LiveServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveServer")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl McpHub {
    /// Empty hub (no servers).
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawn enabled servers. Env is filtered (no default API keys).
    pub fn connect(servers: &BTreeMap<String, McpServerConfig>) -> Result<Self> {
        Self::connect_watched(servers, None)
    }

    /// [`McpHub::connect`], telling `sink` every server's state as each
    /// starts, and again whenever one stops on its own (#217).
    pub fn connect_watched(
        servers: &BTreeMap<String, McpServerConfig>,
        sink: Option<StatusSink>,
    ) -> Result<Self> {
        let mut hub = Self::new();
        hub.board.sink = sink;
        for (name, cfg) in servers {
            hub.board.put(
                name,
                if cfg.enabled {
                    McpServerState::Connecting
                } else {
                    McpServerState::Disabled
                },
            );
        }
        hub.board.tell();
        for (name, cfg) in servers.iter().filter(|(_, c)| c.enabled) {
            match start(name, cfg) {
                Ok((live, tools)) => hub.admit(live, tools),
                Err(e) => hub.board.set(
                    name,
                    McpServerState::Down {
                        reason: e.to_string(),
                    },
                ),
            }
        }
        Ok(hub)
    }

    /// Take a started server in: its tools, its state, and a watch on it.
    fn admit(&mut self, live: LiveServer, tools: Vec<RemoteTool>) {
        let name = live.name.clone();
        self.board
            .set(&name, McpServerState::Up { tools: tools.len() });
        watch(&live, self.board.clone());
        self.tools.extend(tools);
        self.servers.insert(name, Arc::new(Mutex::new(live)));
    }

    /// Every server's state, in name order.
    pub fn status(&self) -> Vec<McpServerStatus> {
        self.board.list()
    }

    /// One server's state.
    pub fn state(&self, name: &str) -> Option<McpServerState> {
        self.board.states.lock().ok()?.get(name).cloned()
    }

    /// The process id of a running server.
    pub fn pid(&self, name: &str) -> Option<u32> {
        let live = self.servers.get(name)?.lock().ok()?;
        live.child.lock().ok().map(|c| c.id())
    }

    /// Stop `name` and start it again from `cfg` (`None`: it is no longer
    /// configured, and goes), listing its tools afresh. The hub is held only
    /// to take the old server out and put the new one in, not while it
    /// starts. Its state is told as it goes: connecting, then up or down.
    pub fn reconnect(hub: &Mutex<McpHub>, name: &str, cfg: Option<&McpServerConfig>) {
        let (old, board) = {
            let Ok(mut h) = hub.lock() else {
                return;
            };
            h.tools.retain(|t| t.server != name);
            (h.servers.remove(name), h.board.clone())
        };
        // Stopped before the new one starts: a server that holds a lock
        // file or a port would refuse to start beside itself.
        drop(old);
        let Some(cfg) = cfg else {
            board.remove(name);
            board.tell();
            return;
        };
        if !cfg.enabled {
            board.set(name, McpServerState::Disabled);
            return;
        }
        board.set(name, McpServerState::Connecting);
        match start(name, cfg) {
            Ok((live, tools)) => match hub.lock() {
                Ok(mut h) => h.admit(live, tools),
                Err(_) => board.set(
                    name,
                    McpServerState::Down {
                        reason: "the session's MCP hub failed".into(),
                    },
                ),
            },
            Err(e) => board.set(
                name,
                McpServerState::Down {
                    reason: e.to_string(),
                },
            ),
        }
    }
}

/// Spawn one server, initialize it and list its tools.
fn start(name: &str, cfg: &McpServerConfig) -> Result<(LiveServer, Vec<RemoteTool>)> {
    let mut cmd = Command::new(&cfg.command);
    cmd.args(&cfg.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Do not inherit API keys unless the server config asks: the
    // well-known ones, and every variable a key was read from.
    cmd.env_remove("XAI_API_KEY");
    cmd.env_remove("OPENROUTER_API_KEY");
    for var in crate::tools::shell::hidden_vars() {
        cmd.env_remove(var);
    }
    for (k, v) in &cfg.env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| Error::Io(e.to_string()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| Error::Io("mcp stdin".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::Io("mcp stdout".into()))?;
    let (tx, lines) = sync_channel(QUEUED_LINES);
    let stdout_done = Arc::new(AtomicBool::new(false));
    let out_done = stdout_done.clone();
    std::thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        while let Ok(Some(frame)) = read_frame(&mut stdout, MAX_LINE) {
            let over = frame == Frame::TooLong;
            if tx.send(frame).is_err() || over {
                break;
            }
        }
        out_done.store(true, Ordering::Release);
    });
    // Drained so a chatty server never blocks on a full pipe; the tail
    // explains an exit.
    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_done = Arc::new(AtomicBool::new(true));
    if let Some(mut err) = child.stderr.take() {
        let tail = stderr.clone();
        let done = stderr_done.clone();
        done.store(false, Ordering::Release);
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut t) = tail.lock() {
                    t.extend(&buf[..n]);
                    let over = t.len().saturating_sub(STDERR_TAIL);
                    t.drain(..over);
                }
            }
            done.store(true, Ordering::Release);
        });
    }
    let mut live = LiveServer {
        name: name.to_string(),
        child: Arc::new(Mutex::new(child)),
        stdin,
        lines,
        stderr,
        stderr_done,
        stdout_done,
        closing: Arc::new(AtomicBool::new(false)),
        stopped_for: Arc::new(Mutex::new(None)),
        next_id: 1,
        timeout: Duration::from_secs(cfg.timeout_secs.unwrap_or(CALL_TIMEOUT_SECS)),
    };
    live.request(
        "initialize",
        Some(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "ryter", "version": crate::VERSION }
        })),
        START_TIMEOUT,
        None,
    )?;
    live.send(&RpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "notifications/initialized".into(),
        params: None,
    })?;
    let listed = live.request("tools/list", None, START_TIMEOUT, None)?;
    let mut tools = Vec::new();
    if let Some(arr) = listed.get("tools").and_then(Value::as_array) {
        for t in arr {
            let raw = t.get("name").and_then(Value::as_str).unwrap_or("");
            if raw.is_empty() {
                continue;
            }
            tools.push(RemoteTool {
                key: format!("{name}__{raw}"),
                server: name.to_string(),
                name: raw.to_string(),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                args: arg_list(t.get("inputSchema")),
            });
        }
    }
    Ok((live, tools))
}

/// How often a running server is looked at for having stopped.
const WATCH_EVERY: Duration = Duration::from_millis(250);

/// Watch a running server until it stops or Ryter stops it, and mark it
/// down when it stops on its own: killed, crashed, or its output closed.
/// A call to it would say so too, but only when the model next made one.
fn watch(live: &LiveServer, board: Board) {
    let name = live.name.clone();
    let child = live.child.clone();
    let closing = live.closing.clone();
    let stdout_done = live.stdout_done.clone();
    let stderr = live.stderr.clone();
    let stderr_done = live.stderr_done.clone();
    let stopped_for = live.stopped_for.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(WATCH_EVERY);
            if closing.load(Ordering::Acquire) {
                return;
            }
            let exited = child
                .lock()
                .ok()
                .and_then(|mut c| c.try_wait().ok())
                .flatten();
            if exited.is_none() && !stdout_done.load(Ordering::Acquire) {
                continue;
            }
            let reason = match stopped_for.lock().ok().and_then(|s| s.clone()) {
                Some(why) => why,
                None => {
                    let status = exited.or_else(|| {
                        // Its output closed: give it a moment to finish
                        // exiting, so the reason has its status.
                        let until = Instant::now() + Duration::from_millis(500);
                        loop {
                            let s = child
                                .lock()
                                .ok()
                                .and_then(|mut c| c.try_wait().ok())
                                .flatten();
                            if s.is_some() || Instant::now() >= until {
                                break s;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    });
                    match status {
                        Some(s) => exit_words(Some(s), &last_said(&stderr, &stderr_done)),
                        None => "it closed its output".into(),
                    }
                }
            };
            if closing.load(Ordering::Acquire) {
                return;
            }
            board.fell(&name, reason);
            return;
        }
    });
}

/// The last line a server wrote to stderr, once its stderr ended or half a
/// second passed: it says why it stopped ("token expired").
fn last_said(stderr: &Mutex<VecDeque<u8>>, done: &AtomicBool) -> String {
    let until = Instant::now() + Duration::from_millis(500);
    while Instant::now() < until && !done.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let tail = stderr
        .lock()
        .map(|t| String::from_utf8_lossy(&t.iter().copied().collect::<Vec<u8>>()).into_owned())
        .unwrap_or_default();
    let tail = tail.trim();
    tail.lines().last().unwrap_or(tail).to_string()
}

/// `exited (exit status: 2): token expired`.
fn exit_words(status: Option<std::process::ExitStatus>, said: &str) -> String {
    let status = status.map(|s| format!(" ({s})")).unwrap_or_default();
    if said.is_empty() {
        format!("exited{status}")
    } else {
        format!("exited{status}: {said}")
    }
}

impl McpHub {
    /// Tools whose key or description has every word of `query`
    /// (case-insensitive). A whole-phrase match found nothing for
    /// "simulated logging" when the tool was `toggle-simulated-logging`.
    pub fn search(&self, query: &str) -> Vec<&RemoteTool> {
        let words: Vec<String> = query
            .split(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        self.tools
            .iter()
            .filter(|t| {
                let hay = format!("{} {}", t.key, t.description).to_ascii_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    }

    /// The tool behind `server__tool` and the server that runs it, so the
    /// call can be made without holding the hub.
    pub fn route(&self, key: &str) -> Result<(RemoteTool, Arc<Mutex<LiveServer>>)> {
        let tool = self
            .tools
            .iter()
            .find(|t| t.key == key)
            .cloned()
            .ok_or_else(|| Error::Mcp(format!("unknown MCP tool {key}; search_tool lists them")))?;
        let server =
            self.servers.get(&tool.server).cloned().ok_or_else(|| {
                Error::Mcp(format!("MCP server {} is not connected", tool.server))
            })?;
        Ok((tool, server))
    }

    /// Call `server__tool` with JSON arguments.
    pub fn call(&self, key: &str, arguments: Value) -> Result<String> {
        let (tool, server) = self.route(key)?;
        call_tool(&server, &tool, arguments, None)
    }
}

/// Run `tool` on `server`, until it answers, its timeout, or `cancel`.
/// Its text only: an image it returned is a line, `[image omitted: 12 KB]`.
pub fn call_tool(
    server: &Mutex<LiveServer>,
    tool: &RemoteTool,
    arguments: Value,
    cancel: Option<&Cancel>,
) -> Result<String> {
    let (mut text, parts) = call_tool_parts(server, tool, arguments, cancel)?;
    for part in &parts {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&crate::media::not_taken(part));
    }
    Ok(text)
}

/// [`call_tool`], with the images the tool returned as parts
/// ([`crate::media::Part`]) beside its text. MCP's `image` content blocks
/// (`data` base64 and `mimeType`) are taken; an image that can't be one (a
/// kind Ryter doesn't send, or over the size limit) is a line in the text.
pub fn call_tool_parts(
    server: &Mutex<LiveServer>,
    tool: &RemoteTool,
    arguments: Value,
    cancel: Option<&Cancel>,
) -> Result<(String, Vec<crate::media::Part>)> {
    let mut live = server
        .lock()
        .map_err(|_| Error::Mcp(format!("MCP server {} failed mid-call", tool.server)))?;
    let timeout = live.timeout;
    let result = live.request(
        "tools/call",
        Some(json!({ "name": tool.name, "arguments": arguments })),
        timeout,
        cancel,
    )?;
    let mut parts = Vec::new();
    let text = match result.get("content").and_then(Value::as_array) {
        Some(arr) => arr
            .iter()
            .filter_map(|c| {
                if c.get("type").and_then(Value::as_str) == Some("image") {
                    let data = c.get("data").and_then(Value::as_str).unwrap_or("");
                    let kind = c.get("mimeType").and_then(Value::as_str).unwrap_or("?");
                    return match crate::media::from_base64("", kind, data) {
                        Ok(part) => {
                            parts.push(part);
                            None
                        }
                        Err(why) => Some(format!("[image not sent: {why}]")),
                    };
                }
                c.get("text").and_then(Value::as_str).map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        None => result.to_string(),
    };
    // The tool ran and failed: the model should see it as a failure.
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(Error::Mcp(format!("{} failed: {text}", tool.key)));
    }
    Ok((text, parts))
}

impl LiveServer {
    fn send(&mut self, msg: &impl serde::Serialize) -> Result<()> {
        let mut line = serde_json::to_string(msg).map_err(|e| Error::Io(e.to_string()))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|_| self.gone())
    }

    /// The server's stdout closed: say so, with what it last wrote to stderr.
    fn gone(&mut self) -> Error {
        // Its stdout closing can reach us before the reader has the last of
        // its stderr, which says why it stopped ("token expired"). Give the
        // reader a moment to finish; a server that closed stdout but lives on
        // doesn't hold the error up for long.
        let exited = || {
            self.child
                .lock()
                .ok()
                .and_then(|mut c| c.try_wait().ok())
                .flatten()
        };
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until
            && !(self.stderr_done.load(Ordering::Acquire) && exited().is_some())
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let words = exit_words(exited(), &last_said(&self.stderr, &self.stderr_done));
        Error::Mcp(format!(
            "MCP server {} {words}. `/mcp` reconnects it.",
            self.name
        ))
    }

    /// Send a request and wait for the reply with its id. Notifications and
    /// replies to earlier, abandoned requests are skipped; requests from the
    /// server are answered, since some servers wait on them.
    fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&RpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(id)),
            method: method.into(),
            params,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_some_and(Cancel::is_cancelled) {
                self.abandon(id, "cancelled");
                return Err(Error::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.abandon(id, "timed out");
                return Err(Error::Mcp(format!(
                    "MCP server {} didn't answer {method} within {}s. If it needs \
                     longer, set `timeout_secs` under [servers.{}] in ~/.ryter/mcp.toml.",
                    self.name,
                    timeout.as_secs(),
                    self.name,
                )));
            }
            let line = match self
                .lines
                .recv_timeout(left.min(Duration::from_millis(100)))
            {
                Ok(Frame::Line(l)) => l,
                // Nothing after it can be read as a message, and the server
                // is left writing to a pipe nobody reads.
                Ok(Frame::TooLong) => {
                    let why = format!(
                        "it sent a line over {} MiB, so it was stopped",
                        MAX_LINE / (1024 * 1024)
                    );
                    if let Ok(mut s) = self.stopped_for.lock() {
                        *s = Some(why.clone());
                    }
                    if let Ok(mut c) = self.child.lock() {
                        let _ = c.kill();
                    }
                    return Err(Error::Mcp(format!(
                        "MCP server {}: {why}. `/mcp` reconnects it.",
                        self.name,
                    )));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(self.gone()),
            };
            // Servers that log to stdout break the protocol; skip their noise.
            let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if let Some(m) = msg.get("method").and_then(Value::as_str) {
                if let Some(rid) = msg.get("id") {
                    let reply = if m == "ping" {
                        RpcResponse::ok(rid.clone(), json!({}))
                    } else {
                        RpcResponse::err(rid.clone(), -32601, format!("ryter doesn't support {m}"))
                    };
                    self.send(&reply)?;
                }
                continue;
            }
            if msg.get("id") != Some(&json!(id)) {
                continue;
            }
            let resp: RpcResponse = serde_json::from_value(msg).map_err(|e| {
                Error::Mcp(format!("MCP server {} sent a bad reply: {e}", self.name))
            })?;
            if let Some(err) = resp.error {
                return Err(Error::Mcp(format!(
                    "MCP server {} refused {method}: {} ({})",
                    self.name, err.message, err.code
                )));
            }
            return Ok(resp.result.unwrap_or(json!({})));
        }
    }

    /// Tell the server Ryter stopped waiting on `id`. Its late reply, if any,
    /// is skipped by the id check.
    fn abandon(&mut self, id: i64, reason: &str) {
        let _ = self.send(&RpcRequest {
            jsonrpc: "2.0".into(),
            id: None,
            method: "notifications/cancelled".into(),
            params: Some(json!({ "requestId": id, "reason": reason })),
        });
    }
}

/// `duration: number`, `steps?: number` from a tool's JSON Schema. Without
/// them the model could only guess a tool's arguments.
fn arg_list(schema: Option<&Value>) -> Vec<String> {
    let Some(props) = schema
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let required: Vec<&str> = schema
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    props
        .iter()
        .map(|(name, p)| {
            let ty = p.get("type").and_then(Value::as_str).unwrap_or("any");
            let opt = if required.contains(&name.as_str()) {
                ""
            } else {
                "?"
            };
            format!("{name}{opt}: {ty}")
        })
        .collect()
}

/// Format search_tool output.
pub fn search_tools(hub: &McpHub, query: &str) -> String {
    let hits = hub.search(query);
    if hits.is_empty() {
        return "no MCP tools matched".into();
    }
    hits.iter()
        .map(|t| {
            if t.args.is_empty() {
                format!("{} — {}", t.key, t.description)
            } else {
                format!(
                    "{} — {}\n  arguments: {}",
                    t.key,
                    t.description,
                    t.args.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Call use_tool.
pub fn use_tool(hub: &McpHub, key: &str, arguments: Value) -> Result<String> {
    hub.call(key, arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server scripted in `sh`: it prints `out` (one JSON message per
    /// line, `SLEEP n` to pause) and copies what Ryter sends to `seen`.
    fn server(dir: &std::path::Path, out: &[&str], timeout_secs: Option<u64>) -> McpServerConfig {
        let seen = dir.join("seen");
        // A background job's stdin is /dev/null unless it is handed another fd.
        let mut script = format!("exec 3<&0\ncat <&3 > '{}' &\n", seen.display());
        for l in out {
            match l.strip_prefix("SLEEP ") {
                Some(n) => script.push_str(&format!("sleep {n}\n")),
                None => script.push_str(&format!("printf '%s\\n' '{l}'\n")),
            }
        }
        script.push_str("sleep 30\n");
        McpServerConfig {
            command: "sh".into(),
            args: vec!["-c".into(), script],
            enabled: true,
            env: BTreeMap::new(),
            timeout_secs,
        }
    }

    const INIT: &str =
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{}}}"#;
    const LIST: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"says it back","inputSchema":{"type":"object","properties":{"message":{"type":"string"},"loud":{"type":"boolean"}},"required":["message"]}}]}}"#;

    fn hub(out: &[&str], timeout_secs: Option<u64>) -> (tempfile::TempDir, McpHub) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = server(dir.path(), out, timeout_secs);
        let hub = McpHub::connect(&[("fake".to_string(), cfg)].into()).unwrap();
        assert_eq!(
            hub.state("fake"),
            Some(McpServerState::Up { tools: 1 }),
            "{:?}",
            hub.status()
        );
        (dir, hub)
    }

    /// A reply is the message with the request's id: log lines,
    /// notifications, a stale reply, and a server's own request come first.
    #[test]
    fn the_reply_is_the_one_with_the_request_id() {
        let (dir, hub) = hub(
            &[
                "starting up...",
                INIT,
                r#"{"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":"ready"}}"#,
                LIST,
                r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1}}"#,
                r#"{"jsonrpc":"2.0","id":99,"result":{"content":[{"type":"text","text":"stale"}]}}"#,
                r#"{"jsonrpc":"2.0","id":"s1","method":"ping"}"#,
                r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"hello"}]}}"#,
            ],
            None,
        );
        assert_eq!(use_tool(&hub, "fake__echo", json!({})).unwrap(), "hello");
        assert_eq!(
            search_tools(&hub, "echo"),
            "fake__echo — says it back\n  arguments: loud?: boolean, message: string"
        );
        // The ping was answered (the script's `cat` may lag a moment).
        let answered = r#""id":"s1","result":{}"#;
        let mut seen = String::new();
        for _ in 0..40 {
            seen = std::fs::read_to_string(dir.path().join("seen")).unwrap_or_default();
            if seen.contains(answered) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(seen.contains(answered), "{seen}");
    }

    /// A server that never answers used to hang the turn for good.
    #[test]
    fn a_silent_server_times_out() {
        let (_dir, hub) = hub(&[INIT, LIST], Some(1));
        let t = Instant::now();
        let err = use_tool(&hub, "fake__echo", json!({})).unwrap_err();
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(
            err.to_string()
                .contains("didn't answer tools/call within 1s"),
            "{err}"
        );
        assert!(
            err.to_string()
                .contains("[servers.fake] in ~/.ryter/mcp.toml"),
            "{err}"
        );
    }

    #[test]
    fn cancel_stops_the_wait() {
        let (_dir, hub) = hub(&[INIT, LIST], None);
        let (tool, server) = hub.route("fake__echo").unwrap();
        let cancel = Cancel::new();
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            c.cancel();
        });
        let t = Instant::now();
        let err = call_tool(&server, &tool, json!({}), Some(&cancel)).unwrap_err();
        assert!(matches!(err, Error::Cancelled), "{err}");
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    /// A server scripted in `sh` that answers `initialize` and `tools/list`,
    /// then runs `then`.
    fn scripted(then: &str) -> McpServerConfig {
        let answer = |line: &str| format!("printf '%s\\n' '{line}'\n");
        let script = format!("{}{}{then}\nsleep 30\n", answer(INIT), answer(LIST));
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = server(dir.path(), &[], None);
        cfg.args[1] = script;
        cfg
    }

    #[test]
    fn a_line_past_the_ceiling_stops_the_server_and_says_so() {
        let cfg = scripted("head -c 2000000 /dev/zero | tr '\\0' x");
        let hub = McpHub::connect(&[("fake".to_string(), cfg)].into()).unwrap();
        let err = use_tool(&hub, "fake__echo", json!({})).unwrap_err();
        assert!(err.to_string().contains("a line over 1 MiB"), "{err}");
    }

    /// More lines than the queue holds, then the reply: the wait drains them.
    #[test]
    fn a_reply_comes_through_a_flood_of_stdout() {
        let reply =
            r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"hello"}]}}"#;
        let cfg = scripted(&format!(
            "i=0; while [ $i -lt 2000 ]; do echo noise; i=$((i+1)); done; printf '%s\\n' '{reply}'"
        ));
        let hub = McpHub::connect(&[("fake".to_string(), cfg)].into()).unwrap();
        assert_eq!(use_tool(&hub, "fake__echo", json!({})).unwrap(), "hello");
    }

    #[test]
    fn a_server_that_exits_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = server(dir.path(), &[INIT, LIST], None);
        cfg.args[1] = format!(
            "printf '%s\\n%s\\n' '{INIT}' '{LIST}'; read _; read _; read _; echo 'token expired' >&2; exit 2"
        );
        let hub = McpHub::connect(&[("fake".to_string(), cfg)].into()).unwrap();
        let err = use_tool(&hub, "fake__echo", json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("MCP server fake exited"), "{err}");
        assert!(err.contains("token expired"), "{err}");
    }

    /// The reason a server gives on its way out reaches the error even
    /// when it writes it after its stdout has closed. CI caught the reader
    /// behind the exit, and the reason was lost.
    #[test]
    fn a_server_that_exits_is_heard_to_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = server(dir.path(), &[INIT, LIST], None);
        cfg.args[1] = format!(
            "printf '%s\\n%s\\n' '{INIT}' '{LIST}'; read _; read _; read _; exec 1>&-; \
             sleep 0.2; echo 'token expired' >&2; exit 2"
        );
        let hub = McpHub::connect(&[("fake".to_string(), cfg)].into()).unwrap();
        let err = use_tool(&hub, "fake__echo", json!({}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("exited (exit status: 2): token expired"),
            "{err}"
        );
    }

    /// `isError` is the tool failing, not a result.
    #[test]
    fn a_tool_error_is_an_error() {
        let (_dir, hub) = hub(
            &[
                INIT,
                LIST,
                r#"{"jsonrpc":"2.0","id":3,"result":{"isError":true,"content":[{"type":"text","text":"no such repo"}]}}"#,
            ],
            None,
        );
        let err = use_tool(&hub, "fake__echo", json!({}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("no such repo"), "{err}");
    }

    /// An MCP `image` block comes through as an image part, beside the
    /// text; where only text is wanted, it is a line saying its size.
    #[test]
    fn an_image_block_is_passed_through_as_an_image() {
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(crate::media::SAMPLE_PNG);
        let reply = format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"content":[{{"type":"text","text":"the page"}},{{"type":"image","data":"{data}","mimeType":"image/png"}},{{"type":"image","data":"bm90IGFuIGltYWdl","mimeType":"image/bmp"}}]}}}}"#
        );
        let (_dir, hub) = hub(&[INIT, LIST, &reply], None);
        let (tool, server) = hub.route("fake__echo").unwrap();
        let (text, parts) = call_tool_parts(&server, &tool, json!({}), None).unwrap();
        assert_eq!(
            text,
            "the page\n[image not sent: an image of type image/bmp, which isn't sent (1 KB)]"
        );
        let [crate::media::Part::Image(m)] = parts.as_slice() else {
            panic!("{parts:?}");
        };
        assert_eq!((m.media_type.as_str(), m.width), ("image/png", Some(1)));
        assert_eq!(
            crate::media::not_taken(&parts[0]),
            "[image omitted: 1 KB]",
            "what a model without vision is sent"
        );
    }

    /// Wait for a status where `fake` is in `want`'s state, skipping the
    /// ones before it.
    fn wait_for(
        rx: &std::sync::mpsc::Receiver<Vec<McpServerStatus>>,
        want: impl Fn(&McpServerState) -> bool,
    ) -> McpServerState {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let list = rx.recv_timeout(left).expect("a status in time");
            if let Some(s) = list.iter().find(|s| s.name == "fake") {
                assert_eq!(s.text, s.state.text());
                if want(&s.state) {
                    return s.state.clone();
                }
            }
        }
    }

    /// Kill a server mid-session: it is told down with why, without a call
    /// to it, and reconnect brings it back with its tools (#217).
    #[test]
    fn a_killed_server_is_told_down_and_reconnect_brings_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = server(dir.path(), &[INIT, LIST], None);
        let (tx, rx) = std::sync::mpsc::channel();
        let sink: StatusSink = Arc::new(move |s| {
            let _ = tx.send(s);
        });
        let hub = McpHub::connect_watched(&[("fake".to_string(), cfg.clone())].into(), Some(sink))
            .unwrap();
        wait_for(&rx, |s| *s == McpServerState::Connecting);
        wait_for(&rx, |s| *s == McpServerState::Up { tools: 1 });
        let pid = hub.pid("fake").unwrap();
        // `kill` as the shell's builtin: nothing installed beyond the `sh`
        // these servers run in.
        let killed = Command::new("sh")
            .args(["-c", &format!("kill -9 {pid}")])
            .status()
            .unwrap();
        assert!(killed.success());
        let down = wait_for(&rx, |s| matches!(s, McpServerState::Down { .. }));
        let McpServerState::Down { reason } = &down else {
            unreachable!()
        };
        assert!(reason.starts_with("exited ("), "{reason}");
        assert!(down.text().starts_with("down: exited"), "{}", down.text());
        assert_eq!(mcp_summary(&hub.status()).as_deref(), Some("0/1 up"));

        let hub = Mutex::new(hub);
        McpHub::reconnect(&hub, "fake", Some(&cfg));
        wait_for(&rx, |s| *s == McpServerState::Connecting);
        wait_for(&rx, |s| *s == McpServerState::Up { tools: 1 });
        let h = hub.lock().unwrap();
        assert_ne!(h.pid("fake"), Some(pid));
        assert_eq!(h.search("echo").len(), 1, "its tools are listed once");
        assert!(h.route("fake__echo").is_ok());
        assert_eq!(mcp_summary(&h.status()).as_deref(), Some("1/1 up"));
        drop(h);

        // Ryter stopping its servers is no news: no `down` follows.
        drop(hub);
        std::thread::sleep(WATCH_EVERY * 3);
        while let Ok(list) = rx.try_recv() {
            assert!(
                list.iter()
                    .all(|s| !matches!(s.state, McpServerState::Down { .. })),
                "{list:?}"
            );
        }
    }

    #[test]
    fn reconnect_without_a_config_drops_the_server() {
        let (_dir, hub) = hub(&[INIT, LIST], None);
        let hub = Mutex::new(hub);
        McpHub::reconnect(&hub, "fake", None);
        let h = hub.lock().unwrap();
        assert!(h.status().is_empty());
        assert!(h.search("echo").is_empty());
        assert_eq!(mcp_summary(&h.status()), None);
    }

    #[test]
    fn a_server_that_cannot_start_is_down_with_why() {
        let cfg = McpServerConfig {
            command: "/nonexistent/ryter-test-mcp".into(),
            args: Vec::new(),
            enabled: true,
            env: BTreeMap::new(),
            timeout_secs: None,
        };
        let off = McpServerConfig {
            enabled: false,
            ..cfg.clone()
        };
        let hub =
            McpHub::connect(&[("fake".to_string(), cfg), ("off".to_string(), off)].into()).unwrap();
        assert!(matches!(
            hub.state("fake"),
            Some(McpServerState::Down { .. })
        ));
        assert_eq!(hub.state("off"), Some(McpServerState::Disabled));
        assert_eq!(mcp_summary(&hub.status()).as_deref(), Some("0/1 up"));
        assert_eq!(McpServerState::Up { tools: 1 }.text(), "up · 1 tool");
        assert_eq!(McpServerState::Up { tools: 3 }.text(), "up · 3 tools");
    }

    #[test]
    fn the_status_reads_as_json_for_the_window() {
        let s = McpServerStatus::new("gh", McpServerState::Up { tools: 2 });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(
            v,
            json!({"name": "gh", "state": "up", "tools": 2, "text": "up · 2 tools"})
        );
        assert_eq!(serde_json::from_value::<McpServerStatus>(v).unwrap(), s);
    }

    #[test]
    fn search_matches_every_word_anywhere() {
        let mut hub = McpHub::new();
        hub.tools.push(RemoteTool {
            key: "everything__toggle-simulated-logging".into(),
            server: "everything".into(),
            name: "toggle-simulated-logging".into(),
            description: "Toggles simulated, random-leveled logging on or off.".into(),
            args: Vec::new(),
        });
        for q in [
            "simulated logging",
            "everything logging",
            "Toggle",
            "logging-toggle",
        ] {
            assert_eq!(hub.search(q).len(), 1, "{q}");
        }
        assert!(hub.search("simulated weather").is_empty());
    }
}
