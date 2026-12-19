//! `/sessions` — unified session browser (`R-POP-38..42`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::Session;

use super::{Body, Notice, Outcome, Panel, PanelEnv, widgets};
use crate::action::{Action, SessionsMode};
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// One saved session.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Full id.
    pub id: String,
    /// Short id.
    pub short: String,
    /// Title / preview.
    pub title: String,
    /// Last write, unix ms.
    pub updated_ms: Option<u64>,
    /// Transcript rows.
    pub messages: usize,
    /// What it cost, as the rail says it.
    pub spend: String,
    /// The hat it was left in.
    pub hat: String,
    /// Its folder, for a pin or an archive.
    pub dir: std::path::PathBuf,
    /// Pinned: at the top of the list, and no `/storage` cleanup takes it.
    pub pinned: bool,
    /// Archived: listed under `Tab`, still searched.
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Browse,
    Rename,
    ConfirmDelete,
    /// `x`: md or json?
    Export,
    /// `f`: fork this one and go on in the fork?
    ConfirmFork,
    /// `p`: pin this one (or unpin it)?
    ConfirmPin,
    /// `a`: archive this one (or bring it back)?
    ConfirmArchive,
}

/// Session browser.
#[derive(Debug, Clone)]
pub struct Sessions {
    rows: Vec<Row>,
    selected: usize,
    mode: Mode,
    home: std::path::PathBuf,
    cwd: std::path::PathBuf,
    /// `Tab`: the archived sessions instead of the rest.
    show_archived: bool,
    /// What a filter no title matches found in what was said.
    hits: Vec<ryter_core::search::Hit>,
    /// The filter `hits` were looked for with.
    /// `None`: to be looked for again at the next key.
    hits_for: Option<String>,
}

