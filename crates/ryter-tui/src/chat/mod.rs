//! Chat transcript: message model and per-message rendering (`R-CHAT-*`).
//!
//! `Message` replaces the old `LogLine`. Every message opens with a speaker
//! header row; bodies are left-aligned for every kind (`R-CHAT-09`).

pub mod cache;
pub mod diff;
pub mod highlight;
pub mod layout;
pub mod markdown;
pub mod toolview;
pub mod wrap;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::Theme;

/// Last path segment of a model id (`anthropic/claude-sonnet-4.6` → `claude-sonnet-4.6`).
pub fn short_model(id: &str) -> &str {
    id.rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
}

/// Wall-clock instant with a fixed UTC offset, enough for `HH:MM` headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OffsetTimestamp {
    /// Seconds since the Unix epoch.
    pub epoch_secs: u64,
    /// Local offset from UTC in seconds.
    pub offset_secs: i32,
}

impl OffsetTimestamp {
    /// Now, at the given offset.
    pub fn now(offset_secs: i32) -> Self {
        let epoch_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            epoch_secs,
            offset_secs,
        }
    }

    /// From a unix-millisecond string (session metadata).
    pub fn from_millis(ms: u64, offset_secs: i32) -> Self {
        Self {
            epoch_secs: ms / 1000,
            offset_secs,
        }
    }

    /// `HH:MM` in local time.
    pub fn hhmm(self) -> String {
        let local = i64::try_from(self.epoch_secs).unwrap_or(0) + i64::from(self.offset_secs);
        let day = local.rem_euclid(86_400);
        format!("{:02}:{:02}", day / 3600, (day % 3600) / 60)
    }
}

/// Outcome of a tool call for its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    /// In flight.
    Running,
    /// Returned normally.
    Ok,
    /// Returned an error payload.
    Error,
    /// Never ran, or never came back: a resumed session's call the turn
    /// stopped before.
    Stopped,
}

/// Severity of a system message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemLevel {
    /// Neutral.
    Info,
    /// Attention.
    Warn,
    /// Failure.
    Error,
    /// A dim horizontal rule with the body centred in it (`R-EVT-04`).
    Rule,
    /// A report handed in from somewhere else: the tester's, in the
    /// conversation the other hats share. `failed` picks its colour.
    Report {
        /// Something in it failed.
        failed: bool,
    },
    /// What a turn came to, closing it on the ledger: `✓ 4 tools · 1 file
    /// (+9 −1) · 0:12 · $0.004`. The folded form of a finished turn shows it.
    Receipt,
}

/// Who or what produced a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageKind {
    /// The person at the keyboard.
    User,
    /// The model's reply.
    Assistant {
        /// Model id.
        model: String,
    },
    /// Collapsed tool row.
    Tool {
        /// Tool name.
        name: String,
        /// Outcome.
        status: ToolStatus,
    },
    /// TUI / slash output.
    System {
        /// Severity.
        level: SystemLevel,
    },
}

/// Metadata for the header's right side.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MessageMeta {
    /// USD for this message when known. Never print `$0.00` for unknown.
    pub cost: Option<f64>,
    /// Elapsed for tools / turns.
    pub duration_ms: Option<u64>,
    /// What a tool step came to: `new · 48 lines`, `✓ 12 passed`, `✗ exit 1`.
    pub detail: Option<String>,
    /// Secondary label: a tool's summary.
    pub label: Option<String>,
    /// Provider tool-call id (to match `ToolResult`).
    pub tool_id: Option<String>,
    /// What an edit did to its file, measured by the tool.
    pub diff: Option<Box<ryter_core::diff::FileDiff>>,
    /// The hat the agent was in when this was said: a model's words are
    /// named in that hat's color.
    pub hat: Option<ryter_core::Role>,
    /// A tool step's whole output, saved because it was too long for the
    /// model: the file and its size (`AgentEvent::ToolOutputSaved`).
    pub saved: Option<(String, u64)>,
    /// How many secret values its result had masked
    /// (`AgentEvent::ToolMasked`, 0.80.0); a lookups row adds up its reads'.
    pub masked: usize,
    /// Images and PDFs the message carried, as both screens say them:
    /// `[image: shot.png · 212 KB]` (`MediaInfo::tag`).
    pub media: Vec<String>,
    /// The screen a `view_terminal_app` step read, row by row: drawn under
    /// its row, folded to its first rows until `^O` shows it whole.
    pub screen: Option<String>,
    /// Said aside from the turns: a message sent while a turn ran, or the
    /// compaction's extract of earlier context. `Ctrl+F` finds words in it,
    /// but `/sessions`' search does not, so a hit opened from there counts
    /// its match without it (`find::open_at`).
    pub aside: bool,
}

