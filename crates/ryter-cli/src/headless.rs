//! `ryter -p`: what it reads for its prompt, what it says at the end of
//! `--json`, and the exit code it ends with.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use ryter_core::StopReason;
use ryter_core::stop;
use serde::Serialize;
use serde_json::Value;

/// The `schema` every `--json` line carries: what its fields are. A change
/// to them is an addition; one that is not raises this.
pub const EVENT_SCHEMA: u32 = 1;

/// The most a prompt read from stdin or a file, or piped input, may be.
pub const MAX_INPUT: usize = 1 << 20;

/// How long piped context may go quiet, with the pipe still open, before
/// the run goes on with what came. A caller that hands `ryter -p "…"` a
/// pipe it never writes to or closes (`subprocess.Popen(…,
/// stdin=PIPE)`) waits this long, not forever.
pub const PIPE_QUIET: Duration = Duration::from_secs(10);

/// How long `-p -`'s prompt may go quiet on stdin, with the pipe still
/// open, before the run is refused: longer than [`PIPE_QUIET`], since the
/// prompt is the whole of what the run is for, but not forever.
pub const PROMPT_QUIET: Duration = Duration::from_secs(60);

/// Where the prompt came from and what was piped beside it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Input {
    /// The prompt.
    pub prompt: String,
    /// What was piped into stdin, when the prompt came from elsewhere.
    pub piped: Option<String>,
    /// The pipe was still open when it went quiet for [`PIPE_QUIET`], so
    /// `piped` is what had come by then.
    pub piped_quiet: bool,
}

/// Where stdin is read from: something that can say whether there is
/// anything to read yet.
pub trait Source: Read {
    /// Whether something to read, or the end, comes within `within`.
    fn ready(&mut self, within: Duration) -> bool;
}

impl Source for &[u8] {
    fn ready(&mut self, _within: Duration) -> bool {
        true
    }
}

/// This process's stdin, read straight from its descriptor so nothing
/// waits in a buffer the descriptor's readiness doesn't show.
#[cfg(unix)]
pub struct StdinSource(Option<std::fs::File>);

#[cfg(unix)]
impl StdinSource {
    pub fn here() -> Self {
        use std::os::fd::AsFd;
        Self(
            std::io::stdin()
                .as_fd()
                .try_clone_to_owned()
                .ok()
                .map(std::fs::File::from),
        )
    }
}

#[cfg(unix)]
impl Read for StdinSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.0 {
            Some(f) => f.read(buf),
            None => Ok(0),
        }
    }
}

#[cfg(unix)]
impl Source for StdinSource {
    fn ready(&mut self, within: Duration) -> bool {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let Some(f) = &self.0 else {
            return true;
        };
        let deadline = std::time::Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let ts = Timespec {
                tv_sec: left.as_secs().try_into().unwrap_or(i64::MAX),
                tv_nsec: left.subsec_nanos().into(),
            };
            let mut fds = [PollFd::new(f, PollFlags::IN)];
            match poll(&mut fds, Some(&ts)) {
                Ok(0) => return false,
                Ok(_) => return true,
                Err(rustix::io::Errno::INTR) if !left.is_zero() => continue,
                // Can't wait on it: read, as before.
                Err(_) => return true,
            }
        }
    }
}

/// Off Unix, a descriptor can't be polled: this process's stdin is read on
/// a helper thread, and its chunks wait on a channel the run reads with a
/// timeout, so `-p -`'s quiet holds there too.
#[cfg(not(unix))]
pub struct StdinSource(Threaded);

#[cfg(not(unix))]
impl StdinSource {
    pub fn here() -> Self {
        Self(Threaded::spawn(std::io::stdin()))
    }
}

#[cfg(not(unix))]
impl Read for StdinSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(not(unix))]
impl Source for StdinSource {
    fn ready(&mut self, within: Duration) -> bool {
        self.0.ready(within)
    }
}

/// A reader read on a thread of its own: [`Source::ready`] waits on its
/// channel for at most `within`. Nothing is read until it is asked for,
/// and the thread is left blocked, not joined, when the run goes on
/// without the rest. Unix polls the descriptor instead; tests use it there.
#[cfg(any(not(unix), test))]
pub struct Threaded {
    rx: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    /// A chunk taken off the channel and not yet read all through.
    held: Vec<u8>,
    /// The reader ended (or failed, said once at the next read).
    ended: bool,
    failed: Option<std::io::Error>,
}

