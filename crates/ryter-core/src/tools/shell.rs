//! Shell tool.

use serde_json::Value;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::cancel::kill_group;
use crate::error::{Error, Result};
use crate::tools::{LiveOutput, ToolContext, ToolOutput};

pub fn bash(args: &Value, ctx: &ToolContext) -> Result<ToolOutput> {
    run_bash(args, ctx, &[])
}

/// [`bash`] for a command the user approved to run as root: Ryter's `sudo`
/// wrapper first on its `PATH`, and the askpass answering for as long as
/// the command runs.
#[cfg(unix)]
pub(crate) fn bash_as_root(
    args: &Value,
    ctx: &ToolContext,
    askpass: &crate::sudo::Askpass,
) -> Result<ToolOutput> {
    let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into());
    let _armed = askpass.arm();
    let mut out = run_bash(args, ctx, &askpass.env(&path))?;
    // sudo's own words for it; the model otherwise tries again, and each
    // try is another prompt and can count against the account.
    if out.is_error
        && ["no password was provided", "a password is required"]
            .iter()
            .any(|said| out.text.contains(said))
    {
        out.text.push_str(
            "\n[Ryter] sudo got no password: the user closed the prompt, or nobody answered \
             it. Don't run it again unless they ask; say what it was for.",
        );
    } else if out.is_error && out.text.contains("incorrect password") {
        // Whatever was kept is the one sudo turned down.
        askpass.forget();
        out.text.push_str(
            "\n[Ryter] sudo was given a wrong password. Don't run it again unless the user \
             asks: each try counts against their account.",
        );
    }
    Ok(out)
}

/// A failed test run too long to be kept whole is cut to its head and
/// tail (`cap_output`), and its failures sat in the middle: the model saw
/// the totals and had to run one test again to read the assertion. Such an
/// output leads with its failures, digested (`failures::digest`); one that
/// fits is left as the command printed it.
fn with_failures_first(text: String) -> String {
    if text.len() <= super::MAX_TOOL_OUTPUT_BYTES {
        return text;
    }
    match crate::failures::digest(&text).filter(|d| !d.failures.is_empty()) {
        Some(d) => format!(
            "{}\n\n--- the output, cut to its head and tail ---\n{text}",
            d.text()
        ),
        None => text,
    }
}

fn run_bash(args: &Value, ctx: &ToolContext, env: &[(String, String)]) -> Result<ToolOutput> {
    let cmd = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Config("bash: missing command".into()))?;
    let timeout = Duration::from_secs(timeout_secs(args));
    // What the command prints past what is kept in memory goes to the
    // session's `out/` folder as it is read, so that an output too long
    // for the model is saved whole (#220), every byte of it.
    let out_dir = super::policy::own_output_dir(ctx);
    let (run, whole) = run_command_keeping(
        cmd,
        &ctx.workspace,
        timeout,
        &ctx.cancel,
        ctx.live.as_ref(),
        env,
        out_dir.as_deref(),
    )?;
    let keep = |mut out: ToolOutput| {
        use super::bounded::Whole;
        match whole {
            Whole::Kept => {}
            Whole::Spilled(whole) => {
                if out.full.is_some() {
                    out.whole = Some(whole);
                }
            }
            // Its middle is gone: there is no whole to save, and the model
            // is told to narrow the command instead of pointed at a file
            // that is not all of it.
            Whole::Lost => out.full = None,
        }
        out
    };
    Ok(match run {
        Run::Ok(text) => keep(ToolOutput::ok(text)),
        Run::Failed(text) => keep(ToolOutput::err(with_failures_first(text))),
        Run::Cancelled => ToolOutput::err("cancelled"),
        // "Pass a larger timeout" alone sent models back with the same
        // interactive command and a ten-minute wait. A server can't be
        // backgrounded here: bash kills what a command left running
        // when it returns, so servers go to run_project.
        Run::TimedOut => ToolOutput::err(timed_out(timeout.as_secs())),
    })
}

/// What a timed-out command tells the model: how not to wait again.
fn timed_out(secs: u64) -> String {
    format!(
        "bash: timed out after {secs}s. If it was waiting for something (input, an \
         editor, a pager), run it so it doesn't: non-interactive flags (-m, --yes, \
         --no-pager, --watch=false). Use run_project for servers; for long builds \
         raise timeout_secs."
    )
}