/// `2h ago` style relative time.
pub fn relative(now_ms: u64, then_ms: Option<u64>) -> String {
    let Some(t) = then_ms else {
        return String::new();
    };
    let d = now_ms.saturating_sub(t) / 1000;
    if d < 60 {
        "just now".into()
    } else if d < 3600 {
        format!("{}m ago", d / 60)
    } else if d < 86_400 {
        format!("{}h ago", d / 3600)
    } else {
        format!("{}d ago", d / 86_400)
    }
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Sessions {
    /// Load the list for `env.cwd`.
    pub fn new(view: &mut View, env: &PanelEnv, mode: SessionsMode) -> Self {
        let mut s = Self {
            rows: Vec::new(),
            selected: 0,
            mode: match mode {
                SessionsMode::Browse => Mode::Browse,
                SessionsMode::Rename => Mode::Rename,
                SessionsMode::Delete => Mode::ConfirmDelete,
            },
            home: env.home.clone(),
            cwd: env.cwd.clone(),
            show_archived: false,
            hits: Vec::new(),
            hits_for: None,
        };
        s.reload(view);
        if s.mode == Mode::Rename {
            view.composer.set_text(&view.session_title);
        } else {
            view.composer.clear();
        }
        if s.mode == Mode::ConfirmDelete && s.current_is_selected(view) {
            s.mode = Mode::Browse;
        }
        s
    }

    /// A key that answers neither `f`'s nor `x`'s question means the
    /// letter was the start of a filter ("fix login", "xterm"): back to
    /// the list with both typed into it. Any other key (an arrow, say)
    /// only drops the question.
    fn filter_after(&mut self, lead: char, key: KeyEvent, view: &mut View) -> Outcome {
        self.mode = Mode::Browse;
        let mut probe = view.composer.clone();
        if super::edit_field(&mut probe, key) && !probe.is_empty() {
            view.composer.clear();
            view.composer.insert_char(lead);
            super::edit_field(&mut view.composer, key);
            self.selected = 0;
        }
        Outcome::Stay
    }

    fn reload(&mut self, view: &View) {
        let mut rows: Vec<Row> = Session::list(&self.home, &self.cwd)
            .unwrap_or_default()
            .into_iter()
            .map(|s| Row {
                id: s.meta.id.to_string(),
                short: s.short_id(),
                title: if s.meta.title.trim().is_empty() {
                    s.preview.clone()
                } else {
                    s.meta.title.clone()
                },
                updated_ms: s.updated_millis(),
                messages: s.messages,
                spend: s.meta.spend_label(),
                hat: s
                    .meta
                    .mode
                    .map_or(ryter_core::Role::Build, ryter_core::Role::hat)
                    .to_string(),
                dir: s.dir.clone(),
                pinned: s.meta.pinned,
                archived: s.meta.archived,
            })
            .collect();
        // Pinned first, then the newest.
        rows.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.updated_ms.cmp(&a.updated_ms))
        });
        self.rows = rows;
        // Looked for again at the next key, against the filter then.
        self.hits_for = None;
        self.hits.clear();
        // The open session picked, in the list as it is before any filter.
        self.selected = self
            .rows
            .iter()
            .filter(|r| r.archived == self.show_archived)
            .position(|r| r.id == view.session_id)
            .unwrap_or(0);
    }

    /// A filter that no title matches is looked for in what was said
    /// (`ryter_core::search`, this project's sessions only).
    fn refresh_hits(&mut self, view: &View) {
        let q = view.composer.text().trim().to_string();
        if self.hits_for.as_deref() == Some(q.as_str()) {
            return;
        }
        self.hits = if q.is_empty() || self.mode != Mode::Browse || !self.filtered(view).is_empty()
        {
            Vec::new()
        } else {
            Session::search(&self.home, &self.cwd, &q).unwrap_or_default()
        };
        self.hits_for = Some(q);
    }

    /// The list is search hits: the filter matched no title.
    fn on_hits(&self, view: &View) -> bool {
        self.mode == Mode::Browse && !self.hits.is_empty() && self.filtered(view).is_empty()
    }

    /// How many entries the list has, rows or hits.
    fn count(&self, view: &View) -> usize {
        if self.on_hits(view) {
            self.hits.len()
        } else {
            self.filtered(view).len()
        }
    }

    fn filtered(&self, view: &View) -> Vec<&Row> {
        let shown = self
            .rows
            .iter()
            .filter(|r| r.archived == self.show_archived);
        if self.mode != Mode::Browse {
            return shown.collect();
        }
        let f = view.composer.text().trim().to_lowercase();
        shown
            .filter(|r| f.is_empty() || r.title.to_lowercase().contains(&f) || r.short.contains(&f))
            .collect()
    }

    /// `p` or `a` answered yes: the mark goes to the worker, and the row
    /// shows it at once.
    fn mark(&mut self, view: &View, pin: bool) -> Outcome {
        let n = self.filtered(view).len();
        let sel = self.selected.min(n.saturating_sub(1));
        self.mode = Mode::Browse;
        let Some(id) = self.filtered(view).get(sel).map(|r| r.id.clone()) else {
            return Outcome::Stay;
        };
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else {
            return Outcome::Stay;
        };
        let action = if pin {
            row.pinned = !row.pinned;
            Action::MarkSession {
                dir: row.dir.clone(),
                label: row.title.clone(),
                pinned: Some(row.pinned),
                archived: None,
            }
        } else {
            row.archived = !row.archived;
            Action::MarkSession {
                dir: row.dir.clone(),
                label: row.title.clone(),
                pinned: None,
                archived: Some(row.archived),
            }
        };
        self.rows.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.updated_ms.cmp(&a.updated_ms))
        });
        // The pick stays on the row pinned; an archived one has left the
        // list, and the pick stays where it was.
        let list = self.filtered(view);
        self.selected = list
            .iter()
            .position(|r| r.id == id)
            .unwrap_or(sel.min(list.len().saturating_sub(1)));
        Outcome::Act(action)
    }

    fn current_is_selected(&self, view: &View) -> bool {
        self.filtered(view)
            .get(self.selected)
            .is_some_and(|r| r.id == view.session_id)
    }
}