#[cfg(any(not(unix), test))]
impl Threaded {
    pub fn spawn<R: Read + Send + 'static>(mut r: R) -> Self {
        // One chunk at a time: the thread reads the next only once this
        // one is taken, so nothing more is read than the run asks for.
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        std::thread::spawn(move || {
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let got = match r.read(&mut chunk) {
                    Ok(n) => Ok(chunk[..n].to_vec()),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => Err(e),
                };
                let last = !matches!(&got, Ok(c) if !c.is_empty());
                if tx.send(got).is_err() || last {
                    return;
                }
            }
        });
        Self {
            rx,
            held: Vec::new(),
            ended: false,
            failed: None,
        }
    }

    fn take(&mut self, got: std::io::Result<Vec<u8>>) {
        match got {
            Ok(c) if c.is_empty() => self.ended = true,
            Ok(c) => self.held = c,
            Err(e) => {
                self.ended = true;
                self.failed = Some(e);
            }
        }
    }
}

#[cfg(any(not(unix), test))]
impl Read for Threaded {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.held.is_empty() && !self.ended {
            match self.rx.recv() {
                Ok(got) => self.take(got),
                Err(_) => self.ended = true,
            }
        }
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        let n = self.held.len().min(buf.len());
        buf[..n].copy_from_slice(&self.held[..n]);
        self.held.drain(..n);
        Ok(n)
    }
}

#[cfg(any(not(unix), test))]
impl Source for Threaded {
    fn ready(&mut self, within: Duration) -> bool {
        if !self.held.is_empty() || self.ended {
            return true;
        }
        match self.rx.recv_timeout(within) {
            Ok(got) => {
                self.take(got);
                true
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                self.ended = true;
                true
            }
        }
    }
}

/// How stdin is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdin {
    /// A terminal: nothing is piped.
    Terminal,
    /// A pipe or a file: read to its end.
    Piped,
    /// Closed, `/dev/null`, a socket or anything else: not read, so a
    /// caller that leaves stdin open doesn't hang the run.
    Other,
}

impl Stdin {
    /// This process's.
    pub fn here() -> Self {
        use std::io::IsTerminal;
        if std::io::stdin().is_terminal() {
            return Self::Terminal;
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsFd;
            use std::os::unix::fs::FileTypeExt;
            let Ok(fd) = std::io::stdin().as_fd().try_clone_to_owned() else {
                return Self::Other;
            };
            match std::fs::File::from(fd).metadata() {
                Ok(m) if m.file_type().is_fifo() || m.is_file() => Self::Piped,
                _ => Self::Other,
            }
        }
        // Off Unix a pipe can't be told from a handle left open that
        // nobody writes to, and can't be waited on: piped context is left
        // unread there. `-p -` still reads it, through [`StdinSource`].
        #[cfg(not(unix))]
        {
            Self::Other
        }
    }
}

/// Read `r` to its end, at most [`MAX_INPUT`] bytes, as text.
fn read_capped(r: &mut dyn Read, what: &str) -> Result<String, String> {
    let mut buf = Vec::new();
    r.take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{what}: {e}"))?;
    if buf.len() > MAX_INPUT {
        return Err(format!(
            "{what} is over {} KB; give the model a path to read instead",
            MAX_INPUT / 1024
        ));
    }
    String::from_utf8(buf).map_err(|_| format!("{what} is not UTF-8 text"))
}

/// Piped context: read to its end, at most [`MAX_INPUT`] bytes, unless the
/// pipe goes quiet for `quiet` while still open. Then what came is what
/// there is, and the second value says so.
fn read_quiet(src: &mut dyn Source, what: &str, quiet: Duration) -> Result<(String, bool), String> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut went_quiet = false;
    while buf.len() <= MAX_INPUT {
        if !src.ready(quiet) {
            went_quiet = true;
            break;
        }
        match src.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("{what}: {e}")),
        }
    }
    if buf.len() > MAX_INPUT {
        return Err(format!(
            "{what} is over {} KB; give the model a path to read instead",
            MAX_INPUT / 1024
        ));
    }
    let text = String::from_utf8(buf).map_err(|_| format!("{what} is not UTF-8 text"))?;
    Ok((text, went_quiet))
}

