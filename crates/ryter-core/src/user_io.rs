//! Blocking prompts from the tool thread to a TUI (permission Ask, ask_user).

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::cancel::Cancel;
use crate::tools::Decision;

/// How long a permission card waits for a person before giving up.
pub const PERMISSION_WAIT: Duration = Duration::from_secs(300);
/// How often a waiting prompt checks whether the turn was cancelled.
const POLL: Duration = Duration::from_millis(100);

#[cfg(test)]
thread_local! {
    /// Tests shrink the wait so a silence is not five minutes.
    static WAIT_OVERRIDE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

fn wait_limit() -> Duration {
    #[cfg(test)]
    if let Some(d) = WAIT_OVERRIDE.with(|c| c.get()) {
        return d;
    }
    PERMISSION_WAIT
}

/// Reply to a destructive-tool prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permission {
    /// Run this call only.
    Allow,
    /// Do not run; with the person's reason, in their words, when they
    /// gave one (`n`, then a line). The model reads it verbatim.
    Deny(Option<String>),
    /// Run, and treat further Ask as Allow this session.
    Always,
    /// Nobody answered before the wait ended — not a denial.
    TimedOut,
}

/// What the user said to a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAnswer {
    /// Carry it out.
    Approve,
    /// Change it first; what to change, in their words.
    Adjust(String),
    /// Don't.
    Reject,
}

/// A prompt the TUI must answer.
#[derive(Debug)]
pub enum UserRequest {
    /// Destructive tool (`y` / `n` / `a`).
    Permission {
        /// Tool name.
        tool: String,
        /// One-line summary (no secrets).
        summary: String,
        /// For an edit: what it would do to the file, measured before asking.
        preview: Option<Box<crate::diff::FileDiff>>,
        /// Only `y` answers yes: destruction an undo may not reach.
        strict: bool,
        /// What `a` would allow for the session, in words; `None`: no `a`.
        scope: Option<String>,
        /// `preview` is the only view of the change there will be: show
        /// all of it, and take a yes only once its end has been shown.
        whole: bool,
        /// For a script of several commands: the one that asked, which the
        /// card names first.
        asks: Option<String>,
        /// The command only reads: the card says it changes nothing.
        reads_only: bool,
        /// No checkpoint can be taken here: the card does not promise
        /// `/undo`.
        no_undo: bool,
        /// Reply channel.
        reply: mpsc::Sender<Permission>,
    },
    /// A plan to approve before any work on it starts.
    Plan {
        /// A few words: the panel's title.
        title: String,
        /// The plan, in Markdown.
        plan: String,
        /// Reply channel.
        reply: mpsc::Sender<PlanAnswer>,
    },
    /// How the project runs, to approve before Ryter runs any of it.
    Run {
        /// `start`, `ready`, `test`, `stop`, each with its command.
        rows: Vec<(String, String)>,
        /// Why it is being asked again, when it is: the file changed.
        note: Option<String>,
        /// Reply channel.
        reply: mpsc::Sender<PlanAnswer>,
    },
    /// A question: the model's `ask_user`, or Ryter's own.
    Question {
        /// Who asks, when it is Ryter and not the model: `task budget`,
        /// `checks`. `None` is the model.
        title: Option<String>,
        /// Prompt text.
        question: String,
        /// Optional choices (empty = free text).
        options: Vec<String>,
        /// Reply channel.
        reply: mpsc::Sender<String>,
    },
    /// A form to fill in: an MCP server's elicitation, or the model's
    /// `ask_user` with fields. Its fields are [`crate::form::Form`]'s; the
    /// screens share their editing state in `ryter_app::form::FormState`.
    Form {
        /// Who asks: `github asks` for a server; `None` is the model.
        title: Option<String>,
        /// What it asks, in its words.
        message: String,
        /// The fields.
        form: crate::form::Form,
        /// Reply channel: accept with the values, decline, or cancel.
        reply: mpsc::Sender<crate::form::FormReply>,
    },
    /// sudo wants the user's password, for a command they approved to run
    /// as root. What is typed goes to sudo and nowhere else.
    Password {
        /// What sudo asks, in its words.
        prompt: String,
        /// sudo is asking again at once: the last answer was not accepted.
        again: bool,
        /// Reply channel: the password and whether to keep it for a few
        /// minutes, or `None` to refuse.
        reply: mpsc::Sender<Option<(String, bool)>>,
    },
}