impl Sessions {
    /// The list as search hits: each the session's title, the turn and
    /// who said it, and under it the words around the match.
    fn render_hits(&self, view: &View, w: usize, h: usize, theme: Theme) -> Body {
        use ratatui::style::{Modifier, Style};
        use ratatui::text::Span;
        let n = self.hits.len();
        let sel = self.selected.min(n.saturating_sub(1));
        let mut lines: Vec<Line<'static>> = vec![widgets::note(
            &wrap::truncate(
                &format!(
                    "no title has \u{201c}{}\u{201d} · found in what was said:",
                    view.composer.text().trim()
                ),
                w.saturating_sub(2),
            ),
            theme,
        )];
        let per = 2;
        let room = (h.saturating_sub(1) / per).max(1);
        let first = super::window(sel, n, room);
        let now = wall_ms();
        for (i, hit) in self.hits.iter().enumerate().skip(first).take(room) {
            let selected = i == sel;
            let mut title = hit.title.clone();
            if hit.archived {
                title = format!("archived · {title}");
            } else if hit.pinned {
                title = format!("pin · {title}");
            }
            if hit.session == view.session_id {
                title.push_str("  ●");
            }
            let who = if hit.role == "user" { "you" } else { "model" };
            let place = match hit.turn {
                Some(t) => format!("turn {t} · {who}"),
                None => who.to_string(),
            };
            let when = relative(now, hit.at.trim().parse().ok());
            lines.push(widgets::list_row(
                "", &title, &place, &when, selected, w, theme, None,
            ));
            let bg = if selected {
                theme.selection_bg
            } else {
                theme.panel_bg
            };
            let dim = Style::default().fg(theme.dim).bg(bg);
            let strong = Style::default()
                .fg(theme.warn)
                .bg(bg)
                .add_modifier(Modifier::BOLD);
            let snip = wrap::truncate(&hit.snippet, w.saturating_sub(5));
            let chars: Vec<char> = snip.chars().collect();
            let cut = |r: std::ops::Range<usize>| -> String {
                chars[r.start.min(chars.len())..r.end.min(chars.len())]
                    .iter()
                    .collect()
            };
            let m = hit.matched.clone();
            let mut spans = vec![Span::styled("    ", dim)];
            spans.push(Span::styled(cut(0..m.start), dim));
            spans.push(Span::styled(cut(m.start..m.end), strong));
            spans.push(Span::styled(cut(m.end..chars.len()), dim));
            let used: usize = spans.iter().map(|s| wrap::width(&s.content)).sum();
            spans.push(Span::styled(" ".repeat(w.saturating_sub(used)), dim));
            lines.push(Line::from(spans));
        }
        Body {
            lines,
            scroll: (n > room).then_some((first, n)),
        }
    }
}