/// The prompt, from `-p <text>`, `-p -` (stdin) or `--prompt-file`, and
/// what was piped beside a prompt given another way.
/// `--no-stdin` leaves stdin unread; otherwise piped context that goes
/// quiet for `quiet` with its pipe still open is taken as it stands. A
/// prompt read with `-p -` that goes quiet for `prompt_quiet` with its pipe
/// still open is refused, since half a prompt isn't one.
pub fn read_prompt(
    arg: Option<&str>,
    file: Option<&Path>,
    stdin: Stdin,
    no_stdin: bool,
    input: &mut dyn Source,
    quiet: Duration,
    prompt_quiet: Duration,
) -> Result<Input, String> {
    let prompt = match (arg, file) {
        (Some(_), Some(_)) => {
            return Err("give the prompt with -p or with --prompt-file, not both".into());
        }
        (Some("-"), None) => {
            if no_stdin {
                return Err("-p - reads the prompt from stdin, and --no-stdin says not to".into());
            }
            if stdin == Stdin::Terminal {
                return Err(
                    "-p - reads the prompt from stdin, and stdin is a terminal: pipe it in \
                     (`git diff | ryter -p -`), or give it after -p"
                        .into(),
                );
            }
            let (text, went_quiet) = read_quiet(input, "the prompt on stdin", prompt_quiet)?;
            if went_quiet {
                return Err(format!(
                    "-p -: stdin stayed open with nothing new for {}s, so the prompt never \
                     ended; close the pipe when the prompt is written (or give it after -p, or \
                     with --prompt-file)",
                    prompt_quiet.as_secs()
                ));
            }
            if text.trim().is_empty() {
                return Err("-p -: nothing came on stdin".into());
            }
            return Ok(Input {
                prompt: text,
                ..Default::default()
            });
        }
        (Some(text), None) => text.to_string(),
        (None, Some(path)) => {
            let mut f = std::fs::File::open(path)
                .map_err(|e| format!("--prompt-file {}: {e}", path.display()))?;
            let text = read_capped(&mut f, &format!("--prompt-file {}", path.display()))?;
            if text.trim().is_empty() {
                return Err(format!("--prompt-file {} is empty", path.display()));
            }
            text
        }
        (None, None) => return Err("missing -p/--prompt".into()),
    };
    let (piped, piped_quiet) = if stdin == Stdin::Piped && !no_stdin {
        let (text, quiet) = read_quiet(input, "the input on stdin", quiet)?;
        (Some(text).filter(|t| !t.trim().is_empty()), quiet)
    } else {
        (None, false)
    };
    Ok(Input {
        prompt,
        piped,
        piped_quiet,
    })
}

/// The prompt with what was piped in after it, as a block of its own that
/// says what it is. The fence is longer than any run of backticks inside.
pub fn with_piped(prompt: &str, piped: &str) -> String {
    let fence = "`".repeat(longest_ticks(piped).max(2) + 1);
    format!(
        "{prompt}\n\n[Piped input: what was piped into `ryter -p` on stdin]\n{fence}\n{}\n{fence}",
        piped.trim_end_matches('\n')
    )
}

fn longest_ticks(s: &str) -> usize {
    let (mut best, mut run) = (0, 0);
    for c in s.chars() {
        if c == '`' {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

/// What follows the prompt when the answer must match a schema.
pub fn with_schema(prompt: &str, schema: &Value) -> String {
    let pretty = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    format!(
        "{prompt}\n\n[Ryter: the answer's format] Your final answer must be one JSON value that \
         matches this JSON Schema, and nothing else: no words before or after it, no code \
         fence.\n{pretty}"
    )
}

/// What the model is told when its answer did not match.
pub fn schema_retry(problem: &str) -> String {
    format!(
        "[Ryter] Your answer does not match the JSON Schema given with the request: \
         {problem}. Reply again with only the JSON value, matching that schema. Do no more \
         work: answer from what you have."
    )
}

/// How a run ended, for its exit code and its `result` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The turn stopped this way (completed included).
    Stopped(StopReason),
    /// Something the run needed a person's yes for was refused: nobody was
    /// there to give it.
    Refused,
    /// The answer did not match `--output-schema` after one retry.
    SchemaMismatch,
    /// The run failed.
    Error,
}

impl Outcome {
    /// From the turn's stop, whether anything went unanswered, and whether
    /// the answer failed its schema. A stop by the user wins; then a
    /// question nobody could answer, which is likely why the work is not
    /// done, whatever the turn did after it; then how the turn stopped;
    /// then the schema.
    pub fn of(stop: &StopReason, unanswered: bool, schema_failed: bool) -> Self {
        match stop {
            StopReason::Cancelled => Self::Stopped(StopReason::Cancelled),
            _ if unanswered => Self::Refused,
            StopReason::Completed if schema_failed => Self::SchemaMismatch,
            other => Self::Stopped(other.clone()),
        }
    }

    /// The word for it in the `result` record.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Stopped(r) => r.key(),
            Self::Refused => "refused",
            Self::SchemaMismatch => "schema_mismatch",
            Self::Error => "error",
        }
    }

    /// The process's exit code.
    pub fn code(&self) -> u8 {
        match self {
            Self::Stopped(r) => r.exit_code(),
            Self::Refused => stop::EXIT_REFUSED,
            Self::SchemaMismatch => stop::EXIT_SCHEMA,
            Self::Error => stop::EXIT_ERROR,
        }
    }
}