/// One transcript entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Monotonic, stable across re-render.
    pub id: u64,
    /// Groups a user message with everything it caused.
    pub turn: u64,
    /// Speaker.
    pub kind: MessageKind,
    /// Raw markdown / text, mutated during streaming.
    pub body: String,
    /// Wall clock for the header.
    pub at: OffsetTimestamp,
    /// Cost, duration, labels.
    pub meta: MessageMeta,
    /// Bumped on every mutation; render-cache key.
    pub rev: u64,
}

impl Message {
    /// Append streamed text (`R-CHAT-03`).
    pub fn append(&mut self, text: &str) {
        self.body.push_str(text);
        self.rev += 1;
    }

    /// Replace the body.
    pub fn set_body(&mut self, text: String) {
        self.body = text;
        self.rev += 1;
    }

    /// Mutate metadata and invalidate.
    pub fn touch(&mut self) {
        self.rev += 1;
    }

    /// True when `other` continues this speaker in the same turn (`R-CHAT-08`).
    pub fn same_speaker(&self, other: &Self) -> bool {
        if self.turn != other.turn {
            return false;
        }
        match (&self.kind, &other.kind) {
            (MessageKind::User, MessageKind::User) => true,
            (MessageKind::Assistant { model: a }, MessageKind::Assistant { model: b }) => a == b,
            _ => false,
        }
    }

    /// Display name for the header (`R-CHAT-06`).
    pub fn speaker(&self, username: &str) -> String {
        match &self.kind {
            MessageKind::User => wrap::truncate(username, 20),
            MessageKind::Assistant { model } => short_model(model).to_string(),
            MessageKind::Tool { name, .. } => name.clone(),
            MessageKind::System { level } => match level {
                SystemLevel::Info => "system".into(),
                SystemLevel::Warn => "warning".into(),
                SystemLevel::Error => "error".into(),
                SystemLevel::Report { .. } => "test".into(),
                SystemLevel::Rule | SystemLevel::Receipt => String::new(),
            },
        }
    }