/// A tool call to ask about, and how the prompt may be answered.
#[derive(Debug, Clone, Default)]
pub struct ToolAsk {
    /// Tool name.
    pub tool: String,
    /// One-line summary.
    pub summary: String,
    /// For an edit: the change it would make.
    pub preview: Option<crate::diff::FileDiff>,
    /// Only `y` answers yes.
    pub strict: bool,
    /// What `a` would allow for the session; `None`: no `a`.
    pub scope: Option<String>,
    /// `preview` is the only view of the change there will be: show all of
    /// it, and take a yes only once its end has been shown.
    pub whole: bool,
    /// For a script of several commands: the one that asked, which the
    /// card names first. `None`: the summary's first line is the name.
    pub asks: Option<String>,
    /// The command only reads: the card says it changes nothing.
    pub reads_only: bool,
    /// No checkpoint can be taken here (no repository, or no git): the
    /// card does not promise `/undo`.
    pub no_undo: bool,
}

/// Handle held by [`crate::tools::ToolContext`].
#[derive(Clone)]
pub struct UserIo {
    tx: Arc<Mutex<mpsc::Sender<UserRequest>>>,
    /// The permission cards shown since the agent last took them, for the
    /// session's log.
    asked: Arc<Mutex<Vec<Asked>>>,
    /// Where sudo gets its password, started with the first root command
    /// the user approves. `Err` inside: why it could not be set up.
    #[cfg(unix)]
    askpass: Arc<std::sync::OnceLock<Result<Arc<crate::sudo::Askpass>, String>>>,
    /// Told of each card as it goes to the screen: the AwaitingUser hooks.
    waiting: Arc<Mutex<Option<WaitHook>>>,
}

/// Told that a card is waiting for the user: its kind (`permission`,
/// `question`, `plan`, `run`) and title.
pub type WaitHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// The TUI's password panel, as sudo's askpass reaches it.
#[cfg(unix)]
struct PasswordPanel(Arc<Mutex<mpsc::Sender<UserRequest>>>);

#[cfg(unix)]
impl crate::sudo::PasswordSource for PasswordPanel {
    fn password(&self, prompt: &str, again: bool) -> Option<crate::sudo::Typed> {
        let (reply, answer) = mpsc::channel();
        self.0
            .lock()
            .ok()?
            .send(UserRequest::Password {
                prompt: prompt.to_string(),
                again,
                reply,
            })
            .ok()?;
        // No turn to cancel it from here: a cancelled turn ends the command,
        // and the TUI closes the panel, which ends this wait.
        let WaitOutcome::Ready(Some((password, remember))) = wait(&answer, &Cancel::new()) else {
            return None;
        };
        Some(crate::sudo::Typed { password, remember })
    }
}

/// A permission card and what came of it. The agent turns each into an
/// [`crate::AgentEvent::Asked`] beside the tool call that put it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The card's title: the tool, or the tool and why.
    pub tool: String,
    /// What was asked, as the card showed it.
    pub what: String,
    /// Only `y` would do.
    pub strict: bool,
    /// `allow`, `always`, `deny`, `timeout` when the wait ended with no
    /// answer, or `none` when the turn was cancelled or the screen went away.
    pub answer: String,
    /// How long the person took.
    pub waited_ms: u64,
    /// When the card opened, milliseconds since the Unix epoch.
    pub at: u64,
}

impl std::fmt::Debug for UserIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserIo").finish_non_exhaustive()
    }
}