/// What a run spent.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spend {
    /// This run's calls, those that could be priced.
    pub usd: f64,
    /// The session's total, earlier runs of it included; `None` when
    /// nothing in it could be priced.
    pub session_usd: Option<f64>,
    /// Some call could not be priced: the figures are a lower bound.
    pub unknown: bool,
}

/// The `result` record's body.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    /// How it ended: completed, round_cap, stuck, cut_off, cancelled,
    /// refused, schema_mismatch or error.
    pub reason: String,
    /// The exit code the process ends with.
    pub exit_code: u8,
    /// The model's final answer (its last reply's text).
    pub text: String,
    /// The answer as JSON, when `--output-schema` was given and it matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    /// What went wrong: the error, or what the answer got wrong of its schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The session's id, for `--resume`; `None` when the run failed before
    /// it had one.
    pub session: Option<String>,
    /// What it spent.
    pub spend: Spend,
    /// The project's files Ryter's edits changed this run.
    pub files_changed: Vec<String>,
    /// How the project's check (or a whole test run) came out this run:
    /// `passed`, `failed`, or `None` when none ran.
    pub check: Option<&'static str>,
    /// What needed a person's yes and was refused for want of one.
    pub unanswered: Vec<String>,
}

/// The closing line of `--json`: `{"kind":"result","schema":1,"result":{…}}`.
#[derive(Serialize)]
struct Record<'a> {
    kind: &'static str,
    schema: u32,
    result: &'a Summary,
}

/// [`Summary`] as the last `--json` line.
pub fn result_line(summary: &Summary) -> String {
    serde_json::to_string(&Record {
        kind: "result",
        schema: EVENT_SCHEMA,
        result: summary,
    })
    .unwrap_or_default()
}

/// One event as a `--json` line: as `events.jsonl` has it, `kind` first,
/// with the `schema` at its end.
pub fn event_line(ev: &ryter_core::AgentEvent) -> Option<String> {
    line_with_schema(ev)
}

/// `value` as one `--json` line with the line's `schema` last. An object
/// keeps its own fields in their order, and the `schema` is added beside
/// them, never spliced into its text. One that is not an object, or that
/// has a `schema` of its own, goes whole under `event`, so the line's
/// `schema` is never doubled or lost.
fn line_with_schema<T: Serialize>(value: &T) -> Option<String> {
    #[derive(Serialize)]
    struct Flat<'a, T: Serialize> {
        #[serde(flatten)]
        event: &'a T,
        schema: u32,
    }
    #[derive(Serialize)]
    struct Nested<'a> {
        kind: &'a str,
        event: &'a Value,
        schema: u32,
    }
    let as_value = serde_json::to_value(value).ok()?;
    match &as_value {
        Value::Object(fields) if !fields.contains_key("schema") => serde_json::to_string(&Flat {
            event: value,
            schema: EVENT_SCHEMA,
        })
        .ok(),
        other => serde_json::to_string(&Nested {
            kind: other.get("kind").and_then(Value::as_str).unwrap_or("event"),
            event: other,
            schema: EVENT_SCHEMA,
        })
        .ok(),
    }
}