    /// Leading glyph. Non-color companion for every colored state (`R-THEME-09`).
    pub fn glyph(&self) -> &'static str {
        match &self.kind {
            MessageKind::User => "",
            MessageKind::Assistant { .. } => "",
            MessageKind::Tool { status, .. } => match status {
                ToolStatus::Running => "◌ ",
                ToolStatus::Ok => "· ",
                ToolStatus::Error => "! ",
                ToolStatus::Stopped => "– ",
            },
            MessageKind::System { level } => match level {
                SystemLevel::Info => "· ",
                SystemLevel::Warn => "! ",
                SystemLevel::Error => "✕ ",
                SystemLevel::Report { .. } => "▣ ",
                SystemLevel::Rule | SystemLevel::Receipt => "",
            },
        }
    }

    /// Accent color for the speaker name.
    pub fn accent(&self, theme: Theme) -> Color {
        match &self.kind {
            MessageKind::User => theme.user,
            // Neutral under every hat: the hat that is on is the screen's
            // one accent, and the conversation keeps out of it.
            MessageKind::Assistant { .. } => theme.assistant,
            MessageKind::Tool { status, .. } => match status {
                ToolStatus::Error => theme.error,
                _ => theme.tool,
            },
            MessageKind::System { level } => match level {
                SystemLevel::Info | SystemLevel::Rule | SystemLevel::Receipt => theme.dim,
                SystemLevel::Warn => theme.warn,
                SystemLevel::Error => theme.error,
                SystemLevel::Report { failed: true } => theme.error,
                SystemLevel::Report { failed: false } => theme.success,
            },
        }
    }

    /// One-line collapsed form for the sticky header (`R-SCROLL-04`).
    pub fn collapsed(&self, width: usize) -> String {
        let first = self
            .body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        wrap::truncate(first, width)
    }

    /// Right-side metadata (`R-CHAT-07`).
    pub fn meta_text(&self, timestamps: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        match &self.kind {
            MessageKind::Tool { .. } => {
                if let Some(d) = self.meta.detail.as_ref().filter(|d| !d.is_empty()) {
                    parts.push(d.clone());
                }
                if let Some(ms) = self.meta.duration_ms {
                    parts.push(fmt_duration(ms));
                }
            }
            MessageKind::User | MessageKind::System { .. } => {
                if timestamps {
                    parts.push(self.at.hhmm());
                }
            }
            MessageKind::Assistant { .. } => {
                // A reply's cost is on `/spend`, not in the chat (2026-11-26).
                if timestamps {
                    parts.push(self.at.hhmm());
                }
            }
        }
        parts.join("  ")
    }
}

/// What one turn cost: `$0.004`, `<$0.001`, `$0.12`. A turn is often a
/// fraction of a cent, which `$0.00` would hide.
pub fn turn_usd(c: f64) -> String {
    ryter_core::format_usd_fine(c)
}

/// `0.2s` / `12s` / `1:04` for tool durations.
pub fn fmt_duration(ms: u64) -> String {
    if ms < 10_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if ms < 60_000 {
        format!("{}s", ms / 1000)
    } else {
        fmt_elapsed(ms / 1000)
    }
}