impl UserIo {
    /// Pair: tool-side handle + TUI receiver.
    pub fn pair() -> (Self, mpsc::Receiver<UserRequest>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                tx: Arc::new(Mutex::new(tx)),
                asked: Arc::default(),
                #[cfg(unix)]
                askpass: Arc::default(),
                waiting: Arc::default(),
            },
            rx,
        )
    }

    /// Who is told of each card from now on (`None`: nobody).
    pub fn set_waiting(&self, hook: Option<WaitHook>) {
        if let Ok(mut w) = self.waiting.lock() {
            *w = hook;
        }
    }

    /// Where sudo gets its password for a root command the user approved:
    /// set up under `home` the first time one runs. `Err`: why it could
    /// not be (no sudo here, a folder that can't be made).
    #[cfg(unix)]
    pub fn askpass(&self, home: &std::path::Path) -> Result<Arc<crate::sudo::Askpass>, String> {
        self.askpass
            .get_or_init(|| {
                crate::sudo::Askpass::start(home, Arc::new(PasswordPanel(self.tx.clone())))
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })
            .clone()
    }

    /// Use `askpass` for root commands instead of setting one up.
    #[cfg(unix)]
    pub fn set_askpass(&self, askpass: Arc<crate::sudo::Askpass>) {
        let _ = self.askpass.set(Ok(askpass));
    }

    /// The cards shown since the last call, oldest first.
    pub fn take_asked(&self) -> Vec<Asked> {
        self.asked
            .lock()
            .map(|mut a| std::mem::take(&mut *a))
            .unwrap_or_default()
    }

    /// Ask the TUI about a tool. A cancelled turn → Deny (caller checks
    /// `cancel`). A wait that expires → [`Permission::TimedOut`]. A dropped
    /// screen → Deny with answer `none`.
    pub fn permission(&self, tool: &str, summary: &str, cancel: &Cancel) -> Permission {
        self.permission_with(tool, summary, None, cancel)
    }

    /// [`Self::permission`] for an edit, showing the change it would make.
    pub fn permission_with(
        &self,
        tool: &str,
        summary: &str,
        preview: Option<crate::diff::FileDiff>,
        cancel: &Cancel,
    ) -> Permission {
        self.ask_tool(
            ToolAsk {
                tool: tool.to_string(),
                summary: summary.to_string(),
                preview,
                strict: false,
                scope: None,
                whole: false,
                asks: None,
                ..ToolAsk::default()
            },
            cancel,
        )
    }

    /// Ask about a tool call.
    pub fn ask_tool(&self, ask: ToolAsk, cancel: &Cancel) -> Permission {
        let (reply_tx, reply_rx) = mpsc::channel();
        // Wrapped in the prompt, which scrolls; the cap keeps a pasted
        // blob from filling it. It was 400, and the tail of a longer
        // command was approved unseen. What the cap still cuts is said
        // on the card, at the cut. An edit's whole change rides in
        // `preview`.
        let total = ask.summary.chars().count();
        let mut summary: String = ask.summary.chars().take(CARD_CHARS).collect();
        if total > CARD_CHARS {
            summary.push_str(&format!(
                "\n… cut here: {} more characters are not shown. What you answer is the \
                 whole of it.",
                total - CARD_CHARS
            ));
        }
        let mut record = Asked {
            tool: ask.tool.clone(),
            what: ask.asks.clone().unwrap_or_else(|| summary.clone()),
            strict: ask.strict,
            answer: "none".into(),
            waited_ms: 0,
            at: crate::event::now_ms(),
        };
        let opened = std::time::Instant::now();
        let req = UserRequest::Permission {
            tool: ask.tool,
            summary,
            preview: ask.preview.map(Box::new),
            strict: ask.strict,
            scope: ask.scope,
            whole: ask.whole,
            asks: ask.asks,
            reads_only: ask.reads_only,
            no_undo: ask.no_undo,
            reply: reply_tx,
        };
        let outcome = if self.send(req).is_err() {
            WaitOutcome::Gone
        } else {
            wait(&reply_rx, cancel)
        };
        record.waited_ms = u64::try_from(opened.elapsed().as_millis()).unwrap_or(u64::MAX);
        let answer = match outcome {
            WaitOutcome::Ready(Permission::Allow) => {
                record.answer = "allow".into();
                Permission::Allow
            }
            WaitOutcome::Ready(Permission::Always) => {
                record.answer = "always".into();
                Permission::Always
            }
            WaitOutcome::Ready(Permission::Deny(why)) => {
                record.answer = "deny".into();
                Permission::Deny(why.map(|w| w.trim().to_string()).filter(|w| !w.is_empty()))
            }
            // TimedOut is never sent on the reply channel.
            WaitOutcome::Ready(Permission::TimedOut) => {
                record.answer = "timeout".into();
                Permission::TimedOut
            }
            WaitOutcome::TimedOut => {
                record.answer = "timeout".into();
                Permission::TimedOut
            }
            WaitOutcome::Cancelled | WaitOutcome::Gone => {
                record.answer = "none".into();
                Permission::Deny(None)
            }
        };
        if let Ok(mut a) = self.asked.lock() {
            a.push(record);
        }
        answer
    }

    /// Ask the human. Empty string on timeout, disconnect, or cancel.
    pub fn ask(&self, question: &str, options: Vec<String>, cancel: &Cancel) -> String {
        self.ask_as(None, question, options, cancel)
    }

    /// [`Self::ask`] for a question Ryter asks, under `title`.
    pub fn ask_as(
        &self,
        title: Option<&str>,
        question: &str,
        options: Vec<String>,
        cancel: &Cancel,
    ) -> String {
        let (reply_tx, reply_rx) = mpsc::channel();
        let req = UserRequest::Question {
            title: title.map(str::to_string),
            question: question.to_string(),
            options,
            reply: reply_tx,
        };
        if self.send(req).is_err() {
            return String::new();
        }
        match wait(&reply_rx, cancel) {
            WaitOutcome::Ready(v) => v,
            WaitOutcome::TimedOut | WaitOutcome::Cancelled | WaitOutcome::Gone => String::new(),
        }
    }

    /// Ask the user to fill in `form`. Nobody there, the wait over, or the
    /// turn stopped is a cancel.
    pub fn form(
        &self,
        title: Option<&str>,
        message: &str,
        form: crate::form::Form,
        cancel: &Cancel,
    ) -> crate::form::FormReply {
        let (reply_tx, reply_rx) = mpsc::channel();
        let req = UserRequest::Form {
            title: title.map(str::to_string),
            message: message.to_string(),
            form,
            reply: reply_tx,
        };
        if self.send(req).is_err() {
            return crate::form::FormReply::Cancel;
        }
        match wait(&reply_rx, cancel) {
            WaitOutcome::Ready(v) => v,
            WaitOutcome::TimedOut | WaitOutcome::Cancelled | WaitOutcome::Gone => {
                crate::form::FormReply::Cancel
            }
        }
    }

    /// Show the user a plan and wait for their answer. A plan takes reading,
    /// so this waits as long as they take: a prompt's five-minute limit
    /// would reject a plan the user was still on. No answer (the turn was
    /// cancelled, or nobody is there) is a rejection.
    pub fn present_plan(&self, title: &str, plan: &str, cancel: &Cancel) -> PlanAnswer {
        let (reply_tx, reply_rx) = mpsc::channel();
        let req = UserRequest::Plan {
            title: title.to_string(),
            plan: plan.to_string(),
            reply: reply_tx,
        };
        if self.send(req).is_err() {
            return PlanAnswer::Reject;
        }
        loop {
            if cancel.is_cancelled() {
                return PlanAnswer::Reject;
            }
            match reply_rx.recv_timeout(POLL) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return PlanAnswer::Reject,
            }
        }
    }

    /// Show the user how the project runs (its start, ready, test and stop
    /// commands) and wait for their answer, as for a plan. No answer is a
    /// rejection.
    pub fn present_run(
        &self,
        rows: Vec<(String, String)>,
        note: Option<String>,
        cancel: &Cancel,
    ) -> PlanAnswer {
        let (reply_tx, reply_rx) = mpsc::channel();
        let req = UserRequest::Run {
            rows,
            note,
            reply: reply_tx,
        };
        if self.send(req).is_err() {
            return PlanAnswer::Reject;
        }
        loop {
            if cancel.is_cancelled() {
                return PlanAnswer::Reject;
            }
            match reply_rx.recv_timeout(POLL) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return PlanAnswer::Reject,
            }
        }
    }

    fn send(&self, req: UserRequest) -> Result<(), ()> {
        let tx = self.tx.lock().map_err(|_| ())?;
        let card = match &req {
            UserRequest::Permission { tool, .. } => Some(("permission", tool.clone())),
            UserRequest::Question {
                title, question, ..
            } => Some((
                "question",
                title.clone().unwrap_or_else(|| question.clone()),
            )),
            UserRequest::Plan { title, .. } => Some(("plan", title.clone())),
            UserRequest::Form { title, message, .. } => {
                Some(("question", title.clone().unwrap_or_else(|| message.clone())))
            }
            UserRequest::Run { .. } => Some(("run", "how the project runs".to_string())),
            _ => None,
        };
        tx.send(req).map_err(|_| ())?;
        // Beside the card, never in its way: a slow hook doesn't hold the
        // question back, and what it says is not read.
        let hook = self.waiting.lock().ok().and_then(|w| w.clone());
        if let (Some(hook), Some((kind, title))) = (hook, card) {
            std::thread::spawn(move || hook(kind, &title));
        }
        Ok(())
    }
}

