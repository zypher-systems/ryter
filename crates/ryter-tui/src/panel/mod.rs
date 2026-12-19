//! Popout panel framework: stack, geometry, chrome (`R-POP-01..09`, `R-MOD-02`).
//!
//! Each panel module owns its state, key handling, and rendering. The
//! framework draws the shared chrome, dims what is behind, and drops a shadow.

pub mod benchmark;
pub mod btw;
pub mod bug_report;
pub mod changes;
pub mod checkpoints;
pub mod chrome;
pub mod commit;
pub mod context;
pub mod doctor;
pub mod help;
pub mod hooks;
pub mod mcp;
pub mod modal;
pub mod model_override;
pub mod models;
pub mod output;
pub mod permissions;
pub mod plan;
pub mod providers;
pub mod rewind;
pub mod routing;
pub mod rules;
pub mod scout;
pub mod sessions;
pub mod settings;
pub mod skills;
pub mod spend;
pub mod spend_drawer;
pub mod storage;
pub mod theme;
pub mod toggles;
pub mod widgets;

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ryter_core::{AgentEvent, SandboxProfile};

use crate::action::{Action, PanelId};
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// Result of a key press inside a panel.
pub enum Outcome {
    /// Consumed; nothing else.
    Stay,
    /// Pop this panel.
    Close,
    /// Open a child on top (`R-POP-08`).
    Push(Box<dyn Panel>),
    /// Hand an action to the loop; panel stays.
    Act(Action),
    /// Pop and act.
    CloseAct(Action),
    /// Push a child panel and act.
    PushAct(Box<dyn Panel>, Action),
}

/// What a question card does with keys typed under it
/// ([`Panel::typed_under`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedUnder {
    /// The panel owns every key.
    No,
    /// A key that arrives amid typing (within [`TYPING_GAP_MS`] of the last
    /// typed key) goes to the prompt, never to the card; the rest are the
    /// card's.
    Guard,
    /// As [`TypedUnder::Guard`], and a character that is none of the
    /// card's `answers` (its letter keys) goes to the prompt too, where it
    /// was meant, instead of nowhere.
    Keep {
        /// The letters the card answers to.
        answers: &'static str,
    },
}

/// Keys closer together than this are one run of typing. Typing runs at
/// 100–300 ms a key; a deliberate answer comes after a look at the card.
pub const TYPING_GAP_MS: u64 = 500;

/// A key that edits a message: a character, or Backspace. Enter is no edit
/// but is held back amid typing too.
enum TypedKey {
    Char(char),
    Backspace,
    Enter,
}

fn typed_key(key: KeyEvent) -> Option<TypedKey> {
    use crossterm::event::KeyModifiers;
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        return None;
    }
    match key.code {
        KeyCode::Char(c) if !c.is_control() => Some(TypedKey::Char(c)),
        KeyCode::Backspace => Some(TypedKey::Backspace),
        KeyCode::Enter => Some(TypedKey::Enter),
        _ => None,
    }
}

/// Put a key typed under a card on the prompt. Enter is dropped: the
/// message waits on the prompt until the card is answered.
fn type_under(view: &mut View, typed: &TypedKey) {
    if !matches!(view.composer.mode, crate::composer::Mode::Normal) {
        return;
    }
    match typed {
        TypedKey::Char(c) => view.composer.insert_char(*c),
        TypedKey::Backspace => view.composer.backspace(),
        TypedKey::Enter => return,
    }
    view.last_typed_ms = Some(view.now_ms);
}

/// Rendered body.
#[derive(Debug, Default)]
pub struct Body {
    /// Rows to paint (already windowed to the height given).
    pub lines: Vec<Line<'static>>,
    /// `(first visible row, total rows)` for the scrollbar (`R-POP-06`).
    pub scroll: Option<(usize, usize)>,
}

/// Modal styling (`R-POP-75`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalKind {
    /// Permission: `warn` border.
    Permission,
    /// Ask: `accent` border.
    Ask,
}