/// `M:SS` from seconds (`R-ACT-06`).
pub fn fmt_elapsed(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Humanized token count: `842`, `1.2k`, `192k`, `1.5M` (`R-ACT-07`).
pub fn humanize(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 10_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else if n < 1_000_000 {
        format!("{}k", n / 1000)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

/// Rendering knobs for one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderOpts {
    /// Pane width in columns.
    pub width: usize,
    /// Show `HH:MM`.
    pub timestamps: bool,
    /// Line numbers in code blocks.
    pub line_numbers: bool,
    /// Resolved username.
    pub username: String,
    /// File extension guessed from the previous tool row (`R-SYN-04`).
    pub lang_hint: Option<String>,
    /// Omit the header (continuation of the same speaker).
    pub continuation: bool,
    /// Diff rows shown under an edit; the rest fold into one line.
    pub diff_rows: usize,
    /// The conversation's timeline style (the ledger's, which the
    /// workspace kept): the gutter carries the time and the speaker mark,
    /// so headers drop them and tool rows lead to their result.
    pub ledger: bool,
}

/// Render one message to rows. The first row is the speaker header unless
/// `opts.continuation`.
pub fn render_message(msg: &Message, opts: &RenderOpts, theme: Theme) -> Vec<Line<'static>> {
    let width = opts.width.max(12);
    let mut out: Vec<Line<'static>> = Vec::new();
    if let MessageKind::System {
        level: SystemLevel::Receipt,
    } = msg.kind
    {
        let text = wrap::truncate(msg.body.trim(), width);
        out.push(Line::from(Span::styled(text, theme.muted())));
        return out;
    }
    if let MessageKind::System {
        level: SystemLevel::Rule,
    } = msg.kind
    {
        // `── transcript compacted · 180k → 42k tokens ──` (`R-EVT-04`).
        let label = wrap::truncate(msg.body.trim(), width.saturating_sub(6));
        let fill = width.saturating_sub(wrap::width(&label) + 2);
        let left = fill / 2;
        let right = fill - left;
        let text = format!("{} {label} {}", "─".repeat(left), "─".repeat(right));
        out.push(Line::from(Span::styled(text, theme.muted())));
        return out;
    }
    // On the ledger a notice is its text, marked `·` in the gutter; the
    // `system` header row said nothing the mark doesn't.
    let ledger_note = opts.ledger && matches!(msg.kind, MessageKind::System { .. });
    if !opts.continuation && !ledger_note {
        out.push(header_row(msg, opts, theme, width));
    }
    let is_tool = matches!(msg.kind, MessageKind::Tool { .. });
    if let (true, Some(diff)) = (is_tool, msg.meta.diff.as_deref()) {
        let inner = width.saturating_sub(2).max(8);
        for row in diff::render(diff, opts.diff_rows, inner, theme) {
            let mut spans = vec![Span::styled("  ", theme.body())];
            spans.extend(row.spans);
            out.push(Line::from(spans));
        }
    }
    if is_tool && msg.body.trim().is_empty() {
        out.extend(screen_rows(msg, opts, theme, width));
        out.extend(media_rows(msg, "", theme.body(), theme, width));
        out.extend(saved_row(msg, opts, theme, width));
        out.extend(masked_row(msg, opts, theme, width));
        return out;
    }
    // Bodies indent one column; user bodies carry a `▎` rule (`R-CHAT-10`).
    let (gutter, gutter_style) = match msg.kind {
        // On the ledger the spine is the gutter, for every speaker.
        _ if opts.ledger => ("", theme.body()),
        MessageKind::User => ("▎", Style::default().fg(theme.user).bg(theme.bg)),
        _ => (" ", theme.body()),
    };
    let inner = width.saturating_sub(2).max(8);
    let body_rows: Vec<Line<'static>> = match &msg.kind {
        MessageKind::User => markdown::render_inline_only(&msg.body, inner, theme),
        MessageKind::Assistant { .. } => {
            let md = markdown::MdOptions {
                width: inner,
                line_numbers: opts.line_numbers,
                lang_hint: opts.lang_hint.clone(),
            };
            markdown::render(&msg.body, &md, theme)
        }
        // Tool bodies: `- ` removed, `+ ` added, `! ` failure output, else plain.
        MessageKind::Tool { .. } => msg
            .body
            .lines()
            .flat_map(|line| {
                let (text, style) = if let Some(rest) = line.strip_prefix("! ") {
                    (rest.to_string(), theme.on_bg(theme.error))
                } else if line.starts_with("- ") {
                    (line.to_string(), theme.on_bg(theme.error))
                } else if line.starts_with("+ ") {
                    (line.to_string(), theme.on_bg(theme.success))
                } else {
                    (line.to_string(), theme.muted())
                };
                linked_rows(&text, inner, style)
            })
            .collect(),
        MessageKind::System { .. } => {
            let style = match &msg.kind {
                MessageKind::System {
                    level: SystemLevel::Error,
                } => theme.on_bg(theme.error),
                MessageKind::System {
                    level: SystemLevel::Warn,
                } => theme.on_bg(theme.warn),
                _ => theme.muted(),
            };
            linked_rows(&msg.body, inner, style)
        }
    };
    for row in body_rows {
        let mut spans = if gutter.is_empty() {
            Vec::new()
        } else {
            vec![
                Span::styled(gutter, gutter_style),
                Span::styled(" ", theme.body()),
            ]
        };
        spans.extend(row.spans);
        out.push(Line::from(spans));
    }
    if is_tool {
        out.extend(screen_rows(msg, opts, theme, width));
    }
    out.extend(media_rows(msg, gutter, gutter_style, theme, width));
    if is_tool {
        out.extend(saved_row(msg, opts, theme, width));
        out.extend(masked_row(msg, opts, theme, width));
    }
    out
}

/// Rows of a viewed screen shown before the rest folds, unless `^O`
/// shows every step whole.
pub const SCREEN_ROWS: usize = 8;