/// How a wait for the TUI ended.
enum WaitOutcome<T> {
    Ready(T),
    TimedOut,
    Cancelled,
    Gone,
}

/// Wait for a reply, giving up at the timeout or as soon as the turn is
/// cancelled. Esc used to leave the agent blocked here for five minutes
/// while the screen said "cancelling…".
fn wait<T>(rx: &mpsc::Receiver<T>, cancel: &Cancel) -> WaitOutcome<T> {
    let deadline = std::time::Instant::now() + wait_limit();
    loop {
        if cancel.is_cancelled() {
            return WaitOutcome::Cancelled;
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return WaitOutcome::TimedOut;
        }
        match rx.recv_timeout(left.min(POLL)) {
            Ok(v) => return WaitOutcome::Ready(v),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return WaitOutcome::Gone,
        }
    }
}

/// The most of a call's text a permission card is given: room for any
/// command a person would read, and a bound on a pasted blob. A call
/// longer than this is cut, and the card says where and by how much.
pub const CARD_CHARS: usize = 20_000;

/// What a permission card shows of a call: a command whole, anything else
/// as [`summary_args`] has it. `summary_args` cuts a command at 120
/// characters, which suits a line of the log or a refusal told to the
/// model; the card showed the same cut, so a yes was given to a command
/// whose end had never been on the screen (found 2026-11-11). The card
/// wraps it and scrolls; [`UserIo::ask_tool`] still caps a pasted blob.
pub fn card_args(name: &str, args: &Value) -> String {
    match (name, args.get("command").and_then(Value::as_str)) {
        ("bash", Some(command)) => command.to_string(),
        // The server, the tool, and every argument it is called with.
        ("use_tool", _) => crate::mcp::card_summary(
            args.get("name").and_then(Value::as_str).unwrap_or("?"),
            args.get("arguments"),
        ),
        _ => summary_args(name, args),
    }
}