/// Out-of-band results from background work (connectivity tests, doctor).
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// `t` in `/provider`.
    ConnTest {
        /// Connection.
        name: String,
        /// Latency or error.
        result: Result<u64, String>,
    },
    /// A local runtime answered (or didn't) as `/provider` opened.
    RuntimeState {
        /// Connection.
        name: String,
        /// The line to show: [`ryter_core::llm::runtime::RuntimeState::line`].
        line: String,
    },
    /// `/doctor` finished.
    Doctor(Vec<(String, String, String)>),
    /// One `/doctor` row answered later (the active connection's reach):
    /// it takes the place of the row with its name.
    DoctorRow(ryter_core::doctor::Check),
    /// A file export finished (`/spend e`, `/doctor c`).
    Exported(String),
    /// A bug report was saved (its line), or why not.
    BugReport(Result<String, String>),
    /// Models arrived for the picker (`/models`).
    Models {
        /// Catalog rows.
        models: Vec<ryter_core::ModelInfo>,
        /// The connections the rows speak for, even with no row.
        covered: Vec<String>,
        /// The connections whose list didn't come and have no cache.
        failed: Vec<String>,
    },
    /// A hat's model was checked after it was chosen in `/models`.
    ModelChecked {
        /// Seat label: `all hats`, or a hat name (`plan`, `build`, …).
        seat: String,
        /// Connection the check used.
        connection: String,
        /// Model id that was checked.
        model: String,
        /// Ok, or why the account can't use it.
        result: Result<(), String>,
    },
    /// Sessions list refreshed (after rename/delete).
    SessionsChanged,
    /// A `/storage` cleanup finished: what it did, or why it stopped.
    StorageCleaned(String),
    /// A benchmark run moved on (`/benchmark`).
    Bench(ryter_bench::Progress),
    /// A benchmark run finished: one model's report, or several compared.
    BenchDone(Box<ryter_bench::Comparison>),
    /// `/update` finished: what it did, or why it didn't.
    Updated(Result<String, String>),
    /// The scout's model was picked: for the `/settings` form under it.
    ScoutPicked {
        /// The connection its row came from; `None` is the calling mode's.
        connection: Option<String>,
        /// The model id; `None` is the calling mode's.
        model: Option<String>,
    },
    /// A checkpoint was picked: `/changes` shows what changed since it.
    ChangesSince {
        /// The checkpoint's commit.
        sha: String,
        /// The turn it was taken in, when known.
        turn: Option<u64>,
    },
}

/// A popout.
pub trait Panel {
    /// Stable kind name (tests, Debug).
    fn kind(&self) -> &'static str;
    /// Title in the top-left border.
    fn title(&self, view: &View) -> String;
    /// Counter / status in the top-right border.
    fn status(&self, _view: &View) -> String {
        String::new()
    }
    /// Key legend, drawn as the panel's last row: `key label · key label`.
    fn legend(&self, view: &View) -> String;
    /// `(preferred width, content rows)`.
    fn size(&self, view: &View) -> (u16, u16);
    /// When `Some`, the composer is this panel's input field (`R-COMP-17`).
    fn input(&self, _view: &View) -> Option<String> {
        None
    }
    /// What the field starts with when it opens. The composer is cleared
    /// as a field begins, so a panel that set text before the sync lost
    /// it: the add-connection wizard's base URL, the SearXNG address.
    fn prefill(&self, _view: &View) -> Option<String> {
        None
    }
    /// Draw the input field as the panel's first row, where the list it
    /// filters is, instead of in the composer at the foot of the screen.
    fn inline_input(&self) -> bool {
        false
    }
    /// Columns the inline input row starts after, on the body's first row:
    /// for a panel whose left column has its own heading there (`/models`'
    /// SEATS). Zero puts the input on a row of its own, full width.
    fn input_indent(&self, _width: u16) -> u16 {
        0
    }
    /// Every character typed is the panel's own text, `?` included: it
    /// holds a field the composer never sees (a password).
    fn takes_text(&self) -> bool {
        false
    }
    /// How a question card takes what is typed at the prompt under it
    /// (#160). A card can open while a message is being typed, and its
    /// letters are answers: the `n` of "and" must not skip, nor the `a` of
    /// "also" allow for the session.
    fn typed_under(&self) -> TypedUnder {
        TypedUnder::No
    }
    /// Pasted text, for a panel that [`Self::takes_text`]. `true`: taken.
    fn paste(&mut self, _text: &str) -> bool {
        false
    }
    /// The panel draws its key hints in its own body, one set per pane; the
    /// legend still lists them in the bottom bar.
    fn keys_in_body(&self) -> bool {
        false
    }
    /// Sit just above the composer, full width, over an undimmed chat,
    /// instead of floating in the middle: for prompts that interrupt a turn.
    fn docked(&self) -> bool {
        false
    }
    /// Render the body for `width × height`.
    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body;
    /// Handle a key.
    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome;
    /// Agent event hook.
    fn on_event(&mut self, _ev: &AgentEvent, _view: &mut View) {}
    /// Background notice hook.
    fn on_notice(&mut self, _n: &Notice, _view: &mut View) {}
    /// Modal interrupts render with heavier chrome.
    fn modal(&self) -> Option<ModalKind> {
        None
    }
    /// The hat this panel offers to put on, if it is such an offer: its
    /// border takes that hat's color.
    fn offers(&self) -> Option<ryter_core::Role> {
        None
    }
    /// Clone into a box (`View: Clone`).
    fn box_clone(&self) -> Box<dyn Panel>;
}