/// The screen a `view_terminal_app` step read, as it stood: each row cut at
/// the chat's width, never wrapped, behind a rule so it reads as a screen.
/// Folded to its first rows; `^O` shows it whole, as it does an edit.
fn screen_rows(msg: &Message, opts: &RenderOpts, theme: Theme, width: usize) -> Vec<Line<'static>> {
    let Some(screen) = msg.meta.screen.as_deref() else {
        return Vec::new();
    };
    let lead = if opts.ledger { "  │ " } else { "    │ " };
    let inner = width.saturating_sub(wrap::width(lead)).max(8);
    let rows: Vec<&str> = screen.split('\n').collect();
    let whole = opts.diff_rows == usize::MAX || rows.len() <= SCREEN_ROWS + 1;
    let shown = if whole { rows.len() } else { SCREEN_ROWS };
    let mut out: Vec<Line<'static>> = rows[..shown]
        .iter()
        .map(|row| {
            let row = wrap::truncate(&wrap::expand_tabs(row), inner);
            Line::from(vec![
                Span::styled(lead, theme.muted()),
                Span::styled(row, theme.body()),
            ])
        })
        .collect();
    if !whole {
        let more = rows.len() - shown;
        out.push(Line::from(Span::styled(
            format!(
                "{}… {more} more row{} · ^O shows the whole screen",
                &lead[..lead.len() - "│ ".len()],
                if more == 1 { "" } else { "s" }
            ),
            theme.muted(),
        )));
    }
    out
}

/// The images and PDFs a message carried, one row each under its body:
/// `[image: shot.png · 212 KB]`, in the tool color.
fn media_rows(
    msg: &Message,
    gutter: &'static str,
    gutter_style: Style,
    theme: Theme,
    width: usize,
) -> Vec<Line<'static>> {
    let inner = width.saturating_sub(2).max(8);
    msg.meta
        .media
        .iter()
        .map(|tag| {
            let mut spans = if gutter.is_empty() {
                Vec::new()
            } else {
                vec![
                    Span::styled(gutter, gutter_style),
                    Span::styled(" ", theme.body()),
                ]
            };
            spans.push(Span::styled(
                wrap::truncate(tag, inner),
                theme.on_bg(theme.tool),
            ));
            Line::from(spans)
        })
        .collect()
}

/// Plain text wrapped to `width` in one style, as `wrap::wrap_plain` wraps
/// it, with each web address in it marked a link (`crate::links`): a
/// terminal that knows OSC 8 opens it on a click, the whole address even
/// where it wraps.
fn linked_rows(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let urls = crate::links::find_urls(line);
        if urls.is_empty() {
            out.extend(
                wrap::wrap_plain(line, width)
                    .into_iter()
                    .map(|l| Line::from(Span::styled(l, style))),
            );
            continue;
        }
        let mut chunks = Vec::new();
        let mut at = 0;
        for (a, b) in urls {
            if a > at {
                chunks.push(wrap::Chunk::new(&line[at..a], style));
            }
            chunks.push(wrap::Chunk::new(
                &line[a..b],
                crate::links::tag(style, &line[a..b]),
            ));
            at = b;
        }
        if at < line.len() {
            chunks.push(wrap::Chunk::new(&line[at..], style));
        }
        out.extend(wrap::wrap_styled(&chunks, width).into_iter().map(|row| {
            Line::from(
                row.into_iter()
                    .map(|c| Span::styled(c.text, c.style))
                    .collect::<Vec<_>>(),
            )
        }));
    }
    if out.is_empty() {
        out.push(Line::from(Span::styled(String::new(), style)));
    }
    out
}

/// What a key opens a tool step's saved output with, said under its row.
pub const SAVED_OUTPUT_KEY: &str = "⏎ on an empty prompt opens it";