impl Panel for Sessions {
    fn kind(&self) -> &'static str {
        "sessions"
    }

    fn title(&self, _view: &View) -> String {
        match self.mode {
            Mode::Browse if self.show_archived => "archived sessions".into(),
            Mode::Browse => "sessions".into(),
            Mode::Rename => "rename session".into(),
            Mode::ConfirmDelete => "delete session".into(),
            Mode::Export => "export session".into(),
            Mode::ConfirmFork => "fork session".into(),
            Mode::ConfirmPin => "pin session".into(),
            Mode::ConfirmArchive => "archive session".into(),
        }
    }

    fn status(&self, view: &View) -> String {
        if self.on_hits(view) {
            let n = self.hits.len();
            return format!("{n} {}", if n == 1 { "match" } else { "matches" });
        }
        format!("{}", self.filtered(view).len())
    }

    fn legend(&self, view: &View) -> String {
        match self.mode {
            Mode::Browse if self.on_hits(view) => {
                "enter open at the match · ↑↓ move · type to filter · esc".into()
            }
            Mode::Browse if self.show_archived => {
                "enter resume · a bring back · d delete · tab the rest · type to filter · esc".into()
            }
            Mode::Browse => {
                "enter resume · r rename · d delete · f fork · x export · p pin · a archive · tab archived · n new · type to filter · esc"
                    .into()
            }
            Mode::Rename => "type the new title · enter save · esc cancel".into(),
            Mode::ConfirmDelete => "⏎ delete · n keep · esc".into(),
            Mode::Export => "m markdown · j json · esc · or type to filter".into(),
            Mode::ConfirmFork => "⏎ fork · n keep · esc · or type to filter".into(),
            Mode::ConfirmPin => "⏎ pin · esc keep · or type to filter".into(),
            Mode::ConfirmArchive if self.show_archived => {
                "⏎ bring back · esc keep · or type to filter".into()
            }
            Mode::ConfirmArchive => "⏎ archive · esc keep · or type to filter".into(),
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        match self.mode {
            // `f`'s and `x`'s questions keep the filter field: a key that
            // answers neither goes on into it.
            Mode::Browse
            | Mode::Export
            | Mode::ConfirmFork
            | Mode::ConfirmPin
            | Mode::ConfirmArchive => Some("filter".into()),
            Mode::Rename => Some("title".into()),
            Mode::ConfirmDelete => None,
        }
    }

    /// `/rename` opens on the title as it is, to be edited.
    fn prefill(&self, view: &View) -> Option<String> {
        (self.mode == Mode::Rename).then(|| view.session_title.clone())
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::WIDE, (self.rows.len() + 3).clamp(5, 20) as u16)
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height).max(1);
        if self.on_hits(view) {
            return self.render_hits(view, w, h, theme);
        }
        let list = self.filtered(view);
        let n = list.len();
        let sel = self.selected.min(n.saturating_sub(1));
        // The delete question takes three rows under the list, so the list
        // gives them up: the sentence is on screen however long the list.
        let asking = matches!(
            self.mode,
            Mode::ConfirmDelete
                | Mode::Export
                | Mode::ConfirmFork
                | Mode::ConfirmPin
                | Mode::ConfirmArchive
        );
        let rows_h = h.saturating_sub(1 + if asking { 3 } else { 0 }).max(1);
        let first = super::window(sel, n, rows_h);
        let now = wall_ms();
        let mut lines: Vec<Line<'static>> = Vec::new();
        if n == 0 {
            let empty = if self.show_archived {
                "no archived sessions in this directory · tab shows the rest"
            } else if !view.composer.is_empty() {
                "no session has that in its title or in what was said"
            } else {
                "no saved sessions in this directory"
            };
            lines.push(widgets::note(empty, theme));
        }
        let cells = |r: &Row| -> Vec<String> {
            let mut title = if r.pinned {
                format!("pin · {}", r.title)
            } else {
                r.title.clone()
            };
            if r.id == view.session_id {
                title.push_str("  ●");
            }
            vec![
                wrap::truncate(&title, w.saturating_sub(44).max(12)),
                relative(now, r.updated_ms),
                r.messages.to_string(),
                r.spend.clone(),
                r.hat.clone(),
                r.short.clone(),
            ]
        };
        // Sized by the whole list: the columns stay put as it scrolls.
        let measure: Vec<Vec<String>> = list.iter().map(|r| cells(r)).collect();
        let rows: Vec<Vec<String>> = list
            .iter()
            .skip(first)
            .take(rows_h)
            .map(|r| cells(r))
            .collect();
        if n > 0 {
            lines.extend(widgets::table_sized(
                &["title", "updated", "msgs", "spend", "mode", "id"],
                &measure,
                &rows,
                &[
                    widgets::Al::L,
                    widgets::Al::R,
                    widgets::Al::R,
                    widgets::Al::R,
                    widgets::Al::L,
                    widgets::Al::L,
                ],
                Some(sel.saturating_sub(first)),
                w,
                theme,
            ));
        }
        if self.mode == Mode::Export {
            if let Some(r) = list.get(sel) {
                lines.push(widgets::blank(theme));
                lines.push(widgets::colored(
                    &wrap::truncate(
                        &format!(
                            "export \u{201c}{}\u{201d} ({}) as m markdown or j json, into ~/.ryter/exports",
                            r.title, r.short
                        ),
                        w.saturating_sub(2),
                    ),
                    theme.warn,
                    theme,
                ));
                lines.push(widgets::note(
                    &wrap::truncate(ryter_app::wording::EXPORT_WARNING, w.saturating_sub(2)),
                    theme,
                ));
            }
        } else if self.mode == Mode::ConfirmFork {
            if let Some(r) = list.get(sel) {
                lines.push(widgets::blank(theme));
                lines.push(widgets::colored(
                    &wrap::truncate(
                        &format!(
                            "fork \u{201c}{}\u{201d} ({}) into a new session and go on there?",
                            r.title, r.short
                        ),
                        w.saturating_sub(2),
                    ),
                    theme.warn,
                    theme,
                ));
                lines.push(widgets::note(
                    &wrap::truncate(
                        "the original stays as it is · keep typing to filter instead",
                        w.saturating_sub(2),
                    ),
                    theme,
                ));
            }
        } else if matches!(self.mode, Mode::ConfirmPin | Mode::ConfirmArchive) {
            if let Some(r) = list.get(sel) {
                let pin = self.mode == Mode::ConfirmPin;
                let (ask, note) = match (pin, r.pinned, r.archived) {
                    (true, false, _) => (
                        "pin",
                        "a pinned session stays at the top, and no /storage cleanup removes it",
                    ),
                    (true, true, _) => ("unpin", "it goes back among the rest, by its last use"),
                    (false, _, false) => (
                        "archive",
                        "it moves under tab, is still searched, and nothing is deleted",
                    ),
                    (false, _, true) => ("bring back", "it goes back among the rest"),
                };
                lines.push(widgets::blank(theme));
                lines.push(widgets::colored(
                    &wrap::truncate(
                        &format!("{ask} \u{201c}{}\u{201d} ({})?", r.title, r.short),
                        w.saturating_sub(2),
                    ),
                    theme.warn,
                    theme,
                ));
                lines.push(widgets::note(
                    &wrap::truncate(
                        &format!("{note} · keep typing to filter instead"),
                        w.saturating_sub(2),
                    ),
                    theme,
                ));
            }
        } else if asking {
            if let Some(r) = list.get(sel) {
                let rest = format!(
                    "delete \u{201c}\u{201d} ({})? this removes its folder and its transcript",
                    r.short
                );
                // The row's leading space counts too; the title takes what
                // is left, down to an ellipsis, so the sentence stays whole.
                let room = w.saturating_sub(1 + wrap::width(&rest));
                lines.push(widgets::blank(theme));
                lines.push(widgets::colored(
                    &format!(
                        "delete \u{201c}{}\u{201d} ({})? this removes its folder and its transcript",
                        wrap::truncate(&r.title, room),
                        r.short
                    ),
                    theme.warn,
                    theme,
                ));
                // Deleting a session is not erasing every trace of it.
                lines.push(widgets::note(
                    &wrap::truncate(
                        "its checkpoints stay in the repository: /storage shows them and cleans up",
                        w.saturating_sub(2),
                    ),
                    theme,
                ));
            }
        }
        Body {
            lines,
            scroll: (n > rows_h).then_some((first, n)),
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let out = self.key_inner(key, view);
        self.refresh_hits(view);
        out
    }

    fn on_notice(&mut self, n: &Notice, view: &mut View) {
        if matches!(n, Notice::SessionsChanged) {
            self.reload(view);
            self.refresh_hits(view);
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

impl Sessions {
    fn key_inner(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let n = self.count(view);
        let sel = self.selected.min(n.saturating_sub(1));
        match self.mode {
            Mode::Rename => {
                return match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::Browse;
                        view.composer.clear();
                        Outcome::Stay
                    }
                    KeyCode::Enter => {
                        let title = view.composer.text().trim().to_string();
                        if title.is_empty() {
                            return Outcome::Stay;
                        }
                        view.composer.clear();
                        self.mode = Mode::Browse;
                        Outcome::Act(Action::RenameSession(title))
                    }
                    _ => {
                        super::edit_field(&mut view.composer, key);
                        Outcome::Stay
                    }
                };
            }
            Mode::ConfirmDelete => {
                // A question like every other: Enter deletes, `n` keeps.
                return match key.code {
                    KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                        self.mode = Mode::Browse;
                        Outcome::Stay
                    }
                    KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                        let Some(r) = self.filtered(view).get(sel).cloned().cloned() else {
                            return Outcome::Stay;
                        };
                        self.mode = Mode::Browse;
                        Outcome::Act(Action::DeleteSession(r.id))
                    }
                    _ => Outcome::Stay,
                };
            }
            Mode::Export => {
                let format = match key.code {
                    KeyCode::Char('m' | 'M') => ryter_core::rewind::ExportFormat::Md,
                    KeyCode::Char('j' | 'J') => ryter_core::rewind::ExportFormat::Json,
                    KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                        self.mode = Mode::Browse;
                        return Outcome::Stay;
                    }
                    _ => return self.filter_after('x', key, view),
                };
                let Some(r) = self.filtered(view).get(sel).cloned().cloned() else {
                    return Outcome::Stay;
                };
                self.mode = Mode::Browse;
                return Outcome::CloseAct(Action::Export {
                    id: Some(r.id),
                    format,
                });
            }
            Mode::ConfirmFork => {
                return match key.code {
                    KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                        self.mode = Mode::Browse;
                        Outcome::Stay
                    }
                    KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                        let Some(r) = self.filtered(view).get(sel).cloned().cloned() else {
                            self.mode = Mode::Browse;
                            return Outcome::Stay;
                        };
                        self.mode = Mode::Browse;
                        Outcome::CloseAct(Action::Fork {
                            id: Some(r.id),
                            upto: None,
                        })
                    }
                    _ => self.filter_after('f', key, view),
                };
            }
            // Only Enter says yes and only Esc no: every letter, `y` and
            // `n` too, goes on into the filter, so "python" or "android"
            // are typed as written and pin or archive nothing.
            Mode::ConfirmPin | Mode::ConfirmArchive => {
                let pin = self.mode == Mode::ConfirmPin;
                let lead = if pin { 'p' } else { 'a' };
                return match key.code {
                    KeyCode::Esc => {
                        self.mode = Mode::Browse;
                        Outcome::Stay
                    }
                    KeyCode::Enter => self.mark(view, pin),
                    _ => self.filter_after(lead, key, view),
                };
            }
            Mode::Browse => {}
        }
        if self.on_hits(view) {
            // The hits: move, open one at its match, or go on typing.
            return match key.code {
                KeyCode::Esc => {
                    view.composer.clear();
                    Outcome::Close
                }
                KeyCode::Up => {
                    self.selected = super::step(sel, -1, n);
                    Outcome::Stay
                }
                KeyCode::Down => {
                    self.selected = super::step(sel, 1, n);
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let Some(hit) = self.hits.get(sel) else {
                        return Outcome::Stay;
                    };
                    // Which of the session's matches this is: the open
                    // conversation's `Ctrl+F` lands on the same one.
                    let nth = self.hits[..sel]
                        .iter()
                        .filter(|h| h.session == hit.session)
                        .count();
                    let query = view.composer.text().trim().to_string();
                    let id = hit.session.clone();
                    view.composer.clear();
                    Outcome::CloseAct(Action::ResumeAt { id, query, nth })
                }
                _ => {
                    if super::edit_field(&mut view.composer, key) {
                        self.selected = 0;
                    }
                    Outcome::Stay
                }
            };
        }
        match key.code {
            KeyCode::Esc => {
                view.composer.clear();
                Outcome::Close
            }
            KeyCode::Up => {
                self.selected = super::step(sel, -1, n);
                Outcome::Stay
            }
            KeyCode::Down => {
                self.selected = super::step(sel, 1, n);
                Outcome::Stay
            }
            KeyCode::Enter => match self.filtered(view).get(sel) {
                Some(r) if r.id == view.session_id => Outcome::Close,
                Some(r) => {
                    let id = r.id.clone();
                    view.composer.clear();
                    Outcome::CloseAct(Action::Resume(id))
                }
                None => Outcome::Stay,
            },
            KeyCode::Char('r') if view.composer.is_empty() => {
                if self.current_is_selected(view) {
                    self.mode = Mode::Rename;
                    view.composer.set_text(&view.session_title);
                }
                Outcome::Stay
            }
            KeyCode::Char('d') if view.composer.is_empty() => {
                if n > 0 && !self.current_is_selected(view) {
                    self.mode = Mode::ConfirmDelete;
                    view.composer.clear();
                }
                Outcome::Stay
            }
            // The whole session, into a new one that is open from then on.
            // It asks first: `f` also starts filter words ("fix login").
            KeyCode::Char('f') if view.composer.is_empty() => {
                if n > 0 {
                    self.mode = Mode::ConfirmFork;
                }
                Outcome::Stay
            }
            KeyCode::Char('x') if view.composer.is_empty() => {
                if n > 0 {
                    self.mode = Mode::Export;
                }
                Outcome::Stay
            }
            // Pin or archive, asked first: `p` and `a` also start filter
            // words ("parser", "auth").
            // The archived list pins nothing: there `p` starts the filter.
            KeyCode::Char('p') if view.composer.is_empty() && !self.show_archived => {
                if n > 0 {
                    self.mode = Mode::ConfirmPin;
                }
                Outcome::Stay
            }
            KeyCode::Char('a') if view.composer.is_empty() => {
                if n > 0 {
                    self.mode = Mode::ConfirmArchive;
                }
                Outcome::Stay
            }
            // The archived sessions, or the rest.
            KeyCode::Tab | KeyCode::BackTab => {
                self.show_archived = !self.show_archived;
                self.selected = 0;
                self.hits_for = None;
                Outcome::Stay
            }
            KeyCode::Char('n') if view.composer.is_empty() => {
                view.composer.clear();
                Outcome::CloseAct(Action::New)
            }
            _ => {
                if super::edit_field(&mut view.composer, key) {
                    self.selected = 0;
                }
                Outcome::Stay
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        let now = 10_000_000;
        assert_eq!(relative(now, Some(now - 5_000)), "just now");
        assert_eq!(relative(now, Some(now - 120_000)), "2m ago");
        assert_eq!(relative(now, Some(now - 7_200_000)), "2h ago");
        assert_eq!(relative(now, None), "");
    }
}