/// Stack of open panels; the last is focused.
#[derive(Default)]
pub struct PanelStack {
    /// Bottom to top.
    pub stack: Vec<Box<dyn Panel>>,
    /// `?` pressed: legend shows universal keys.
    pub show_keys: bool,
}

impl Clone for PanelStack {
    fn clone(&self) -> Self {
        Self {
            stack: self.stack.iter().map(|p| p.box_clone()).collect(),
            show_keys: self.show_keys,
        }
    }
}

impl std::fmt::Debug for PanelStack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.stack.iter().map(|p| p.kind()))
            .finish()
    }
}

impl PanelStack {
    /// Open a panel on top.
    pub fn push(&mut self, p: Box<dyn Panel>) {
        self.show_keys = false;
        self.stack.push(p);
    }

    /// Close the top panel.
    pub fn pop(&mut self) -> Option<Box<dyn Panel>> {
        self.show_keys = false;
        self.stack.pop()
    }

    /// Close everything.
    pub fn clear(&mut self) {
        self.stack.clear();
        self.show_keys = false;
    }

    /// Nothing open.
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// Focused panel.
    pub fn top(&self) -> Option<&dyn Panel> {
        self.stack.last().map(|b| b.as_ref())
    }

    /// Kinds, bottom to top.
    pub fn kinds(&self) -> Vec<&'static str> {
        self.stack.iter().map(|p| p.kind()).collect()
    }

    /// True when a modal interrupt is on top (`R-POP-79`).
    pub fn has_modal(&self) -> bool {
        self.stack.iter().any(|p| p.modal().is_some())
    }

    /// Hand pasted text to the focused panel, if it keeps its own field.
    pub fn paste(&mut self, text: &str) -> bool {
        self.stack.last_mut().is_some_and(|p| p.paste(text))
    }

    /// True when the focused panel owns the composer.
    pub fn wants_input(&self, view: &View) -> Option<String> {
        self.top().and_then(|p| p.input(view))
    }

    /// The focused panel's starting text for its field.
    pub fn prefill(&self, view: &View) -> Option<String> {
        self.top().and_then(|p| p.prefill(view))
    }

    /// The focused panel draws its own input row.
    pub fn inline_input(&self, view: &View) -> bool {
        self.top()
            .is_some_and(|p| p.inline_input() && p.input(view).is_some())
    }
}

/// Dispatch a key to the focused panel.
pub fn handle_key(view: &mut View, key: KeyEvent) -> Action {
    let Some(mut top) = view.panels.stack.pop() else {
        return Action::None;
    };
    let under = top.typed_under();
    let typed = (under != TypedUnder::No).then(|| typed_key(key)).flatten();
    if let Some(t) = &typed {
        let typing = view
            .last_typed_ms
            .is_some_and(|at| view.now_ms < at + TYPING_GAP_MS);
        if typing {
            type_under(view, t);
            view.panels.stack.push(top);
            return Action::None;
        }
    }
    if key.code == KeyCode::Char('?') && top.input(view).is_none() && !top.takes_text() {
        view.panels.stack.push(top);
        view.panels.show_keys = !view.panels.show_keys;
        return Action::None;
    }
    if let (TypedUnder::Keep { answers }, Some(t)) = (under, &typed) {
        let stray = match t {
            TypedKey::Char(c) => !answers.contains(*c),
            TypedKey::Backspace => true,
            TypedKey::Enter => false,
        };
        if stray {
            type_under(view, t);
            view.panels.stack.push(top);
            return Action::None;
        }
    }
    let out = top.key(key, view);
    match out {
        Outcome::Stay => {
            view.panels.stack.push(top);
            Action::None
        }
        Outcome::Close => {
            view.panels.show_keys = false;
            Action::None
        }
        Outcome::Push(child) => {
            view.panels.stack.push(top);
            view.panels.push(child);
            Action::None
        }
        Outcome::Act(a) => {
            view.panels.stack.push(top);
            a
        }
        Outcome::CloseAct(a) => {
            view.panels.show_keys = false;
            a
        }
        Outcome::PushAct(child, a) => {
            view.panels.stack.push(top);
            view.panels.push(child);
            a
        }
    }
}