/// A tool step whose whole output was saved says so under it, in the
/// window's words (`full output saved (48 KB)`), and how to open it.
fn saved_row(
    msg: &Message,
    opts: &RenderOpts,
    theme: Theme,
    width: usize,
) -> Option<Line<'static>> {
    let (_, bytes) = msg.meta.saved.as_ref()?;
    let said = ryter_app::wording::saved_output(*bytes);
    // In line with the step's output lines above it.
    let lead = if opts.ledger { "  " } else { "    " };
    let inner = width.saturating_sub(wrap::width(lead));
    let said = wrap::truncate(&said, inner);
    let room = inner.saturating_sub(wrap::width(&said));
    let mut spans = vec![
        Span::styled(lead, theme.body()),
        Span::styled(said, Style::default().fg(theme.accent).bg(theme.bg)),
    ];
    let key = format!(" · {SAVED_OUTPUT_KEY}");
    if wrap::width(&key) <= room {
        spans.push(Span::styled(key, theme.muted()));
    }
    Some(Line::from(spans))
}

/// A tool step whose result had secret values masked says how many, under
/// it, in the window's words (`2 values masked`).
fn masked_row(
    msg: &Message,
    opts: &RenderOpts,
    theme: Theme,
    width: usize,
) -> Option<Line<'static>> {
    if msg.meta.masked == 0 {
        return None;
    }
    let said = ryter_app::wording::masked(msg.meta.masked);
    let lead = if opts.ledger { "  " } else { "    " };
    let inner = width.saturating_sub(wrap::width(lead));
    Some(Line::from(vec![
        Span::styled(lead, theme.body()),
        Span::styled(wrap::truncate(&said, inner), theme.muted()),
    ]))
}

fn header_row(msg: &Message, opts: &RenderOpts, theme: Theme, width: usize) -> Line<'static> {
    if opts.ledger {
        return ledger_header(msg, opts, theme, width);
    }
    let accent = msg.accent(theme);
    let name_style = Style::default()
        .fg(accent)
        .bg(theme.bg)
        .add_modifier(Modifier::BOLD);
    let glyph = msg.glyph();
    let name = msg.speaker(&opts.username);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    if !glyph.is_empty() {
        spans.push(Span::styled(
            glyph,
            Style::default().fg(accent).bg(theme.bg),
        ));
        used += wrap::width(glyph);
    }
    spans.push(Span::styled(name.clone(), name_style));
    used += wrap::width(&name);
    let meta = msg.meta_text(opts.timestamps);
    let meta_w = wrap::width(&meta);
    let mut label = msg.meta.label.clone().unwrap_or_default();
    if !label.is_empty() {
        let room = width.saturating_sub(used + meta_w + 4);
        label = wrap::truncate(&label, room);
        if !label.is_empty() {
            spans.push(Span::styled(format!("  {label}"), theme.muted()));
            used += 2 + wrap::width(&label);
        }
    }
    if meta_w > 0 && used + meta_w < width {
        let pad = width - used - meta_w;
        spans.push(Span::styled(" ".repeat(pad), theme.body()));
        spans.push(Span::styled(meta, theme.muted()));
    }
    Line::from(spans)
}