/// Compact args for a permission line (never dump file bodies).
pub fn summary_args(name: &str, args: &Value) -> String {
    match name {
        "bash" => args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("bash")
            .chars()
            .take(120)
            .collect(),
        "write" | "search_replace" | "read_file" => args
            .get("path")
            .or_else(|| args.get("target_file"))
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_string(),
        "use_tool" => args
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_string(),
        // The fast path shows the whole change: the person approving it is
        // the sign-off, so they must see exactly what they are approving.
        "propose_edit" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("?");
            let why = args.get("reason").and_then(Value::as_str).unwrap_or("");
            let mut s = format!("--- {path}  {why}\n");
            for l in args
                .get("old_string")
                .and_then(Value::as_str)
                .unwrap_or("")
                .lines()
            {
                s.push_str(&format!("-{l}\n"));
            }
            for l in args
                .get("new_string")
                .and_then(Value::as_str)
                .unwrap_or("")
                .lines()
            {
                s.push_str(&format!("+{l}\n"));
            }
            s
        }
        _ => name.to_string(),
    }
}

impl From<Permission> for Decision {
    fn from(p: Permission) -> Self {
        match p {
            Permission::Allow | Permission::Always => Decision::Allow,
            Permission::Deny(_) | Permission::TimedOut => Decision::Deny,
        }
    }
}

/// What the model reads for a `n`: `plain`, the words for a bare no, or
/// — when the person gave a reason — their reason verbatim first, then
/// `plain` for what to do next.
pub fn said_no(plain: &str, reason: Option<&str>) -> String {
    match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(why) => format!("the user said no: {why}\n{plain}"),
        None => plain.to_string(),
    }
}

/// Words for a permission wait that expired: distinct from a real `n`.
pub fn timed_out_waiting(tool: &str, summary: &str) -> String {
    let mins = PERMISSION_WAIT.as_secs() / 60;
    format!(
        "timed out waiting for user ({mins}m) — not a denial: {tool} {summary}. Do not treat \
         silence as a no: carry on without it, or ask again when they are back"
    )
}

/// Shrink the permission wait on this thread until dropped (tests only).
#[cfg(test)]
pub(crate) struct ShortWait(Option<Duration>);

#[cfg(test)]
impl ShortWait {
    /// Wait this many milliseconds before a silence is a timeout.
    pub(crate) fn ms(ms: u64) -> Self {
        let prev = WAIT_OVERRIDE.with(|c| c.replace(Some(Duration::from_millis(ms))));
        Self(prev)
    }
}