/// Broadcast an agent event to every open panel.
pub fn on_event(view: &mut View, ev: &AgentEvent) {
    let mut stack = std::mem::take(&mut view.panels.stack);
    for p in &mut stack {
        p.on_event(ev, view);
    }
    // A panel may have pushed while we held the stack; keep any additions.
    let added = std::mem::take(&mut view.panels.stack);
    stack.extend(added);
    view.panels.stack = stack;
}

/// Broadcast a notice to every open panel.
pub fn on_notice(view: &mut View, n: &Notice) {
    let mut stack = std::mem::take(&mut view.panels.stack);
    for p in &mut stack {
        p.on_notice(n, view);
    }
    let added = std::mem::take(&mut view.panels.stack);
    stack.extend(added);
    view.panels.stack = stack;
}

/// Keep the composer's field mode in step with the focused panel.
pub fn sync_composer(view: &mut View) {
    let want = view.panels.wants_input(view);
    match (&view.composer.mode, want) {
        (crate::composer::Mode::Field { label }, Some(l)) if *label == l => {}
        (crate::composer::Mode::Field { .. }, Some(l)) => {
            view.composer.mode = crate::composer::Mode::Field { label: l };
        }
        (_, Some(l)) => {
            let pre = view.panels.prefill(view).unwrap_or_default();
            view.composer.begin_field(l, &pre);
        }
        (crate::composer::Mode::Field { .. }, None) => view.composer.end_special(),
        _ => {}
    }
}

/// Filesystem context for panels that read disk on open.
#[derive(Debug, Clone)]
pub struct PanelEnv {
    /// `~/.ryter`.
    pub home: PathBuf,
    /// Project cwd.
    pub cwd: PathBuf,
    /// Trusted project.
    pub trusted: bool,
    /// Sandbox profile in effect.
    pub sandbox: SandboxProfile,
}

/// Construct and push the panel for `id`.
pub fn open(view: &mut View, id: PanelId, env: &PanelEnv) -> Action {
    view.palette = None;
    let p: Box<dyn Panel> = match id {
        PanelId::Providers => Box::new(providers::Providers::new(view)),
        PanelId::Models => Box::new(models::Models::new(view, None)),
        PanelId::Sessions(mode) => Box::new(sessions::Sessions::new(view, env, mode)),
        PanelId::Spend => Box::new(spend::Spend::default()),
        PanelId::SpendDrawer => Box::new(spend_drawer::SpendDrawer),
        PanelId::Settings => Box::new(settings::Settings::new(view)),
        PanelId::Theme => Box::new(theme::ThemePicker::new(view)),
        PanelId::Tools => Box::new(toggles::Toggles::tools(view)),
        PanelId::Permissions => Box::new(permissions::Permissions::new(view, None)),
        PanelId::Mcp => Box::new(mcp::Mcp::default()),
        PanelId::Skills => Box::new(skills::Skills::default()),
        PanelId::Rules => Box::new(rules::Rules::new(view, env)),
        PanelId::Hooks => Box::new(hooks::Hooks::default()),
        PanelId::Context => Box::new(context::Context::default()),
        PanelId::Help => Box::new(help::Help::default()),
        PanelId::Doctor => Box::new(doctor::Doctor::new(env)),
        PanelId::Storage => Box::new(storage::Storage::new(view, env)),
        PanelId::Changes => Box::new(changes::Changes::new(view, env)),
        PanelId::Benchmark => Box::new(benchmark::Benchmark::new(view)),
        PanelId::SavedOutput => match output::SavedOutput::newest(view) {
            Some(p) => Box::new(p),
            None => return Action::None,
        },
        PanelId::Commit => {
            let (p, act) = commit::Commit::new(view, env);
            view.panels.push(Box::new(p));
            return act;
        }
        PanelId::Rewind => {
            view.panels.push(Box::new(rewind::Rewind::new()));
            return Action::ListTurns;
        }
        PanelId::Checkpoints => {
            view.panels.push(Box::new(checkpoints::Checkpoints::new()));
            return Action::ListCheckpoints;
        }
    };
    view.panels.push(p);
    Action::None
}