/// A header on the ledger. The gutter holds the time and the mark (`●`, `◆`,
/// `├─`), so a user header is just the name, a model header its name and
/// cost, and a tool row `edit   src/config.rs          +9 −1`: the verb in a
/// fixed column, then what it touched, and what came of it at the row's end.
fn ledger_header(msg: &Message, opts: &RenderOpts, theme: Theme, width: usize) -> Line<'static> {
    let accent = msg.accent(theme);
    let bold = Style::default()
        .fg(accent)
        .bg(theme.bg)
        .add_modifier(Modifier::BOLD);
    match &msg.kind {
        MessageKind::Tool { name, status } => {
            let verb_style = match status {
                ToolStatus::Error => theme.on_bg(theme.error),
                _ => theme.muted(),
            };
            let verb = format!("{:<7}", wrap::truncate(name, 7));
            // What came of it, and how long it took when that was long
            // enough to notice: `0.0s` on every edit says nothing.
            let mut meta: Vec<String> = Vec::new();
            if let Some(d) = msg.meta.detail.as_ref().filter(|d| !d.is_empty()) {
                meta.push(d.clone());
            }
            if let Some(ms) = msg.meta.duration_ms.filter(|ms| *ms >= 1000) {
                meta.push(fmt_duration(ms));
            }
            let meta = meta.join("  ");
            let meta_w = wrap::width(&meta);
            // The label repeats the verb (`read src/a.rs`); the column shows it.
            let label = msg.meta.label.clone().unwrap_or_default();
            let label = label
                .strip_prefix(name.as_str())
                .map(str::trim_start)
                .unwrap_or(&label)
                .to_string();
            let room = width.saturating_sub(7 + meta_w + 3);
            let label = wrap::truncate(&label, room);
            let used = 7 + wrap::width(&label);
            let mut spans = vec![
                Span::styled(verb, verb_style),
                Span::styled(label, theme.body()),
            ];
            if meta_w > 0 && used + meta_w + 2 <= width {
                spans.push(Span::styled(
                    " ".repeat(width - used - meta_w),
                    theme.body(),
                ));
                let meta_style = if meta.starts_with('✓') {
                    theme.on_bg(theme.success)
                } else if meta.starts_with('✗') || matches!(status, ToolStatus::Error) {
                    theme.on_bg(theme.error)
                } else {
                    theme.muted()
                };
                spans.push(Span::styled(meta, meta_style));
            }
            Line::from(spans)
        }
        MessageKind::User => Line::from(Span::styled(msg.speaker(&opts.username), bold)),
        _ => {
            let name = msg.speaker(&opts.username);
            let mut spans = vec![Span::styled(name.clone(), bold)];
            let used = wrap::width(&name);
            if let Some(label) = msg.meta.label.as_ref().filter(|l| !l.is_empty()) {
                let label = wrap::truncate(label, width.saturating_sub(used + 14));
                spans.push(Span::styled(format!(" · {label}"), theme.muted()));
            }
            Line::from(spans)
        }
    }
}