/// The session allows `--allow-mcp` sets, each `server` or
/// `server:tool`: a server's tools, or one tool by name. A server the run's
/// MCP servers don't name is refused, with the ones it has, and so is one
/// they name but turn off (`enabled = false`). A server as a whole leaves
/// out the tools it marks destructive; naming one allows it.
pub fn mcp_allows(
    given: &[String],
    servers: &std::collections::BTreeMap<String, ryter_core::config::McpServerConfig>,
) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    for g in given {
        let (server, tool) = match g.split_once(':') {
            Some((s, t)) => (s.trim(), Some(t.trim())),
            None => (g.trim(), None),
        };
        if server.is_empty() || tool.is_some_and(str::is_empty) {
            return Err(format!(
                "--allow-mcp {g:?}: name a server, or a server and one of its tools \
                 (github, github:create_issue)"
            ));
        }
        if servers.get(server).is_some_and(|s| !s.enabled) {
            return Err(format!(
                "--allow-mcp {g}: the MCP server {server} is disabled (enabled = false), so \
                 this run doesn't connect it. Turn it on in mcp.toml, or drop the flag"
            ));
        }
        if !servers.contains_key(server) {
            let have = servers.keys().cloned().collect::<Vec<_>>().join(", ");
            return Err(format!(
                "--allow-mcp {g}: this run has no MCP server called {server} ({})",
                if have.is_empty() {
                    "it has none".to_string()
                } else {
                    format!("it has {have}")
                }
            ));
        }
        keys.push(match tool {
            Some(t) => ryter_core::tools::mcp_allow_key(&format!("{server}__{t}")),
            None => ryter_core::tools::mcp_server_allow_key(server),
        });
    }
    Ok(keys)
}