/// Panel rectangle (`R-POP-01`, `R-POP-02`). `body` is the area above the
/// composer; `full` is the whole terminal.
pub fn rect(
    full: Rect,
    body: Rect,
    pref_w: u16,
    content_rows: u16,
    modal: bool,
    theme: Theme,
) -> Rect {
    if full.width < 60 || full.height < 20 {
        return body;
    }
    // No wider than the body it is drawn in. Beside the rail the body is
    // narrower than the screen, and a panel sized to the screen ran off
    // its right edge: `/models` there crashed the whole program.
    let w = pref_w
        .clamp(40, full.width.saturating_sub(8).max(40))
        .min(body.width);
    // A panel may use the body it now owns. Reserving ten rows of the terminal
    // meant `/help` got 20 rows for 40 rows of keybindings at 100x30 and
    // clipped the first thing a new user reads; two rows of breathing room
    // above and below is enough to still read as floating.
    let max_h = body.height.saturating_sub(2).max(8);
    let h = (content_rows + chrome::frame_rows(theme)).clamp(8, max_h);
    let x = body.x + body.width.saturating_sub(w) / 2;
    let y = body.y + body.height.saturating_sub(h) / if modal { 4 } else { 3 };
    Rect {
        x,
        y,
        width: w,
        height: h,
    }
}

/// Dim everything in `area` one step (`R-POP-04`).
pub fn dim_region(frame: &mut Frame, area: Rect, theme: Theme) {
    let buf = frame.buffer_mut();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if x >= buf.area.width || y >= buf.area.height {
                continue;
            }
            let cell = &mut buf[(x, y)];
            let mut st = cell.style();
            // Text on a hat's colour (the prompt's chip) keeps the colour
            // it reads by: dim on amber is nothing at all.
            let on_a_hat = [theme.plan, theme.build, theme.audit].contains(&cell.bg);
            if !on_a_hat {
                st.fg = Some(theme.dim);
            }
            st = st.remove_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            if theme.mode == crate::theme::ColorMode::Mono {
                st = st.add_modifier(Modifier::DIM);
            }
            cell.set_style(st);
        }
    }
}

/// Dim a region so a floating dialog reads as sitting over it.
pub fn dim_overlay(frame: &mut Frame, area: Rect, theme: Theme) {
    let buf = frame.buffer_mut();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if x >= buf.area.width || y >= buf.area.height {
                continue;
            }
            let cell = &mut buf[(x, y)];
            let st = cell.style();
            let bg = st.bg.unwrap_or(theme.bg);
            let fg = st.fg.unwrap_or(theme.fg);
            let (fg, bg) = match (fg, bg) {
                (Color::Rgb(..), Color::Rgb(..)) => (
                    crate::theme::darken(fg, 0.22),
                    crate::theme::darken(bg, 0.34),
                ),
                _ => (theme.dim, bg),
            };
            cell.set_style(Style::default().fg(fg).bg(bg));
        }
    }
}

/// A half-block drop shadow: `▌` down the right edge, `▀` under the box.
/// Without colour there is no shade to draw it in, so there is none
/// (`R-THEME-08`: `NO_COLOR` leaves every cell reset).
pub fn drop_shadow(frame: &mut Frame, area: Rect, theme: Theme) {
    if theme.mode == crate::theme::ColorMode::Mono {
        return;
    }
    let shade = match theme.bg {
        Color::Rgb(r, _, _) if r > 180 => crate::theme::darken(theme.bg, 0.18),
        Color::Rgb(..) => crate::theme::darken(theme.bg, 0.78),
        _ => Color::Black,
    };
    let buf = frame.buffer_mut();
    let (bw, bh) = (buf.area.width, buf.area.height);
    let right = area.x.saturating_add(area.width);
    let bottom = area.y.saturating_add(area.height);
    let paint = |buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, symbol: &str| {
        if x >= bw || y >= bh {
            return;
        }
        let cell = &mut buf[(x, y)];
        let under = cell.style().bg.unwrap_or(theme.bg);
        cell.set_symbol(symbol);
        cell.set_style(Style::default().fg(shade).bg(under));
    };
    for y in (area.y + 1)..bottom.min(bh) {
        paint(buf, right, y, "▌");
    }
    if bottom < bh {
        for x in (area.x + 1)..=right.min(bw.saturating_sub(1)) {
            paint(buf, x, bottom, "▀");
        }
    }
}