/// Best-effort file extension from a tool summary like `read src/main.rs`.
pub fn lang_hint_from_tool(msg: &Message) -> Option<String> {
    if !matches!(msg.kind, MessageKind::Tool { .. }) {
        return None;
    }
    let label = msg.meta.label.as_deref()?;
    label
        .split_whitespace()
        .rev()
        .find_map(highlight::lang_from_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn msg(kind: MessageKind, body: &str) -> Message {
        Message {
            id: 1,
            turn: 1,
            kind,
            body: body.into(),
            at: OffsetTimestamp {
                epoch_secs: 70_920,
                offset_secs: 0,
            },
            meta: MessageMeta::default(),
            rev: 0,
        }
    }

    fn opts(width: usize) -> RenderOpts {
        RenderOpts {
            width,
            timestamps: true,
            line_numbers: true,
            username: "Dusty".into(),
            lang_hint: None,
            continuation: false,
            diff_rows: diff::DEFAULT_ROWS,
            ledger: false,
        }
    }

    /// A viewed screen is drawn as it stood, cut and never wrapped, folded
    /// to its first rows until `^O` shows it whole.
    #[test]
    fn a_viewed_screen_folds_until_ctrl_o() {
        let mut m = msg(
            MessageKind::Tool {
                name: "viewed".into(),
                status: ToolStatus::Ok,
            },
            "",
        );
        m.meta.label = Some("screen 80×24".into());
        let rows: Vec<String> = (1..=12).map(|i| format!("row {i}")).collect();
        m.meta.screen = Some(rows.join("\n"));
        let folded: Vec<String> = render_message(&m, &opts(60), Theme::truecolor_dark())
            .iter()
            .map(text)
            .collect();
        assert_eq!(folded[1], "    │ row 1");
        assert_eq!(folded[SCREEN_ROWS], format!("    │ row {SCREEN_ROWS}"));
        assert_eq!(
            folded[SCREEN_ROWS + 1],
            "    … 4 more rows · ^O shows the whole screen"
        );
        assert_eq!(folded.len(), SCREEN_ROWS + 2);
        let mut whole = opts(60);
        whole.diff_rows = usize::MAX;
        let shown: Vec<String> = render_message(&m, &whole, Theme::truecolor_dark())
            .iter()
            .map(text)
            .collect();
        assert_eq!(shown.len(), 13);
        assert_eq!(shown[12], "    │ row 12");
        // A wide row is cut at the chat's width, not wrapped.
        m.meta.screen = Some("x".repeat(200));
        let cut = render_message(&m, &opts(40), Theme::truecolor_dark());
        assert_eq!(cut.len(), 2);
    }

    #[test]
    fn timestamps_and_offsets() {
        let t = OffsetTimestamp {
            epoch_secs: 0,
            offset_secs: -4 * 3600,
        };
        assert_eq!(t.hhmm(), "20:00");
    }

    #[test]
    fn user_header_is_left_aligned_with_rule() {
        let m = msg(MessageKind::User, "add a --json flag");
        let rows = render_message(&m, &opts(60), Theme::truecolor_dark());
        assert!(
            rows[0].spans[0].content.starts_with("Dusty"),
            "{:?}",
            text(&rows[0])
        );
        assert!(text(&rows[0]).ends_with("19:42"));
        assert!(text(&rows[1]).starts_with("▎ add a --json flag"));
        // A user typing `# TODO` does not get a heading (R-MD-12).
        let m = msg(MessageKind::User, "# TODO");
        let rows = render_message(&m, &opts(60), Theme::truecolor_dark());
        assert!(text(&rows[1]).contains("# TODO"));
        assert_eq!(rows.len(), 2);
    }

    /// A reply's header names the model and the time, never a cost: what a
    /// reply cost is on `/spend` (2026-11-26).
    #[test]
    fn assistant_header_shows_no_cost() {
        let mut m = msg(
            MessageKind::Assistant {
                model: "x/grok-4.6".into(),
            },
            "hi",
        );
        let rows = render_message(&m, &opts(60), Theme::truecolor_dark());
        let h = text(&rows[0]);
        assert!(h.starts_with("grok-4.6"));
        assert!(!h.contains('$'), "{h}");
        m.meta.cost = Some(0.012);
        let rows = render_message(&m, &opts(60), Theme::truecolor_dark());
        let h = text(&rows[0]);
        assert!(h.ends_with("19:42") && !h.contains('$'), "{h}");
    }

    #[test]
    fn tool_row_is_a_single_header() {
        let mut m = msg(
            MessageKind::Tool {
                name: "read".into(),
                status: ToolStatus::Ok,
            },
            "",
        );
        m.meta.label = Some("read Cargo.toml".into());
        m.meta.duration_ms = Some(200);
        let rows = render_message(&m, &opts(60), Theme::truecolor_dark());
        assert_eq!(rows.len(), 1);
        let h = text(&rows[0]);
        assert!(h.starts_with("· read  read Cargo.toml"), "{h}");
        assert!(h.ends_with("0.2s"), "{h}");
        assert_eq!(lang_hint_from_tool(&m).as_deref(), Some("toml"));
    }

    #[test]
    fn same_speaker_collapses_within_turn() {
        let a = msg(MessageKind::Assistant { model: "m".into() }, "a");
        let mut b = a.clone();
        b.id = 2;
        assert!(a.same_speaker(&b));
        b.turn = 2;
        assert!(!a.same_speaker(&b));
        let rows = render_message(
            &a,
            &RenderOpts {
                continuation: true,
                diff_rows: diff::DEFAULT_ROWS,
                ..opts(40)
            },
            Theme::truecolor_dark(),
        );
        assert_eq!(text(&rows[0]).trim(), "a");
    }

    #[test]
    fn humanize_and_durations() {
        assert_eq!(humanize(842), "842");
        assert_eq!(humanize(1234), "1.2k");
        assert_eq!(humanize(192_000), "192k");
        assert_eq!(humanize(1_500_000), "1.5M");
        assert_eq!(fmt_duration(200), "0.2s");
        assert_eq!(fmt_duration(12_000), "12s");
        assert_eq!(fmt_elapsed(94), "1:34");
    }
}