/// A check's outcome as the record says it.
pub fn check_word(check: Option<bool>) -> Option<&'static str> {
    check.map(|ok| if ok { "passed" } else { "failed" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        arg: Option<&str>,
        file: Option<&Path>,
        stdin: Stdin,
        input: &str,
    ) -> Result<Input, String> {
        read_prompt(
            arg,
            file,
            stdin,
            false,
            &mut input.as_bytes(),
            PIPE_QUIET,
            PROMPT_QUIET,
        )
    }

    /// A pipe that gives its chunks, then stays open with nothing more.
    struct OpenPipe(Vec<&'static str>);

    impl Read for OpenPipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(c) = self.0.first().copied() else {
                panic!("read past the quiet: this would have hung");
            };
            self.0.remove(0);
            buf[..c.len()].copy_from_slice(c.as_bytes());
            Ok(c.len())
        }
    }

    impl Source for OpenPipe {
        fn ready(&mut self, _within: Duration) -> bool {
            !self.0.is_empty()
        }
    }

    /// `-p -` on a real pipe whose writer stays open: refused after the
    /// (here short) quiet, not waited on forever.
    #[cfg(unix)]
    #[test]
    fn a_prompt_on_a_pipe_held_open_is_refused_after_the_quiet() {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"half a prompt").unwrap();
        let fd: std::os::fd::OwnedFd = reader.into();
        let mut src = StdinSource(Some(std::fs::File::from(fd)));
        let started = std::time::Instant::now();
        let err = read_prompt(
            Some("-"),
            None,
            Stdin::Piped,
            false,
            &mut src,
            Duration::from_millis(50),
            Duration::from_millis(50),
        )
        .unwrap_err();
        assert!(err.contains("stdin stayed open with nothing new"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(writer);
    }

    /// The source other systems read stdin through: `-p -` on a pipe held
    /// open is refused after the quiet, as on Unix, and one that closes is
    /// read whole.
    #[test]
    fn a_threaded_stdin_keeps_the_quiet() {
        use std::io::Write;
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"half a prompt").unwrap();
        let mut src = Threaded::spawn(reader);
        let started = std::time::Instant::now();
        let err = read_prompt(
            Some("-"),
            None,
            Stdin::Other,
            false,
            &mut src,
            Duration::from_millis(50),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(err.contains("stdin stayed open with nothing new"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(writer);

        let (reader, mut writer) = std::io::pipe().unwrap();
        let big = "x".repeat(200 * 1024);
        let sent = big.clone();
        let w = std::thread::spawn(move || {
            writer.write_all(b"review ").unwrap();
            writer.write_all(sent.as_bytes()).unwrap();
        });
        let got = read_prompt(
            Some("-"),
            None,
            Stdin::Other,
            false,
            &mut Threaded::spawn(reader),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .unwrap();
        w.join().unwrap();
        assert_eq!(got.prompt, format!("review {big}"));
        // Piped context beside a prompt is left unread when stdin is
        // `Other`, as it is off Unix: nothing waits on it.
        let (reader, _writer) = std::io::pipe().unwrap();
        let got = read_prompt(
            Some("fix it"),
            None,
            Stdin::Other,
            false,
            &mut Threaded::spawn(reader),
            Duration::from_secs(30),
            Duration::from_secs(30),
        )
        .unwrap();
        assert_eq!((got.piped, got.piped_quiet), (None, false));
    }

    #[test]
    fn a_pipe_left_open_is_not_waited_on_forever() {
        let ms = Duration::from_millis(1);
        // Nothing written, never closed: the run goes on without it.
        let got = read_prompt(
            Some("fix it"),
            None,
            Stdin::Piped,
            false,
            &mut OpenPipe(vec![]),
            ms,
            ms,
        )
        .unwrap();
        assert_eq!(got.prompt, "fix it");
        assert_eq!(got.piped, None);
        assert!(got.piped_quiet);
        // Some came, then quiet: what came goes with the prompt.
        let mut pipe = OpenPipe(vec!["diff --git a b\n", "+x\n"]);
        let got =
            read_prompt(Some("review"), None, Stdin::Piped, false, &mut pipe, ms, ms).unwrap();
        assert_eq!(got.piped.as_deref(), Some("diff --git a b\n+x\n"));
        assert!(got.piped_quiet);
        // --no-stdin leaves it alone, and refuses `-p -`.
        let got = read_prompt(
            Some("x"),
            None,
            Stdin::Piped,
            true,
            &mut OpenPipe(vec![]),
            ms,
            ms,
        )
        .unwrap();
        assert_eq!((got.piped, got.piped_quiet), (None, false));
        assert!(
            read_prompt(
                Some("-"),
                None,
                Stdin::Piped,
                true,
                &mut "do".as_bytes(),
                ms,
                ms
            )
            .is_err()
        );
        // `-p -` on a pipe held open is refused once it goes quiet for
        // the prompt's own wait, whether something came or not: half a
        // prompt isn't one.
        for chunks in [vec![], vec!["review this"]] {
            let err = read_prompt(
                Some("-"),
                None,
                Stdin::Piped,
                false,
                &mut OpenPipe(chunks),
                ms,
                ms,
            )
            .unwrap_err();
            assert!(
                err.starts_with("-p -: stdin stayed open with nothing new for")
                    && err.contains("close the pipe when the prompt is written"),
                "{err}"
            );
        }
        // One that closes is the prompt, read to its end.
        let got = read_prompt(
            Some("-"),
            None,
            Stdin::Piped,
            false,
            &mut "the whole prompt".as_bytes(),
            ms,
            ms,
        )
        .unwrap();
        assert_eq!(got.prompt, "the whole prompt");
        // A pipe that closes is read to its end, and not said to be quiet.
        let got = read(Some("x"), None, Stdin::Piped, "all of it").unwrap();
        assert_eq!(got.piped.as_deref(), Some("all of it"));
        assert!(!got.piped_quiet);
    }

    #[test]
    fn the_prompt_comes_from_the_flag_stdin_or_a_file() {
        assert_eq!(
            read(Some("fix it"), None, Stdin::Other, "ignored").unwrap(),
            Input {
                prompt: "fix it".into(),
                ..Default::default()
            }
        );
        let both = read(Some("review this"), None, Stdin::Piped, "diff --git a b\n").unwrap();
        assert_eq!(both.piped.as_deref(), Some("diff --git a b\n"));
        // Nothing piped is nothing added.
        assert_eq!(
            read(Some("x"), None, Stdin::Piped, " \n").unwrap().piped,
            None
        );
        let from_stdin = read(Some("-"), None, Stdin::Piped, "do this").unwrap();
        assert_eq!(from_stdin.prompt, "do this");
        assert_eq!(from_stdin.piped, None);
        assert!(read(Some("-"), None, Stdin::Terminal, "").is_err());
        assert!(read(Some("-"), None, Stdin::Piped, "  ").is_err());

        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("p.md");
        std::fs::write(&f, "from a file").unwrap();
        let got = read(None, Some(&f), Stdin::Piped, "context").unwrap();
        assert_eq!(got.prompt, "from a file");
        assert_eq!(got.piped.as_deref(), Some("context"));
        assert!(read(Some("x"), Some(&f), Stdin::Other, "").is_err());
        assert!(read(None, Some(&dir.path().join("none")), Stdin::Other, "").is_err());
        let big = "a".repeat(MAX_INPUT + 1);
        assert!(read(Some("-"), None, Stdin::Piped, &big).is_err());
    }

    #[test]
    fn piped_input_is_a_block_that_says_what_it_is() {
        let p = with_piped("review", "```rust\nfn x() {}\n```\n");
        assert!(p.starts_with("review\n\n[Piped input:"), "{p}");
        assert!(p.contains("\n````\n```rust"), "a longer fence: {p}");
        assert!(p.ends_with("```\n````"), "{p}");
    }

    #[test]
    fn allow_mcp_names_a_server_or_one_of_its_tools() {
        let servers: std::collections::BTreeMap<_, _> = [(
            "gh".to_string(),
            ryter_core::config::McpServerConfig {
                command: "true".into(),
                args: Vec::new(),
                enabled: true,
                env: Default::default(),
                timeout_secs: None,
                project: false,
            },
        )]
        .into();
        assert_eq!(
            mcp_allows(&["gh".into(), "gh:create_issue".into()], &servers).unwrap(),
            ["mcp-server:gh", "mcp:gh__create_issue"]
        );
        let said = mcp_allows(&["other:x".into()], &servers).unwrap_err();
        assert!(said.contains("no MCP server called other"), "{said}");
        assert!(said.contains("it has gh"), "{said}");
        for bad in ["", ":x", "gh:"] {
            assert!(mcp_allows(&[bad.into()], &servers).is_err(), "{bad:?}");
        }
        assert!(
            mcp_allows(&["gh".into()], &Default::default())
                .unwrap_err()
                .contains("it has none")
        );
        // A server the file turns off is refused, saying so, by itself or
        // with one of its tools.
        let mut off = servers.clone();
        off.get_mut("gh").unwrap().enabled = false;
        for given in ["gh", "gh:create_issue"] {
            let said = mcp_allows(&[given.into()], &off).unwrap_err();
            assert!(said.contains("gh is disabled (enabled = false)"), "{said}");
        }
    }

    #[test]
    fn the_outcome_picks_one_code() {
        use StopReason as R;
        assert_eq!(Outcome::of(&R::Completed, false, false).code(), 0);
        assert_eq!(Outcome::of(&R::MaxTurns, false, false).code(), 4);
        assert_eq!(Outcome::of(&R::Stuck, false, false).code(), 5);
        assert_eq!(Outcome::of(&R::Truncated, false, false).code(), 6);
        assert_eq!(Outcome::of(&R::Cancelled, true, true).code(), 7);
        assert_eq!(Outcome::of(&R::Completed, true, false).code(), 8);
        assert_eq!(Outcome::of(&R::Stuck, true, false).key(), "refused");
        assert_eq!(Outcome::of(&R::Completed, false, true).code(), 9);
        assert_eq!(Outcome::Error.code(), 1);
    }

    #[test]
    fn every_json_line_carries_the_schema() {
        let line = event_line(&ryter_core::AgentEvent::Cancelled).unwrap();
        assert_eq!(line, "{\"kind\":\"cancelled\",\"schema\":1}");
        let line = event_line(&ryter_core::AgentEvent::Token { text: "}".into() }).unwrap();
        assert_eq!(line, "{\"kind\":\"token\",\"text\":\"}\",\"schema\":1}");
        // A value with a `schema` of its own, or not an object, can't
        // break the line: it goes whole under `event`.
        #[derive(Serialize)]
        struct Own {
            kind: &'static str,
            schema: u32,
        }
        let line = line_with_schema(&Own {
            kind: "x",
            schema: 7,
        })
        .unwrap();
        assert_eq!(
            line,
            "{\"kind\":\"x\",\"event\":{\"kind\":\"x\",\"schema\":7},\"schema\":1}"
        );
        let line = line_with_schema(&"text}").unwrap();
        assert_eq!(
            line,
            "{\"kind\":\"event\",\"event\":\"text}\",\"schema\":1}"
        );
        let line = line_with_schema(&serde_json::json!({})).unwrap();
        assert_eq!(line, "{\"schema\":1}");
        let summary = Summary {
            reason: "completed".into(),
            ..Default::default()
        };
        let line = result_line(&summary);
        assert!(
            line.starts_with(
                "{\"kind\":\"result\",\"schema\":1,\"result\":{\"reason\":\"completed\""
            ),
            "{line}"
        );
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["result"]["check"], Value::Null);
        assert!(v["result"].get("output").is_none());
    }
}