/// A docked question's inset within the conversation's column: a card,
/// not a bar. Fourteen columns in from the left and two from the right
/// when the column is a hundred wide or more; two on each side down to
/// sixty; the whole column under that.
pub fn inset(column: Rect) -> Rect {
    let (left, right) = if column.width >= 100 {
        (14, 2)
    } else if column.width >= 60 {
        (2, 2)
    } else {
        (0, 0)
    };
    Rect {
        x: column.x + left,
        width: column.width.saturating_sub(left + right),
        ..column
    }
}

/// The rows the open question takes between the chat and the strip, so
/// the chat is laid out above it rather than painted over: its content
/// plus the frame, never more than half of the column's height, and
/// nothing when the top panel is not a docked question. It was a third:
/// a command of four wrapped rows was shown one row at a time on a
/// screen with thirty rows of chat above it.
pub fn prompt_height(view: &View, column_h: u16, theme: Theme) -> u16 {
    let Some(p) = view
        .panels
        .top()
        .filter(|p| p.docked() && p.modal().is_some())
    else {
        return 0;
    };
    let (pw, rows) = p.size(view);
    let extra = u16::from(!p.legend(view).is_empty() && !p.keys_in_body())
        + u16::from(p.inline_input() && p.input(view).is_some() && p.input_indent(pw) == 0);
    let cap = (column_h / 2).max(6);
    (rows + extra + chrome::frame_rows(theme))
        .clamp(6, cap)
        .min(column_h.saturating_sub(4).max(3))
}

/// Where a docked panel sits: the bottom of `dock`, its full width.
fn docked_rect(dock: Rect, content_rows: u16, theme: Theme) -> Rect {
    let max_h = dock.height.saturating_sub(2).max(6);
    let h = (content_rows + chrome::frame_rows(theme)).clamp(6, max_h);
    Rect {
        x: dock.x,
        y: dock.y + dock.height.saturating_sub(h),
        width: dock.width,
        height: h,
    }
}

/// The three widths a panel comes in, so two panels opened one after the
/// other sit in the same place: a question or a short list, a form or a
/// list, and what needs the room (a table of models, a diff, the keys).
/// There were twelve widths, one a panel.
pub const NARROW: u16 = 60;
/// See [`NARROW`].
pub const MEDIUM: u16 = 78;
/// See [`NARROW`].
pub const WIDE: u16 = 110;

/// What a panel is drawn over: the body it floats in, the dock a docked
/// panel sits at the foot of, and the rows freed for a question (`slot`).
#[derive(Debug, Clone, Copy)]
pub struct Ground {
    pub body: Rect,
    pub dock: Rect,
    pub slot: Option<Rect>,
}

/// Draw the focused panel (and the ones beneath it, dimmed) over `body`.
/// A docked panel sits at the foot of `dock`: the prompt's columns, which
/// are the body's unless the conversation is centred between three panes.
/// Returns where the terminal cursor goes
/// when the panel draws its own input row.
pub fn draw(
    frame: &mut Frame,
    full: Rect,
    ground: Ground,
    view: &View,
    theme: Theme,
) -> Option<(u16, u16)> {
    if view.panels.is_empty() {
        return None;
    }
    let Ground { body, dock, slot } = ground;
    let n = view.panels.stack.len();
    // A docked prompt leaves the chat readable: it is what's being approved.
    let top_docked = view.panels.top().is_some_and(|p| p.docked());
    if !top_docked {
        dim_region(frame, body, theme);
    }
    let mut cursor = None;
    for (i, p) in view.panels.stack.iter().enumerate() {
        let focused = i + 1 == n;
        let (pw, rows) = p.size(view);
        let extra = u16::from(!p.legend(view).is_empty() && !p.keys_in_body())
            + u16::from(p.inline_input() && p.input(view).is_some() && p.input_indent(pw) == 0);
        let modal = p.modal();
        let area = if p.docked() && modal.is_some() {
            // A question: in the rows the layout freed for it, inset in
            // the conversation's column; with none freed, over the chat's
            // foot, inset the same.
            match slot.filter(|s| focused && s.height >= 3) {
                Some(s) => {
                    let mut card = inset(s);
                    // The slot's last row stays clear: a line box casts its
                    // shadow there, a slab keeps it between its foot and
                    // the composer's edge.
                    card.height = card.height.saturating_sub(1).max(3);
                    card
                }
                None => inset(docked_rect(dock, rows + extra, theme)),
            }
        } else if p.docked() {
            docked_rect(dock, rows + extra, theme)
        } else {
            rect(full, body, pw, rows + extra, modal.is_some(), theme)
        };
        // Whatever a panel asks for, nothing is drawn off the screen.
        let area = area.intersection(full);
        if !focused {
            // Under-panels render dimmed with no shadow.
            draw_one(frame, area, p.as_ref(), view, theme, false);
            dim_region(frame, area, theme);
            continue;
        }
        // The rows a panel sits on are cleared across the body (a docked
        // card: across the prompt's width): a panel beside torn text, the
        // chat's gutter against its left border and the ends of lines
        // against its right, is not a card (`R-POP-04`).
        let across = if p.docked() { dock } else { body };
        let band = Rect {
            x: across.x,
            width: across.width,
            ..area
        }
        .intersection(full);
        frame.render_widget(ratatui::widgets::Clear, band);
        frame.render_widget(
            ratatui::widgets::Block::default().style(Style::default().bg(theme.bg)),
            band,
        );
        // A slab lifts itself; a line box casts a shadow.
        if !chrome::slab(theme) {
            drop_shadow(frame, area, theme);
        }
        view.covers.borrow_mut().push(area);
        cursor = draw_one(frame, area, p.as_ref(), view, theme, focused);
    }
    cursor
}

