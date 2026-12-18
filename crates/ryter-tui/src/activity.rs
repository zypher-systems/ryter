//! Activity strip: what the model is doing right now (`R-ACT-*`).

use crate::chat::{fmt_elapsed, humanize, wrap};
use crate::view::View;

/// Braille spinner frames at 80 ms (`R-ACT-03`).
pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// The square that turns beside a running turn's status row, a quadrant
/// at a time, every 120 ms.
pub const SQUARE: [&str; 4] = ["◰", "◳", "◲", "◱"];
/// Milliseconds a quadrant holds.
pub const SQUARE_MS: u64 = 120;

/// Per-turn reasoning cap (`R-ACT-12`).
pub const REASONING_CAP: usize = 64 * 1024;
/// Turns of reasoning retained.
pub const REASONING_TURNS: usize = 20;
/// With nothing received for this long, a busy turn is waiting for the
/// model: one that thinks on the server and streams nothing, or a slow
/// provider.
pub const WAIT_AFTER_MS: u64 = 3000;
/// How much of the latest text the ticker shows.
const TICKER_TAIL: usize = 48;

/// Startup / toggle state (`R-ACT-14`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One-line ticker.
    Collapsed,
    /// Scrollable pane.
    Expanded,
    /// Strip hidden; `Reasoning` events discarded.
    Off,
}

impl Mode {
    /// From `[ui] reasoning`.
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "expanded" => Mode::Expanded,
            "off" | "none" | "false" => Mode::Off,
            _ => Mode::Collapsed,
        }
    }
}

/// Phase verb (`R-ACT-04`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    /// No turn yet.
    Idle,
    /// Reasoning stream.
    Thinking,
    /// Token stream.
    Writing,
    /// Tool call.
    Tool(String),
    /// Permission / ask outstanding: waiting for the user.
    Waiting,
    /// Nothing has arrived for [`WAIT_AFTER_MS`]: waiting for the model.
    WaitingModel,
    /// Cancel requested.
    Cancelling,
    /// Turn finished normally.
    Done,
    /// Turn cancelled.
    Stopped,
    /// Turn errored.
    Failed,
}

impl Verb {
    /// The strip's word for the phase.
    pub fn label(&self) -> String {
        match self {
            Verb::Idle => "idle".into(),
            Verb::Thinking => "thinking".into(),
            Verb::Writing => "writing".into(),
            Verb::Tool(t) => t.clone(),
            Verb::Waiting => "waiting for you".into(),
            Verb::WaitingModel => "waiting for the model".into(),
            Verb::Cancelling => "cancelling".into(),
            Verb::Done => "done".into(),
            Verb::Stopped => "stopped".into(),
            Verb::Failed => "failed".into(),
        }
    }

    /// Terminal state.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Verb::Done | Verb::Stopped | Verb::Failed | Verb::Idle)
    }
}