/// Environment for commands nobody can interact with.
const NON_INTERACTIVE: &[(&str, &str)] = &[
    ("GIT_EDITOR", "false"),
    ("GIT_SEQUENCE_EDITOR", "false"),
    ("EDITOR", "false"),
    ("VISUAL", "false"),
    ("GIT_PAGER", "cat"),
    ("PAGER", "cat"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GCM_INTERACTIVE", "never"),
    ("DEBIAN_FRONTEND", "noninteractive"),
    ("PIP_NO_INPUT", "1"),
];

/// Environment variables a key is read from, besides the two built-in ones:
/// every connection's `env_key`. A command's environment leaves them out.
/// Only `XAI_API_KEY` and `OPENROUTER_API_KEY` used to be, so a key under
/// any other name was handed to every command, and `env` put it in the
/// transcript.
static KEY_VARS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// Keep `var` out of the environment of every command run from here on.
/// The variables [`hide_env`] was given, for every other place that
/// starts a child (the MCP servers).
pub fn hidden_vars() -> Vec<String> {
    KEY_VARS.read().map(|v| v.clone()).unwrap_or_default()
}

/// Tests only: forget every hidden variable, so a test of what a load
/// hides is not passed by another test's hide in the same process.
#[cfg(test)]
pub(crate) fn forget_hidden() {
    if let Ok(mut vars) = KEY_VARS.write() {
        vars.clear();
    }
}

pub fn hide_env(var: &str) {
    let var = var.trim();
    if var.is_empty() {
        return;
    }
    if let Ok(mut vars) = KEY_VARS.write() {
        if !vars.iter().any(|v| v == var) {
            vars.push(var.to_string());
        }
    }
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    /// Exit 0; combined output.
    Ok(String),
    /// Non-zero exit; combined output.
    Failed(String),
    /// Cancel was requested; the process group was killed.
    Cancelled,
    /// Ran past its deadline; the process group was killed.
    TimedOut,
}

/// Run `cmd` under `bash -c` in `cwd`, in its own process group so cancel and
/// timeout kill everything it started.
#[cfg(test)]
pub fn run_command(
    cmd: &str,
    cwd: &std::path::Path,
    timeout: Duration,
    cancel: &crate::cancel::Cancel,
) -> Result<Run> {
    run_command_live(cmd, cwd, timeout, cancel, None)
}

/// How often a running command's newest output is passed on.
const LIVE_EVERY: Duration = Duration::from_millis(250);
/// Lines of a running command's output passed on each time.
const LIVE_LINES: usize = 3;

/// What every command Ryter runs is given: nobody is there to answer a
/// prompt, so the usual ones fail fast.
pub(crate) fn non_interactive_env() -> &'static [(&'static str, &'static str)] {
    NON_INTERACTIVE
}

/// The variables every command Ryter runs goes without: Ryter's own keys
/// (and any the user's config named), and what changes how the gate reads
/// a command.
pub(crate) fn removed_env() -> Vec<String> {
    let mut vars: Vec<String> = [
        // Ryter's own keys are not the project's business, and `env` would
        // put them in the transcript.
        "XAI_API_KEY",
        "OPENROUTER_API_KEY",
        // The gate reads a command as the shell would with nothing set
        // that changes how it reads: where `cd sub` goes, which names a
        // pattern leaves out, what a new shell runs first.
        // `cd -` would go back to wherever the user's shell was before
        // Ryter started: out of the project, unseen.
        "OLDPWD",
        "CDPATH",
        "GLOBIGNORE",
        "BASH_ENV",
        "ENV",
        "SHELLOPTS",
        "BASHOPTS",
        // And nothing that changes what a search reads.
        "RIPGREP_CONFIG_PATH",
        "GREP_OPTIONS",
        // sudo's password is asked for in Ryter, for a command the user
        // approved as root ([`bash_as_root`]), and by nothing else: not a
        // desktop's own askpass, for a script that calls `sudo -A` itself.
        "SUDO_ASKPASS",
        "RYTER_ASKPASS_SOCK",
        "RYTER_ASKPASS_TOKEN",
    ]
    .iter()
    .map(|v| (*v).to_string())
    .collect();
    if let Ok(keys) = KEY_VARS.read() {
        vars.extend(keys.iter().cloned());
    }
    vars
}