/// A legend as styled spans: each `key label` pair with the key in color.
fn legend_line(legend: &str, width: usize, theme: Theme) -> Line<'static> {
    let mut spans = vec![Span::styled(" ", theme.panel())];
    let mut used = 1;
    for item in legend.split(" · ") {
        let (key, label) = item.split_once(' ').unwrap_or((item, ""));
        let color = match key {
            "⏎" | "⇧⏎" | "y" | "enter" => theme.success,
            "n" | "esc" => theme.error,
            _ => theme.accent,
        };
        let piece = wrap::width(key) + wrap::width(label) + 1 + if spans.len() > 1 { 3 } else { 0 };
        // A key that doesn't fit is left out; the ones after it still get
        // their chance, so `n deny` is on the row when `a allow …` is long.
        if used + piece > width {
            continue;
        }
        if spans.len() > 1 {
            spans.push(Span::styled("   ", theme.panel()));
        }
        spans.push(Span::styled(
            key.to_string(),
            Style::default()
                .fg(color)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        ));
        if !label.is_empty() {
            spans.push(Span::styled(format!(" {label}"), theme.panel_muted()));
        }
        used += piece;
    }
    Line::from(spans)
}

fn draw_one(
    frame: &mut Frame,
    area: Rect,
    p: &dyn Panel,
    view: &View,
    theme: Theme,
    focused: bool,
) -> Option<(u16, u16)> {
    let border: Color = match p.modal() {
        // An offer to switch hats is in the color of the hat it offers.
        Some(_) if p.offers().is_some() => p.offers().map_or(theme.warn, |h| theme.mode(h)),
        Some(ModalKind::Permission) => theme.warn,
        Some(ModalKind::Ask) => theme.accent,
        None if focused => theme.panel_border,
        None => theme.dim,
    };
    let legend = if focused && view.panels.show_keys {
        "↑↓ move · enter activate · tab/⇧tab fields · space toggle · ←→ cycle · ^s save · esc back"
            .to_string()
    } else {
        p.legend(view)
    };
    let ch = chrome::Chrome {
        title: p.title(view),
        status: p.status(view),
        legend: String::new(),
        border,
        heavy: false,
    };
    // Only what is on the screen: a panel taller than a very short terminal
    // must not be told it drew rows that fell off the bottom.
    let mut inner = chrome::draw_frame(frame, area, &ch, theme).intersection(frame.area());
    // The keys, as the panel's last row: in color, where the eye reads,
    // rather than dim text in the border. A panel that draws its own keys
    // still gets the full list when asked for it.
    let keys_here = !p.keys_in_body() || (focused && view.panels.show_keys);
    // The row is kept now and written after the body: a card learns how
    // much of a change fits as it draws, and its keys say so on the same
    // frame.
    let legend_row = (!legend.is_empty() && keys_here && inner.height > 2).then(|| {
        let row = Rect {
            y: inner.y + inner.height - 1,
            height: 1,
            ..inner
        };
        inner.height -= 1;
        row
    });
    // The search row, inside the panel it filters.
    let mut cursor = None;
    let indent = p
        .input_indent(inner.width)
        .min(inner.width.saturating_sub(8));
    let search = match (p.inline_input(), p.input(view)) {
        (true, Some(label)) if inner.height > 2 => {
            let row = Rect {
                x: inner.x + indent,
                width: inner.width - indent,
                height: 1,
                ..inner
            };
            if indent == 0 {
                inner.y += 1;
                inner.height -= 1;
            }
            Some((row, label))
        }
        _ => None,
    };
    let body = p.render(view, inner.width, inner.height, theme);
    frame.render_widget(Paragraph::new(body.lines).style(theme.panel()), inner);
    if let Some(row) = legend_row {
        let legend = if focused && view.panels.show_keys {
            legend
        } else {
            p.legend(view)
        };
        frame.render_widget(
            Paragraph::new(legend_line(&legend, usize::from(row.width), theme))
                .style(theme.panel()),
            row,
        );
    }
    // After the body: an indented search row shares the body's first row.
    if let Some((row, label)) = search {
        let (line, cx) = input_row(view, &label, usize::from(row.width), theme);
        frame.render_widget(Paragraph::new(line), row);
        if focused {
            cursor = Some((row.x + cx.min(row.width.saturating_sub(1)), row.y));
        }
    }
    if let Some((first, total)) = body.scroll {
        chrome::scrollbar(frame, area, first, total, inner.height as usize, theme);
    }
    cursor
}