/// Strip state.
#[derive(Debug, Clone, PartialEq)]
pub struct Activity {
    /// Collapsed / expanded / off.
    pub mode: Mode,
    /// Most recent verb.
    pub verb: Verb,
    /// Current activity detail (tool summary).
    pub current: String,
    /// `now_ms` when the turn started.
    pub started_ms: Option<u64>,
    /// Elapsed, frozen at turn end.
    pub elapsed_ms: u64,
    /// Output tokens this turn.
    pub tokens: u64,
    /// True until a `Spend` event confirms the count (`R-ACT-07`).
    pub tokens_estimated: bool,
    /// Spinner frame.
    pub frame: usize,
    /// Tool calls this turn.
    pub tools: u32,
    /// USD this turn when known.
    pub cost: Option<f64>,
    /// Some turn was unpriced.
    pub cost_unknown: bool,
    /// Reasoning pane scroll: the first row shown; `None` follows the tail
    /// (`R-ACT-11`).
    pub scroll: Option<usize>,
    /// The first row of the reasoning pane's last page, as last drawn. How
    /// far down a row can be depends on the pane's width and height, which
    /// only drawing knows, so drawing leaves it here for `Alt+PgUp` to
    /// start from and `Alt+PgDn` to stop at (#202).
    pub tail_start: std::cell::Cell<usize>,
    /// Turn whose reasoning the pane shows.
    pub turn: u64,
    /// Whether any turn has ever run (height 0 otherwise, `R-ACT-01`).
    pub has_history: bool,
    /// The tool call being run, from its call to its result: a reply to a
    /// card during it goes back to `running <tool>`, not to thinking.
    pub tool_in_flight: Option<String>,
    /// `now_ms` of the last delta of any kind: a token, a thought, a tool
    /// call or its result. Nothing for [`WAIT_AFTER_MS`] is waiting.
    pub last_delta_ms: Option<u64>,
    /// The tail of the latest text, single-spaced, for the ticker.
    tail: String,
    /// What the open question asks, while one is open: `allow?`, `plan?`.
    pub ask: Option<String>,
    /// What it is about, in a few words: `edit app/server.js`, a plan's
    /// title. For the sidebar's row under the verb.
    pub ask_about: Option<String>,
}

impl Default for Activity {
    fn default() -> Self {
        Self::new(Mode::Collapsed)
    }
}