#[cfg(test)]
impl Drop for ShortWait {
    fn drop(&mut self) {
        WAIT_OVERRIDE.with(|c| c.set(self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_without_tui_is_deny() {
        let (io, _rx) = UserIo::pair();
        drop(_rx);
        assert_eq!(
            io.permission("bash", "rm -rf x", &Cancel::new()),
            Permission::Deny(None)
        );
        let asked = io.take_asked();
        assert_eq!(asked[0].answer, "none");
    }

    /// Five minutes of silence used to look like `n`. It is a timeout.
    #[test]
    fn silence_is_timed_out_not_deny() {
        let (io, rx) = UserIo::pair();
        let worker = std::thread::spawn(move || {
            // The wait runs on this thread; shrink it here.
            let _short = ShortWait::ms(80);
            let answer = io.permission("bash", "rm probe.sh", &Cancel::new());
            let asked = io.take_asked();
            (answer, asked)
        });
        // Hold the card open; never answer.
        let held = rx.recv().unwrap();
        let (answer, asked) = worker.join().unwrap();
        drop(held);
        assert_eq!(answer, Permission::TimedOut);
        assert_eq!(asked[0].answer, "timeout");
        let words = timed_out_waiting("bash", "rm probe.sh");
        assert!(words.contains("timed out waiting for user"));
        assert!(words.contains("not a denial"));
        assert!(!words.contains("denied by user"));
    }

    /// Review 118, round 1. The card holds a long command up to a cap,
    /// and one past the cap says where it was cut and by how much: the
    /// tail was dropped without a word, on a card whose point is that the
    /// whole command is on it.
    #[test]
    fn a_command_past_the_cards_cap_says_where_it_was_cut() {
        let (io, rx) = UserIo::pair();
        let answer = std::thread::spawn(move || {
            let mut seen = Vec::new();
            while let Ok(UserRequest::Permission { summary, reply, .. }) = rx.recv() {
                seen.push(summary);
                let _ = reply.send(Permission::Deny(None));
            }
            seen
        });
        let short = "echo ".to_string() + &"a".repeat(300);
        let long = "echo ".to_string() + &"b".repeat(CARD_CHARS + 37);
        io.permission("bash", &short, &Cancel::new());
        io.permission("bash", &long, &Cancel::new());
        drop(io);
        let seen = answer.join().unwrap();
        assert_eq!(seen[0], short, "under the cap: as written");
        let (shown, said) = seen[1].split_once('\n').expect("a line saying it was cut");
        assert_eq!(shown.chars().count(), CARD_CHARS);
        assert!(long.starts_with(shown));
        assert!(said.contains("42 more characters are not shown"), "{said}");
    }

    /// Esc while a prompt is open: the tool thread stops waiting at once.
    #[test]
    fn a_cancel_ends_the_wait() {
        let (io, _rx) = UserIo::pair();
        let cancel = Cancel::new();
        let c = cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            c.cancel();
        });
        let started = std::time::Instant::now();
        assert_eq!(io.ask("which?", vec![], &cancel), "");
        assert!(started.elapsed() < Duration::from_secs(2));
        t.join().unwrap();
    }

    #[test]
    fn allow_reaches_the_tool_thread() {
        let (io, rx) = UserIo::pair();
        let worker = std::thread::spawn(move || io.permission("bash", "rm", &Cancel::new()));
        match rx.recv().unwrap() {
            UserRequest::Permission { reply, .. } => {
                reply.send(Permission::Always).unwrap();
            }
            other => panic!("expected permission, got {other:?}"),
        }
        assert_eq!(worker.join().unwrap(), Permission::Always);
    }

    /// A plan is waited on for as long as the user reads it, and no answer
    /// is a rejection: the turn cancelled, or nobody there.
    #[test]
    fn a_plan_waits_for_its_answer() {
        let (io, rx) = UserIo::pair();
        let worker =
            std::thread::spawn(move || io.present_plan("Title", "## Goal", &Cancel::new()));
        match rx.recv().unwrap() {
            UserRequest::Plan { title, plan, reply } => {
                assert_eq!((title.as_str(), plan.as_str()), ("Title", "## Goal"));
                reply.send(PlanAnswer::Adjust("more".into())).unwrap();
            }
            other => panic!("expected a plan, got {other:?}"),
        }
        assert_eq!(worker.join().unwrap(), PlanAnswer::Adjust("more".into()));
        // The panel closed without an answer.
        let (io, rx) = UserIo::pair();
        let worker = std::thread::spawn(move || io.present_plan("T", "p", &Cancel::new()));
        drop(rx.recv().unwrap());
        assert_eq!(worker.join().unwrap(), PlanAnswer::Reject);
        // The turn was cancelled while it was up.
        let (io, rx) = UserIo::pair();
        let cancel = Cancel::new();
        let c = cancel.clone();
        let worker = std::thread::spawn(move || io.present_plan("T", "p", &c));
        let held = rx.recv().unwrap();
        cancel.cancel();
        assert_eq!(worker.join().unwrap(), PlanAnswer::Reject);
        drop(held);
    }
}