/// `cmd` under `bash -c` in `cwd`, as every command Ryter runs is set up:
/// nobody to answer a prompt, Ryter's keys kept out, temporary files where
/// a sandbox allows them, and a process group of its own. Where its output
/// goes is the caller's to say.
pub(crate) fn command(cmd: &str, cwd: &std::path::Path) -> Command {
    let mut command = Command::new("bash");
    command
        // `-c`, not `-lc`: a login shell sources the user's profile on every
        // tool call, which is slow and lets a stray `echo` corrupt the output.
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        // Nobody can answer a prompt: make the usual ones fail fast instead
        // of waiting out the timeout. `git commit` without `-m` opened vi.
        .envs(NON_INTERACTIVE.iter().copied())
        .stdin(Stdio::null());
    for var in removed_env() {
        command.env_remove(var);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}

/// End a command Ryter started and still holds, and everything it
/// started, the way a person would: ask it to stop, give it a few seconds
/// to shut down (a server closing its files), then kill what is left.
pub(crate) fn end_child(child: &mut std::process::Child) {
    let pgid = child.id();
    let _ = Command::new("bash")
        .arg("-c")
        .arg(format!("kill -TERM -- -{pgid}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let asked = std::time::Instant::now();
    loop {
        // Collect it once it has gone: until then it still counts as a
        // member of its group, and the wait would run its full length.
        let gone = matches!(child.try_wait(), Ok(Some(_)));
        if gone && !group_alive(pgid) {
            return;
        }
        if asked.elapsed() > Duration::from_secs(5) {
            kill_group(pgid);
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// End process group `pgid`, which a command Ryter started left running
/// after it returned: ask it to stop, give it a few seconds, then kill
/// what is left.
pub(crate) fn end_group(pgid: u32) {
    if pgid == 0 || !group_alive(pgid) {
        return;
    }
    let _ = Command::new("bash")
        .arg("-c")
        .arg(format!("kill -TERM -- -{pgid}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let asked = std::time::Instant::now();
    while group_alive(pgid) && asked.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(25));
    }
    if group_alive(pgid) {
        kill_group(pgid);
    }
}

/// Run `cmd` under `bash -c` in `cwd`, in its own process group so cancel
/// and timeout kill everything it started, passing its newest output lines
/// to `live` as they arrive.
pub fn run_command_live(
    cmd: &str,
    cwd: &std::path::Path,
    timeout: Duration,
    cancel: &crate::cancel::Cancel,
    live: Option<&LiveOutput>,
) -> Result<Run> {
    run_command_with(cmd, cwd, timeout, cancel, live, &[])
}

/// [`run_command_live`], with `env` set on the command over what every
/// command is given.
fn run_command_with(
    cmd: &str,
    cwd: &std::path::Path,
    timeout: Duration,
    cancel: &crate::cancel::Cancel,
    live: Option<&LiveOutput>,
    env: &[(String, String)],
) -> Result<Run> {
    run_command_keeping(cmd, cwd, timeout, cancel, live, env, None).map(|(run, _)| run)
}

/// The output of a command as it is put together: the text, and, when
/// what it printed was more than is kept in memory, the whole of it. The
/// pieces of the whole are only gathered once something spilled: until
/// then the text is all of it, and is not copied a second time.
#[derive(Default)]
struct Combined {
    text: String,
    pieces: Vec<super::OutputPiece>,
    spilled: bool,
    lost: bool,
}

impl Combined {
    fn push_str(&mut self, s: &str) {
        self.text.push_str(s);
        if self.spilled {
            self.pieces
                .push(super::OutputPiece::Bytes(s.as_bytes().to_vec()));
        }
    }

    fn push_capture(&mut self, text: &str, whole: super::bounded::Whole) {
        use super::bounded::Whole;
        match whole {
            Whole::Kept => self.push_str(text),
            Whole::Spilled(whole) => {
                if !self.spilled {
                    // What came before was kept whole in the text.
                    self.pieces
                        .push(super::OutputPiece::Bytes(self.text.as_bytes().to_vec()));
                    self.spilled = true;
                }
                self.text.push_str(text);
                self.pieces.extend(whole.0);
            }
            Whole::Lost => {
                self.push_str(text);
                self.lost = true;
            }
        }
    }

    /// The text, and what can be said of the whole.
    fn finish(self) -> (String, super::bounded::Whole) {
        use super::bounded::Whole;
        let whole = if self.lost {
            Whole::Lost
        } else if self.spilled {
            Whole::Spilled(super::WholeOutput(self.pieces))
        } else {
            Whole::Kept
        };
        (self.text, whole)
    }
}

/// [`run_command_with`], and the whole of what the command printed when
/// that was more than is kept in memory: with `spill` (the session's
/// `out/` folder) what is dropped from memory is kept in an unnamed file
/// there ([`super::bounded::Capture::spilling`]); without it, it is lost.
fn run_command_keeping(
    cmd: &str,
    cwd: &std::path::Path,
    timeout: Duration,
    cancel: &crate::cancel::Cancel,
    live: Option<&LiveOutput>,
    env: &[(String, String)],
    spill: Option<&std::path::Path>,
) -> Result<(Run, super::bounded::Whole)> {
    use super::bounded::Whole;
    let mut command = command(cmd, cwd);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command.envs(env.iter().map(|(k, v)| (k, v)));
    if cancel.is_cancelled() {
        return Ok((Run::Cancelled, Whole::Kept));
    }
    let mut child = command.spawn().map_err(|e| Error::Config(e.to_string()))?;
    let pgid = child.id();
    cancel.register_pgid(pgid);
    // Drain both pipes while the command runs: a command that prints more
    // than the pipe buffer would otherwise block until the timeout.
    let stdout = drain(child.stdout.take(), spill);
    let stderr = drain(child.stderr.take(), spill);
    let start = std::time::Instant::now();
    let mut told = (start, 0usize, 0usize);
    let status = loop {
        if let Some(live) = live {
            if told.0.elapsed() >= LIVE_EVERY {
                let (out, err) = (stdout.len(), stderr.len());
                // Whichever pipe moved last: tests print to stdout, cargo's
                // progress to stderr.
                let moved = if out != told.1 {
                    Some(&stdout)
                } else if err != told.2 {
                    Some(&stderr)
                } else {
                    None
                };
                if let Some(pipe) = moved {
                    live.0(&pipe.tail(LIVE_LINES));
                }
                told = (std::time::Instant::now(), out, err);
            }
        }
        if cancel.is_cancelled() {
            kill_group(pgid);
            let _ = child.kill();
            cancel.unregister_pgid(pgid);
            return Ok((Run::Cancelled, Whole::Kept));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() > timeout => {
                kill_group(pgid);
                let _ = child.kill();
                cancel.unregister_pgid(pgid);
                return Ok((Run::TimedOut, Whole::Kept));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                cancel.unregister_pgid(pgid);
                return Err(Error::Config(e.to_string()));
            }
        }
    };
    // The command is done. Anything it left running in the background (a
    // server started with `&`) still holds the output pipes open, and waiting
    // for them to close would wait forever: stop the group.
    let left_running = group_alive(pgid);
    if left_running {
        kill_group(pgid);
    }
    cancel.unregister_pgid(pgid);
    // A process that left the group (`setsid`) can still hold a pipe; take
    // what has arrived rather than wait on it.
    let deadline = std::time::Instant::now() + PIPE_GRACE;
    let (out_text, out_whole, out_open) = stdout.collect(deadline);
    let (err_text, err_whole, err_open) = stderr.collect(deadline);
    let mut all = Combined::default();
    all.push_capture(&out_text, out_whole);
    if !err_text.is_empty() {
        if !all.text.is_empty() {
            all.push_str("\n");
        }
        all.push_capture(&err_text, err_whole);
    }
    let note = |all: &mut Combined, line: &str| {
        if !all.text.is_empty() && !all.text.ends_with('\n') {
            all.push_str("\n");
        }
        all.push_str(line);
        all.push_str("\n");
    };
    if left_running {
        note(
            &mut all,
            "[stopped the background processes this command left running]",
        );
    }
    if out_open || err_open {
        note(
            &mut all,
            "[a detached background process still holds the output; stopped reading]",
        );
    }
    if !status.success() {
        // The exit code tells the model (and the chat) how it failed.
        let how = match status.code() {
            Some(c) => format!("[exit {c}]"),
            None => "[killed by a signal]".into(),
        };
        if !all.text.is_empty() && !all.text.ends_with('\n') {
            all.push_str("\n");
        }
        all.push_str(&how);
    }
    let (text, whole) = all.finish();
    Ok((
        if status.success() {
            Run::Ok(text)
        } else {
            Run::Failed(text)
        },
        whole,
    ))
}

/// Default and ceiling for a command's wall clock.
///
/// 30s was below a cold `cargo test` or `npm install`. The model can raise
/// it per command up to the cap.
const DEFAULT_TIMEOUT_SECS: u64 = 120;
const MAX_TIMEOUT_SECS: u64 = 600;

fn timeout_secs(args: &Value) -> u64 {
    args.get("timeout_secs")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, MAX_TIMEOUT_SECS))
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
}

/// How long to keep reading after the command exits, for output a detached
/// process may still be holding.
const PIPE_GRACE: Duration = Duration::from_millis(500);

/// A pipe read to EOF on its own thread.
struct Drain {
    buf: std::sync::Arc<std::sync::Mutex<super::bounded::Capture>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Drain {
    /// Bytes read so far.
    fn len(&self) -> usize {
        self.buf.lock().map(|b| b.total).unwrap_or(0)
    }

    /// The last `n` non-empty lines read so far. A line still being written
    /// counts: a progress bar never ends its line.
    fn tail(&self, n: usize) -> Vec<String> {
        let bytes = self.buf.lock().map(|b| b.recent(4096));
        let text = String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned();
        let mut lines: Vec<String> = text
            .split(['\n', '\r'])
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let from = lines.len().saturating_sub(n);
        lines.split_off(from)
    }

    /// What was read by `deadline`, what can be said of the whole of it,
    /// and whether the pipe was still open.
    fn collect(self, deadline: std::time::Instant) -> (String, super::bounded::Whole, bool) {
        let wait = deadline.saturating_duration_since(std::time::Instant::now());
        let open = self
            .done
            .recv_timeout(wait)
            .is_err_and(|e| matches!(e, std::sync::mpsc::RecvTimeoutError::Timeout));
        let (text, whole) = self
            .buf
            .lock()
            .map(|mut b| {
                let taken = b.snapshot();
                // A pipe still held open keeps this thread reading: it must
                // not go on filling, or holding, the spill file.
                b.stop_spilling();
                taken
            })
            .unwrap_or_else(|_| (String::new(), super::bounded::Whole::Lost));
        (text, whole, open)
    }
}

/// How much of a command's output is kept while it runs, head and tail. A
/// tool result is cut to `MAX_TOOL_OUTPUT_BYTES` afterwards; this is larger
/// so that the failures digest reads a test run whole, failures in the
/// middle included, before that cut.
pub(crate) const CAPTURE_BYTES: usize = 1 << 20;

fn drain(
    pipe: Option<impl std::io::Read + Send + 'static>,
    spill: Option<&std::path::Path>,
) -> Drain {
    let capture = match spill {
        Some(dir) => super::bounded::Capture::spilling(CAPTURE_BYTES, dir.to_path_buf()),
        None => super::bounded::Capture::new(CAPTURE_BYTES),
    };
    let buf = std::sync::Arc::new(std::sync::Mutex::new(capture));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let (tx, done) = std::sync::mpsc::channel();
    let sink = buf.clone();
    std::thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 || stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                if let Ok(mut b) = sink.lock() {
                    b.push(&chunk[..n]);
                }
            }
        }
        let _ = tx.send(());
    });
    Drain { buf, done, stop }
}

impl Drop for Drain {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether any process is still in group `pgid`. Bash's builtin `kill`, not
/// `/usr/bin/kill`: procps-ng's `kill -0 -PGID` reports a dead group as alive
/// and a live one as dead.
pub(crate) fn group_alive(pgid: u32) -> bool {
    pgid != 0
        && Command::new("bash")
            .arg("-c")
            .arg(format!("kill -0 -- -{pgid}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {

    /// A timed-out command is told servers go to run_project, which keeps
    /// them; bash kills what a command leaves running, so backgrounding one
    /// here can't work.
    #[test]
    fn timeout_advice_points_servers_at_run_project() {
        let t = super::timed_out(7);
        assert!(t.starts_with("bash: timed out after 7s"), "{t}");
        assert!(t.contains("Use run_project for servers"), "{t}");
        assert!(t.contains("for long builds raise timeout_secs"), "{t}");
        assert!(!t.contains("background"), "{t}");
    }
    use super::*;

    /// Through a real command: a test run longer than a tool result may
    /// be, its one failure in the middle, is captured whole and the digest
    /// leads with that failure.
    #[test]
    fn a_long_real_test_run_keeps_its_failure_in_the_middle() {
        let (r, _) = run(
            "i=0; while [ $i -lt 2500 ]; do echo \"test x_$i ... ok\"; i=$((i+1)); done; \
             printf 'failures:\\n\\n---- tests::a stdout ----\\n'; \
             printf \"thread 'tests::a' panicked at src/lib.rs:1:1:\\nno\\n\\n\"; \
             i=0; while [ $i -lt 2500 ]; do echo \"test y_$i ... ok\"; i=$((i+1)); done; \
             echo 'test result: FAILED. 5000 passed; 1 failed; 0 ignored'; exit 101",
            60,
        );
        let Run::Failed(text) = r else {
            panic!("{r:?}");
        };
        assert!(
            text.len() > super::super::MAX_TOOL_OUTPUT_BYTES,
            "{}",
            text.len()
        );
        assert!(
            text.contains("panicked at src/lib.rs:1:1"),
            "the capture dropped the failure"
        );
        let led = with_failures_first(text);
        assert!(
            led.starts_with(
                "1 failed\n\n✗ tests::a\nthread 'tests::a' panicked at src/lib.rs:1:1:\nno\n"
            ),
            "{}",
            &led[..200]
        );
    }

    /// A failed test run too long to keep whole leads with its failures,
    /// which the cut to head and tail would have dropped; one that fits is
    /// left as printed.
    #[test]
    fn a_cut_test_output_leads_with_its_failures() {
        let noise: String = (0..3000).map(|i| format!("test x_{i} ... ok\n")).collect();
        let long = format!(
            "{noise}failures:\n\n---- tests::a stdout ----\nthread 'tests::a' panicked at src/lib.rs:1:1:\nno\n\n{noise}\
             test result: FAILED. 6000 passed; 1 failed; 0 ignored\n[exit 101]"
        );
        assert!(long.len() > super::super::MAX_TOOL_OUTPUT_BYTES);
        let led = with_failures_first(long.clone());
        assert!(
            led.starts_with(
                "1 failed\n\n✗ tests::a\nthread 'tests::a' panicked at src/lib.rs:1:1:\nno\n\n\
                 test result: FAILED. 6000 passed; 1 failed; 0 ignored\n\n\
                 --- the output, cut to its head and tail ---\ntest x_0 ... ok"
            ),
            "{}",
            &led[..300]
        );
        let short = "---- tests::a stdout ----\nthread 'tests::a' panicked at src/lib.rs:1:1:\nno\n[exit 101]".to_string();
        assert_eq!(with_failures_first(short.clone()), short);
        let plain: String = (0..3000).map(|i| format!("line {i}\n")).collect();
        assert_eq!(with_failures_first(plain.clone()), plain);
    }

    /// `cd -` goes to `OLDPWD`, which was the folder the user's shell was
    /// in before Ryter started: outside the project, where the gate had
    /// not looked. A command starts with no `OLDPWD`.
    #[test]
    fn a_command_has_no_folder_to_go_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let c = command("cd -", dir.path());
        let removed: Vec<_> = c
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert!(removed.iter().any(|k| k == "OLDPWD"), "{removed:?}");
        // And so `cd -` has nowhere to go.
        let out = command("cd - 2>&1; pwd", dir.path()).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("OLDPWD not set"), "{text}");
    }
    use crate::cancel::Cancel;
    use crate::role::Role;
    use crate::tools::ToolContext;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    #[test]
    fn cancel_kills_sleep() {
        let dir = TempDir::new().unwrap();
        let cancel = Cancel::new();
        let ctx = ToolContext {
            sandbox: None,
            live: None,
            workspace: dir.path().to_path_buf(),
            notes_dir: dir.path().to_path_buf(),
            role: Role::Build,
            always_approve: true,
            yolo: false,
            permissions: Default::default(),
            mcp: None,
            hooks: None,
            cancel: cancel.clone(),
            user_io: None,
            served: false,
            allowed: Default::default(),
            web: false,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: Default::default(),
            seen: Default::default(),
            ignores: Default::default(),
            redact: Default::default(),
        };
        let waiter = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            waiter.cancel();
        });
        let start = Instant::now();
        let out = bash(&json!({"command": "sleep 8"}), &ctx).unwrap();
        assert!(out.is_error, "{:?}", out.text);
        assert!(out.text.contains("cancelled"), "{:?}", out.text);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "sleep was not killed ({:?})",
            start.elapsed()
        );
    }

    fn run(cmd: &str, secs: u64) -> (Run, Duration) {
        let dir = TempDir::new().unwrap();
        let start = Instant::now();
        let r = run_command(cmd, dir.path(), Duration::from_secs(secs), &Cancel::new()).unwrap();
        (r, start.elapsed())
    }

    /// The process id a test's background job wrote to `file`.
    #[cfg(unix)]
    fn pid_in(file: &std::path::Path) -> rustix::process::Pid {
        let pid: i32 = std::fs::read_to_string(file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        rustix::process::Pid::from_raw(pid).unwrap()
    }

    /// Whether `pid` is still a running process (not gone, nor a zombie
    /// waiting for init to reap it).
    #[cfg(unix)]
    fn running(pid: rustix::process::Pid) -> bool {
        rustix::process::test_kill_process(pid).is_ok()
            && !std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero())).is_ok_and(
                |s| {
                    s.split(") ")
                        .nth(1)
                        .is_some_and(|rest| rest.starts_with('Z'))
                },
            )
    }

    /// A server left running with `&` holds the output pipe open. The command
    /// must still return, with its output, and the server must be stopped.
    /// The job names itself in a file before the command goes on, so the
    /// test knows which process to look for without `pgrep -f`.
    #[cfg(unix)]
    #[test]
    fn a_background_process_does_not_hang_the_command() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("pid");
        let cmd = format!(
            "(bash -c 'echo $$ > {f}; exec sleep 30' &) && while [ ! -s {f} ]; do sleep 0.02; done; \
             echo started",
            f = file.display()
        );
        let (r, took) = run(&cmd, 20);
        assert!(took < Duration::from_secs(5), "hung for {took:?}");
        match r {
            Run::Ok(text) => {
                assert!(text.starts_with("started\n"), "{text:?}");
                assert!(text.contains("stopped the background"), "{text:?}");
            }
            other => panic!("{other:?}"),
        }
        // SIGKILL is sent, not awaited: give the process a moment to go.
        let pid = pid_in(&file);
        let gone = (0..100).any(|_| {
            !running(pid) || {
                std::thread::sleep(Duration::from_millis(20));
                false
            }
        });
        assert!(gone, "left running");
    }

    /// Output past the pipe buffer (64 KiB) must not stall until the timeout.
    /// A test run's output reaches the board while it runs, not only when
    /// it ends.
    #[test]
    fn output_is_passed_on_while_the_command_runs() {
        let dir = TempDir::new().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let sink = seen.clone();
        let live = LiveOutput(std::sync::Arc::new(move |tail: &[String]| {
            sink.lock().unwrap().push(tail.to_vec());
        }));
        let run = run_command_live(
            "for i in 1 2 3 4; do echo test $i ... ok; sleep 0.3; done",
            dir.path(),
            Duration::from_secs(10),
            &Cancel::new(),
            Some(&live),
        )
        .unwrap();
        assert!(matches!(run, Run::Ok(_)));
        let seen = seen.lock().unwrap();
        // Several updates, the first before the command was done.
        assert!(seen.len() >= 2, "{seen:?}");
        assert!(!seen[0].iter().any(|l| l.contains("test 4")), "{seen:?}");
        assert!(seen.iter().all(|t| t.len() <= LIVE_LINES), "{seen:?}");
    }

    #[test]
    fn large_output_does_not_block() {
        let (r, took) = run("head -c 3000000 /dev/zero | tr '\\0' x", 20);
        assert!(took < Duration::from_secs(5), "took {took:?}");
        match r {
            Run::Ok(text) => {
                assert!(text.len() < CAPTURE_BYTES + 128);
                assert!(text.contains("1951424 bytes elided"));
                assert!(text.starts_with('x') && text.ends_with('x'));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_command_that_wants_an_editor_fails_fast_and_keys_stay_home() {
        let dir = tempfile::TempDir::new().unwrap();
        let cancel = Cancel::new();
        let run =
            |cmd: &str| run_command(cmd, dir.path(), Duration::from_secs(20), &cancel).unwrap();
        run(
            "git init -q && git config user.email t@t && git config user.name t && touch a && git add a",
        );
        let started = std::time::Instant::now();
        // No -m: git asks the editor for a message.
        assert!(matches!(run("git commit -q"), Run::Failed(_)));
        assert!(started.elapsed() < Duration::from_secs(10));
        // Proves something where the key is set, as on a developer's machine
        // (`OPENROUTER_API_KEY=x cargo test`); setting it here would need
        // `unsafe`.
        let out = match run("env | grep -c -e '^OPENROUTER_API_KEY=' -e '^XAI_API_KEY=' || true") {
            Run::Ok(t) | Run::Failed(t) => t,
            other => panic!("{other:?}"),
        };
        assert_eq!(out.trim(), "0");
    }

    #[test]
    fn ordinary_commands_are_unchanged() {
        assert_eq!(run("echo hi", 5).0, Run::Ok("hi\n".into()));
        match run("echo out; echo err >&2; exit 3", 5).0 {
            Run::Failed(text) => assert_eq!(text, "out\n\nerr\n[exit 3]"),
            other => panic!("{other:?}"),
        }
    }

    /// A process that leaves the group can't be stopped with it; the
    /// command still returns after a short grace, and says why.
    ///
    /// The job leaves through job control (`set -m` gives it a process
    /// group of its own) and names itself in a file before the command goes
    /// on. A `setsid` job raced the command: under load the group was
    /// stopped before it had left, and CI saw "stopped the background
    /// processes" instead.
    #[cfg(unix)]
    #[test]
    fn a_detached_process_holding_the_pipe_does_not_hang() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("pid");
        let cmd = format!(
            "set -m; bash -c 'echo $$ > {f}; exec sleep 30' & while [ ! -s {f} ]; do sleep 0.02; \
             done; echo detached",
            f = file.display()
        );
        let (r, took) = run(&cmd, 20);
        // Stopped by the id it wrote, not by a pattern.
        let _ = rustix::process::kill_process(pid_in(&file), rustix::process::Signal::KILL);
        assert!(took < Duration::from_secs(5), "hung for {took:?}");
        match r {
            Run::Ok(text) => {
                assert!(text.starts_with("detached\n"), "{text:?}");
                assert!(text.contains("stopped reading"), "{text:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// A key's variable is kept out of a command's environment, whatever it
    /// is called. `cargo test` sets `CARGO_PKG_NAME` for this process, so it
    /// stands in for a key here: the command sees it until it is hidden.
    #[test]
    fn a_hidden_variable_does_not_reach_a_command() {
        let dir = tempfile::TempDir::new().unwrap();
        let cancel = crate::cancel::Cancel::new();
        let show = || match run_command(
            "echo \"[$CARGO_PKG_NAME]\"",
            dir.path(),
            Duration::from_secs(20),
            &cancel,
        )
        .unwrap()
        {
            Run::Ok(out) => out.trim().to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(show(), "[ryter-core]");
        hide_env("CARGO_PKG_NAME");
        hide_env("  ");
        assert_eq!(show(), "[]");
    }
}