impl Activity {
    /// Fresh strip.
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            verb: Verb::Idle,
            current: String::new(),
            started_ms: None,
            elapsed_ms: 0,
            tokens: 0,
            tokens_estimated: true,
            frame: 0,
            tools: 0,
            cost: None,
            cost_unknown: false,
            scroll: None,
            tail_start: std::cell::Cell::new(0),
            turn: 0,
            has_history: false,
            last_delta_ms: None,
            tail: String::new(),
            ask: None,
            ask_about: None,
            tool_in_flight: None,
        }
    }

    /// Turn began.
    pub fn start(&mut self, turn: u64, now_ms: u64) {
        self.verb = Verb::Thinking;
        self.current.clear();
        self.tail.clear();
        self.last_delta_ms = Some(now_ms);
        self.started_ms = Some(now_ms);
        self.elapsed_ms = 0;
        self.tokens = 0;
        self.tokens_estimated = true;
        self.tools = 0;
        self.cost = None;
        self.cost_unknown = false;
        self.scroll = None;
        self.turn = turn;
        self.has_history = true;
        self.tool_in_flight = None;
    }

    /// Turn ended (`R-ACT-08`).
    pub fn finish(&mut self, verb: Verb, tools: Option<u32>, duration_ms: Option<u64>) {
        self.verb = verb;
        if let Some(t) = tools {
            self.tools = t;
        }
        if let Some(d) = duration_ms {
            self.elapsed_ms = d;
        }
        self.started_ms = None;
        self.current.clear();
    }

    /// Advance the spinner and elapsed clock. A turn that has received
    /// nothing for [`WAIT_AFTER_MS`] while it was thinking or writing is
    /// waiting for the model; a tool that is running is not, however long
    /// it takes.
    pub fn tick(&mut self, now_ms: u64) {
        self.frame = (now_ms / 80) as usize % SPINNER.len();
        if let Some(s) = self.started_ms {
            self.elapsed_ms = now_ms.saturating_sub(s);
            let since = now_ms.saturating_sub(self.last_delta_ms.unwrap_or(s));
            if since >= WAIT_AFTER_MS
                && matches!(
                    self.verb,
                    Verb::Thinking | Verb::Writing | Verb::WaitingModel
                )
            {
                self.verb = Verb::WaitingModel;
            }
        }
    }

    /// Something arrived from the model: a token, a thought, a tool call
    /// or its result. The caller sets the verb; this ends any waiting.
    pub fn note_delta(&mut self, now_ms: u64) {
        self.last_delta_ms = Some(now_ms);
        self.ask = None;
        self.ask_about = None;
    }

    /// A question for the user is open: what it asks, in a word or two
    /// (`allow?`, `plan?`, `question`), for the status row.
    pub fn note_ask(&mut self, ask: &str) {
        self.verb = Verb::Waiting;
        self.ask = Some(ask.to_string());
        self.ask_about = None;
    }

    /// The same, with what the question is about for the sidebar.
    pub fn note_ask_about(&mut self, ask: &str, about: &str) {
        self.note_ask(ask);
        let about = about.split_whitespace().collect::<Vec<_>>().join(" ");
        self.ask_about = (!about.is_empty()).then_some(about);
    }

    /// The user answered a card. The quiet clock starts again from here,
    /// and the verb is the tool still running, when there is one, or
    /// thinking while the model takes the answer in.
    pub fn note_reply(&mut self, now_ms: u64) {
        self.last_delta_ms = Some(now_ms);
        self.ask = None;
        self.ask_about = None;
        self.verb = match &self.tool_in_flight {
            Some(t) => Verb::Tool(t.clone()),
            None => Verb::Thinking,
        };
    }

    /// The latest text, for the ticker: its tail, single-spaced.
    pub fn note_text(&mut self, text: &str) {
        for w in text.split_whitespace() {
            if !self.tail.is_empty() {
                self.tail.push(' ');
            }
            self.tail.push_str(w);
        }
        let n = self.tail.chars().count();
        if n > TICKER_TAIL {
            let cut: String = self.tail.chars().skip(n - TICKER_TAIL).collect();
            self.tail = cut;
            self.current = format!("…{}", self.tail);
        } else {
            self.current.clone_from(&self.tail);
        }
    }

    /// A tool's label took the ticker: the next text starts it afresh.
    pub fn note_tool(&mut self, label: &str) {
        self.tail.clear();
        self.current = wrap::truncate(label, 48);
    }

    /// The verb alone, as the status row and the sidebar both say it:
    /// `thinking`, `running <tool>`, `waiting for you · allow?`.
    pub fn verb_text(&self) -> String {
        match (&self.verb, &self.ask) {
            (Verb::Tool(t), _) => format!("running {t}"),
            (Verb::Waiting, Some(ask)) => format!("waiting for you · {ask}"),
            (v, _) => v.label(),
        }
    }

    /// The status row's words for a busy turn: what it is doing, for how
    /// long, and how much it has produced. Narrow, the tokens go first,
    /// then the time.
    pub fn status(&self, width: usize) -> String {
        let mut parts = vec![self.verb_text()];
        if width >= 32 {
            parts.push(fmt_elapsed(self.elapsed_ms / 1000));
        }
        if width >= 48 && self.tokens > 0 {
            parts.push(format!("{} tokens", humanize(self.tokens)));
        }
        parts.join(" · ")
    }

    /// Whether a turn is in flight from the strip's point of view.
    pub fn busy(&self) -> bool {
        self.started_ms.is_some()
    }

    /// Toggle collapsed ↔ expanded (`Ctrl+R`). `Off` becomes collapsed.
    pub fn toggle(&mut self) {
        self.mode = match self.mode {
            Mode::Collapsed | Mode::Off => Mode::Expanded,
            Mode::Expanded => Mode::Collapsed,
        };
    }
}