/// `⌕ query▏` (or `label: value`) on the input's own ground, and the
/// cursor's column within it.
fn input_row(view: &View, label: &str, width: usize, theme: Theme) -> (Line<'static>, u16) {
    let bg = theme.composer_bg;
    let lead = if label == "filter" {
        " ⌕ ".to_string()
    } else {
        format!(" {label}: ")
    };
    let text = view.composer.text().to_string();
    let before: String = text.chars().take(view.composer.cursor()).collect();
    let mut spans = vec![Span::styled(
        lead.clone(),
        Style::default()
            .fg(theme.accent)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    )];
    let used = wrap::width(&lead);
    if text.is_empty() {
        let hint = if label == "filter" {
            "type to filter"
        } else {
            "type a value"
        };
        spans.push(Span::styled(
            hint.to_string(),
            Style::default().fg(theme.dim).bg(bg),
        ));
    } else {
        spans.push(Span::styled(
            wrap::truncate(&text, width.saturating_sub(used + 1)),
            Style::default().fg(theme.fg).bg(bg),
        ));
    }
    let shown = if text.is_empty() {
        0
    } else {
        wrap::width(&wrap::truncate(&text, width.saturating_sub(used + 1)))
    };
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used + shown.max(if text.is_empty() { 14 } else { 0 }))),
        Style::default().bg(bg),
    ));
    let cx = used + wrap::width(&before).min(shown);
    (Line::from(spans), u16::try_from(cx).unwrap_or(0))
}

/// Route an editing key into the composer while a panel owns it (`R-COMP-17`).
/// Returns true when the key was an edit.
pub fn edit_field(c: &mut crate::composer::Composer, key: KeyEvent) -> bool {
    use crossterm::event::KeyModifiers;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char(ch) if !ctrl && !ch.is_control() => {
            c.insert_char(ch);
            true
        }
        KeyCode::Char('w') if ctrl => {
            c.kill_word_back();
            true
        }
        KeyCode::Char('u') if ctrl => {
            c.kill_to_line_start();
            true
        }
        KeyCode::Char('k') if ctrl => {
            c.kill_to_line_end();
            true
        }
        KeyCode::Char('a') if ctrl => {
            c.home();
            true
        }
        KeyCode::Char('e') if ctrl => {
            c.end();
            true
        }
        KeyCode::Backspace => {
            c.backspace();
            true
        }
        KeyCode::Delete => {
            c.delete();
            true
        }
        KeyCode::Left => {
            if ctrl {
                c.word_left();
            } else {
                c.left();
            }
            true
        }
        KeyCode::Right => {
            if ctrl {
                c.word_right();
            } else {
                c.right();
            }
            true
        }
        KeyCode::Home => {
            c.home();
            true
        }
        KeyCode::End => {
            c.end();
            true
        }
        _ => false,
    }
}

/// Wrap a selection index after `delta` over `n` rows (wrapping at the ends).
pub fn step(selected: usize, delta: i32, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    (selected as i32 + delta).rem_euclid(n as i32) as usize
}

/// First visible row so `selected` stays on screen.
pub fn window(selected: usize, total: usize, height: usize) -> usize {
    if total <= height || height == 0 {
        return 0;
    }
    let half = height / 2;
    selected.saturating_sub(half).min(total - height)
}