/// Append reasoning for `turn`, honoring the caps (`R-ACT-12`).
pub fn push_reasoning(view: &mut View, turn: u64, text: &str) {
    let buf = view.reasoning.entry(turn).or_default();
    if buf.len() < REASONING_CAP {
        let room = REASONING_CAP - buf.len();
        let take: String = text.chars().take(room).collect();
        buf.push_str(&take);
    }
    while view.reasoning.len() > REASONING_TURNS {
        let Some(&oldest) = view.reasoning.keys().next() else {
            break;
        };
        view.reasoning.remove(&oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing received for three seconds while thinking is waiting for
    /// the model; a delta ends it; a tool that runs long is not waiting.
    #[test]
    fn waiting_for_the_model_after_three_quiet_seconds() {
        let mut a = Activity::new(Mode::Collapsed);
        a.start(1, 1000);
        a.tick(3_900);
        assert_eq!(a.verb, Verb::Thinking);
        a.tick(4_000);
        assert_eq!(a.verb, Verb::WaitingModel);
        assert_eq!(a.status(80), "waiting for the model · 0:03");
        a.note_delta(4_100);
        a.verb = Verb::Writing;
        a.tokens = 1200;
        a.tick(6_000);
        assert_eq!(a.verb, Verb::Writing);
        assert_eq!(a.status(80), "writing · 0:05 · 1.2k tokens");
        assert_eq!(a.status(40), "writing · 0:05");
        assert_eq!(a.status(30), "writing");
        a.verb = Verb::Tool("cargo test".into());
        a.tick(60_000);
        assert_eq!(
            a.verb,
            Verb::Tool("cargo test".into()),
            "a long tool is not waiting"
        );
        assert_eq!(a.status(80), "running cargo test · 0:59 · 1.2k tokens");
        a.verb = Verb::Waiting;
        assert_eq!(a.status(80), "waiting for you · 0:59 · 1.2k tokens");
    }

    /// The ticker shows the tail of the latest text, single-spaced, and a
    /// tool's label takes it over until the next text.
    #[test]
    fn the_ticker_follows_the_latest_text() {
        let mut a = Activity::new(Mode::Collapsed);
        a.start(1, 0);
        a.note_text("The user wants\nthe loop   wired.");
        assert_eq!(a.current, "The user wants the loop wired.");
        a.note_text(" I should read run.rs first, then the tests, then write.");
        assert!(a.current.starts_with('…'), "{}", a.current);
        assert!(
            a.current.ends_with("then the tests, then write."),
            "{}",
            a.current
        );
        assert!(a.current.chars().count() <= 49);
        a.note_tool("read src/run.rs");
        assert_eq!(a.current, "read src/run.rs");
        a.note_text("Now the tests.");
        assert_eq!(a.current, "Now the tests.");
    }

    /// A card answered while a tool runs goes back to `running <tool>`,
    /// and the quiet clock starts from the answer, so a long command after
    /// a yes is never called waiting for the model.
    #[test]
    fn a_reply_keeps_the_running_tool_and_restarts_the_quiet_clock() {
        let mut a = Activity::new(Mode::Collapsed);
        a.start(1, 0);
        a.note_delta(0);
        a.verb = Verb::Tool("bash".into());
        a.tool_in_flight = Some("bash".into());
        // The card opens at 1 s and is answered at 5 s: four quiet seconds.
        a.note_ask("allow?");
        assert_eq!(a.status(80), "waiting for you · allow? · 0:00");
        a.tick(5_000);
        a.note_reply(5_000);
        assert!(
            matches!(a.verb, Verb::Tool(ref t) if t == "bash"),
            "{:?}",
            a.verb
        );
        a.tick(7_900);
        assert!(
            matches!(a.verb, Verb::Tool(_)),
            "a running tool is never waiting"
        );
        // Its result: thinking, and the wait is judged from the answer.
        a.tool_in_flight = None;
        a.verb = Verb::Thinking;
        a.note_delta(8_000);
        a.tick(10_900);
        assert_eq!(a.verb, Verb::Thinking);
        a.tick(11_000);
        assert_eq!(a.verb, Verb::WaitingModel);
        // With no tool in flight, a reply means thinking, clock restarted.
        let mut b = Activity::new(Mode::Collapsed);
        b.start(1, 0);
        b.note_delta(0);
        b.note_ask("plan?");
        b.tick(9_000);
        b.note_reply(9_000);
        assert_eq!(b.verb, Verb::Thinking);
        b.tick(11_900);
        assert_eq!(b.verb, Verb::Thinking);
        b.tick(12_000);
        assert_eq!(b.verb, Verb::WaitingModel);
    }
}
