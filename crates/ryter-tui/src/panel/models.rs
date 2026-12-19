//! `/models` — model picker (`R-POP-24..29`).

use std::collections::{BTreeMap, BTreeSet};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::{Line, Span};
use ryter_core::{ModelInfo, format_rates, format_tokens};

use super::{Body, Notice, Outcome, Panel, widgets};
use crate::action::Action;
use crate::activity::SPINNER;
use crate::chat::{short_model, wrap};
use crate::theme::Theme;
use crate::view::{HAT_ROLES, View};

/// Sort order (`R-POP-26`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// Filter relevance / catalog order.
    Relevance,
    /// Id.
    Name,
    /// Context window, descending.
    Context,
    /// Input price, ascending.
    Price,
}

impl Sort {
    fn next(self) -> Self {
        match self {
            Sort::Relevance => Sort::Name,
            Sort::Name => Sort::Context,
            Sort::Context => Sort::Price,
            Sort::Price => Sort::Relevance,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sort::Relevance => "relevance",
            Sort::Name => "name",
            Sort::Context => "context",
            Sort::Price => "price",
        }
    }
}

/// A catalog price per million tokens, as the picker shows it.
pub(super) fn price(v: Option<f64>) -> String {
    match v {
        // OpenRouter lists its routers (openrouter/auto, …) at -1: "varies".
        // Shown raw it read "$-1000000" and sorted as the cheapest model.
        Some(p) if p < 0.0 => "varies".into(),
        Some(p) => format!("${}", trim(p)),
        None => "?".into(),
    }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

/// Which side of `/models` the keys move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The seats: the model every hat uses, then each hat.
    Seats,
    /// The models for the seat chosen.
    Models,
}

/// Model picker: the seats on the left, the models for the chosen seat on
/// the right. Enter sets the model and goes back to the seats, on the next
/// one, so every hat is set without leaving the panel.
#[derive(Debug, Clone)]
pub struct Models {
    /// Catalog rows (row 0 is the `default` sentinel).
    pub items: Vec<ModelInfo>,
    /// Some keyed connection's list is still to come.
    pub loading: bool,
    /// Connections whose list has come, or won't (no list and no cache),
    /// since the panel opened. `loading` ends when every keyed one is here.
    settled: BTreeSet<String>,
    /// The seat chosen: `None` is the model every hat uses, `Some(hat)`
    /// one hat's own.
    pub assign_role: Option<String>,
    /// Why the last Enter did nothing.
    refusal: Option<String>,
    selected: usize,
    sort: Sort,
    /// Which side the keys move.
    pub focus: Focus,
    /// Seats set since the panel opened (✓), by seat.
    changed: [bool; SEATS],
    /// The filter, kept while a row's overrides are open (→): the field
    /// is the override's then, and comes back with this.
    kept_filter: Option<String>,
}

/// The model the rest follow, and each hat, which can have its own.
const SEATS: usize = HAT_ROLES.len() + 1;

/// The list's width with every column showing.
const LIST_WIDTH: usize = 80;

impl Models {
    /// Open on the seats, or on one hat's models.
    pub fn new(view: &mut View, assign_role: Option<String>) -> Self {
        let kind = view
            .connections
            .iter()
            .find(|c| c.name == view.connection)
            .map(|c| c.kind.clone())
            .unwrap_or_default();
        let _ = kind;
        // Every seat's rows: every keyed connection's models, and for a
        // hat `default` (follows the others). The live lists come with
        // the panel's opening.
        let mut items = vec![default_row(&view.connection)];
        for c in view.connections.clone() {
            if !c.has_key && c.name != view.connection {
                continue;
            }
            let mut fb = crate::view::fallback_models(&c.kind, &c.model);
            for m in &mut fb {
                m.connection = Some(c.name.clone());
            }
            items.extend(fb);
        }
        view.composer.clear();
        // Opened on a hat: its models, at once.
        let focus = if assign_role.is_some() {
            Focus::Models
        } else {
            Focus::Seats
        };
        let mut p = Self {
            items,
            loading: true,
            settled: BTreeSet::new(),
            assign_role,
            refusal: None,
            selected: 0,
            sort: Sort::Relevance,
            focus,
            changed: [false; SEATS],
            kept_filter: None,
        };
        p.select_current(view);
        p
    }

    fn filtered(&self, view: &View) -> Vec<&ModelInfo> {
        self.filtered_by(view.composer.text())
    }

    /// The rows a search of `text` leaves, in the panel's sort.
    pub(crate) fn filtered_by(&self, text: &str) -> Vec<&ModelInfo> {
        let f = text.trim().to_ascii_lowercase();
        let mut v: Vec<&ModelInfo> = self
            .items
            .iter()
            .filter(|m| {
                // The first seat: every connection's models, as a hat's,
                // and no `default` (there is nothing for it to follow).
                if self.assign_role.is_none() && m.id.is_empty() {
                    return false;
                }
                // `default` stays unless the filter rules it out: typing a
                // model's name and pressing enter picked `default` above it.
                if m.id.is_empty() {
                    return f.is_empty() || "default follows all modes".contains(&f);
                }
                if f.is_empty() {
                    return true;
                }
                m.id.to_ascii_lowercase().contains(&f)
                    || short_model(&m.id).to_ascii_lowercase().contains(&f)
                    || m.connection
                        .as_deref()
                        .is_some_and(|c| c.to_ascii_lowercase().contains(&f))
            })
            .collect();
        match self.sort {
            Sort::Relevance => {}
            Sort::Name => v.sort_by(|a, b| {
                a.id.is_empty()
                    .cmp(&b.id.is_empty())
                    .reverse()
                    .then(a.id.cmp(&b.id))
            }),
            Sort::Context => v.sort_by(|a, b| {
                a.id.is_empty().cmp(&b.id.is_empty()).reverse().then(
                    b.context_length
                        .unwrap_or(0)
                        .cmp(&a.context_length.unwrap_or(0)),
                )
            }),
            Sort::Price => v.sort_by(|a, b| {
                // Unknown and "varies" (negative) go last, not first.
                let known = |p: Option<f64>| p.filter(|p| *p >= 0.0).unwrap_or(f64::MAX);
                let pa = known(a.input_per_million);
                let pb = known(b.input_per_million);
                a.id.is_empty()
                    .cmp(&b.id.is_empty())
                    .reverse()
                    .then(pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal))
            }),
        }
        v
    }

    /// Take a `ModelsListed` event. The list is every keyed connection's
    /// (the panel's opening) or one connection's (startup's, or `/provider`
    /// choosing one). It replaces the rows of the connections it carries
    /// and of those it says it `covered`, even to none (an account with no
    /// model that takes tools has an empty list, not its old one), and
    /// keeps the rest, so a one-connection list landing after the full one
    /// does not shrink the seats to that connection. Rows of a connection
    /// that has lost its key go. "Loading" ends when every keyed
    /// connection has been covered or has `failed` (no list and no cache:
    /// its built-in rows stay), not on the first list to land.
    pub fn set_models(
        &mut self,
        view: &View,
        models: &[ModelInfo],
        covered: &[String],
        failed: &[String],
    ) {
        let on = |m: &ModelInfo| {
            m.connection
                .clone()
                .unwrap_or_else(|| view.connection.clone())
        };
        if !models.is_empty() || !covered.is_empty() {
            let keyed = |c: &str| {
                c == view.connection || view.connections.iter().any(|r| r.name == c && r.has_key)
            };
            let mut replaced: BTreeSet<String> = models.iter().map(on).collect();
            replaced.extend(covered.iter().cloned());
            let mut by_connection: BTreeMap<String, Vec<ModelInfo>> = BTreeMap::new();
            for m in models {
                // A row of a connection that has no key now (removed in
                // `/provider` while its list was out) is nobody's.
                if keyed(&on(m)) {
                    by_connection.entry(on(m)).or_default().push(m.clone());
                }
            }
            for m in self.items.iter().filter(|m| !m.id.is_empty()) {
                let c = on(m);
                if !replaced.contains(&c) && keyed(&c) {
                    by_connection.entry(c).or_default().push(m.clone());
                }
            }
            let mut v = vec![default_row(&view.connection)];
            v.extend(by_connection.into_values().flatten());
            self.items = v;
            self.selected = self.selected.min(self.items.len().saturating_sub(1));
        }
        self.settled.extend(covered.iter().cloned());
        self.settled.extend(failed.iter().cloned());
        self.loading = view
            .connections
            .iter()
            .any(|c| c.has_key && !self.settled.contains(&c.name));
        self.select_current(view);
    }

    /// Put the cursor on the model in use, as the list opens: with hundreds
    /// in a catalog, starting at the top meant scrolling to find it.
    fn select_current(&mut self, view: &View) {
        if !view.composer.text().is_empty() {
            return;
        }
        let (model, connection) = match &self.assign_role {
            None => (view.model.clone(), Some(view.connection.clone())),
            // A hat that follows the others is on the `default` row.
            Some(role) => view
                .hats
                .get(role)
                .filter(|r| r.is_override())
                .map(|r| (r.model.clone().unwrap_or_default(), r.connection.clone()))
                .unwrap_or_default(),
        };
        self.highlight(view, &model, connection.as_deref());
    }

    /// Put the highlight on `model` from `connection`: one model can be on
    /// two connections, and the connection decides which provider runs it.
    /// Matching the id alone put it on the first connection's row, and
    /// enter then moved the seat there.
    fn highlight(&mut self, view: &View, model: &str, connection: Option<&str>) {
        let list = self.filtered(view);
        let same = |m: &&ModelInfo| {
            m.id == model
                && connection
                    .is_none_or(|c| m.connection.as_deref().unwrap_or(&view.connection) == c)
        };
        if let Some(i) = list.iter().position(same) {
            self.selected = i;
        } else if let Some(i) = list.iter().position(|m| m.id == model) {
            self.selected = i;
        }
    }

    /// The seats: the model the rest follow ("All hats"), then each hat.
    fn seats(view: &View) -> Vec<(Option<&'static str>, String)> {
        let mut v = vec![(None, "All modes".to_string())];
        for r in view.seat_roles() {
            let mut label = r.to_string();
            label[..1].make_ascii_uppercase();
            v.push((Some(*r), label));
        }
        v
    }

    /// The seat chosen: 0 is the model every hat uses.
    fn seat(&self) -> usize {
        match &self.assign_role {
            None => 0,
            Some(r) => HAT_ROLES.iter().position(|c| c == r).map_or(0, |i| i + 1),
        }
    }

    /// Choose seat `to`: every seat reads the same list, every keyed
    /// connection's models, asked for when the panel opened.
    fn choose_seat(&mut self, view: &View, to: usize) {
        let to = to.min(SEATS - 1);
        self.assign_role = (to > 0).then(|| view.seat_roles()[to - 1].to_string());
        self.selected = 0;
        self.refusal = None;
        self.select_current(view);
    }

    /// What a seat runs on now, short, and whether it follows the others.
    fn seat_model(view: &View, role: Option<&str>) -> (String, bool) {
        match role {
            None => (short_model(&view.model).to_string(), false),
            Some(role) => match view
                .hats
                .get(role)
                .filter(|r| r.is_override())
                .and_then(|r| r.model.as_deref())
            {
                Some(m) => (short_model(m).to_string(), false),
                None => ("follows all modes".into(), true),
            },
        }
    }

    /// The seats column's width in a body `width` wide.
    /// The list comes first: it gets 80 columns, enough for a long model
    /// name, both prices, and its connection, before the seats take more
    /// than their narrowest.
    fn seats_width(width: usize) -> usize {
        width.saturating_sub(LIST_WIDTH + 1).clamp(22, 34)
    }

    /// The filter's text as a model id to use as typed, when no listed
    /// model is that id: an id the list doesn't carry (an OpenRouter
    /// `:nitro` variant, a model just out). The last row offers it, as the
    /// window's "Use model id…" row does, checked by the same function.
    fn typed_id(&self, view: &View) -> Option<String> {
        let id = ryter_app::typed_model_id(view.composer.text()).ok()?;
        (!self.items.iter().any(|m| m.id == id)).then_some(id)
    }

    /// The connection a typed id runs on: the seat's own, else the
    /// session's.
    fn typed_connection(&self, view: &View) -> String {
        self.assign_role
            .as_ref()
            .and_then(|r| view.hats.get(r))
            .filter(|r| r.is_override())
            .and_then(|r| r.connection.clone())
            .unwrap_or_else(|| view.connection.clone())
    }

    /// The seats column, a line per row of the body.
    fn seat_lines(
        &self,
        view: &View,
        width: usize,
        h: usize,
        theme: Theme,
    ) -> Vec<Vec<Span<'static>>> {
        use ratatui::style::Modifier;
        let on = self.seat();
        let pad = |s: String, w: usize| wrap::pad_right(&wrap::truncate(&s, w), w);
        let mut rows: Vec<Vec<Span<'static>>> = vec![vec![Span::styled(
            pad(" SEATS".into(), width),
            theme.panel_muted().add_modifier(Modifier::BOLD),
        )]];
        // Narrow, each seat's model goes on a line of its own, so its
        // name isn't cut to a few letters.
        let stacked = width < 30;
        for (i, (role, label)) in Self::seats(view).into_iter().enumerate() {
            let here = i == on;
            let cursor = if here { "›" } else { " " };
            let mark = if self.changed[i] { "✓" } else { " " };
            let (model, follows) = Self::seat_model(view, role);
            let head = format!("{cursor}{mark} {label:<9} ");
            let room = width.saturating_sub(wrap::width(&head));
            let label_style = match (here, self.focus) {
                (true, Focus::Seats) => theme.on_panel(theme.accent).add_modifier(Modifier::BOLD),
                (true, Focus::Models) => theme.on_panel(theme.accent),
                _ => theme.on_panel(theme.fg),
            };
            let mark_style = theme.on_panel(theme.success);
            let model_style = if follows {
                theme.panel_muted()
            } else {
                theme.on_panel(theme.fg)
            };
            if stacked {
                rows.push(vec![
                    Span::styled(cursor.to_string(), label_style),
                    Span::styled(mark.to_string(), mark_style),
                    Span::styled(
                        pad(format!(" {label}"), width.saturating_sub(2)),
                        label_style,
                    ),
                ]);
                rows.push(vec![Span::styled(
                    pad(format!("   {model}"), width),
                    model_style,
                )]);
            } else {
                rows.push(vec![
                    Span::styled(cursor.to_string(), label_style),
                    Span::styled(mark.to_string(), mark_style),
                    Span::styled(format!(" {label:<9} "), label_style),
                    Span::styled(pad(model, room), model_style),
                ]);
            }
        }
        while rows.len() < h.saturating_sub(1) {
            rows.push(vec![Span::styled(" ".repeat(width), theme.panel())]);
        }
        rows.truncate(h.saturating_sub(1));
        rows.push(hints(&[("↑↓", "seat"), ("→", "models")], width, theme));
        rows
    }
}

/// `key label` pairs, padded to `width`.
fn hints(keys: &[(&str, &str)], width: usize, theme: Theme) -> Vec<Span<'static>> {
    use ratatui::style::Modifier;
    let mut spans = vec![Span::styled(" ", theme.panel())];
    let mut used = 1;
    for (i, (key, label)) in keys.iter().enumerate() {
        let gap = if i > 0 { "   " } else { "" };
        let piece = wrap::width(gap) + wrap::width(key) + 1 + wrap::width(label);
        if used + piece > width {
            break;
        }
        let color = match *key {
            "enter" => theme.success,
            "esc" => theme.error,
            _ => theme.accent,
        };
        spans.push(Span::styled(gap.to_string(), theme.panel()));
        spans.push(Span::styled(
            key.to_string(),
            theme.on_panel(color).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {label}"), theme.panel_muted()));
        used += piece;
    }
    spans.push(Span::styled(
        " ".repeat(width.saturating_sub(used)),
        theme.panel(),
    ));
    spans
}

impl Models {
    /// A key for the filter. The highlight goes back to the first match only
    /// when the filter's text changed: a key that only moves within it (→,
    /// home, end) leaves the highlight where it was. → used to reset it, and
    /// on a role the first row is `default`, so → then enter dropped the
    /// role's model.
    fn filter_key(&mut self, key: KeyEvent, view: &mut View) {
        let before = view.composer.text().to_string();
        super::edit_field(&mut view.composer, key);
        if view.composer.text() != before {
            self.selected = 0;
        }
    }

    /// Keys on the seats side: ↑↓ chooses a seat, → or enter goes to its
    /// models, and typing starts a filter there.
    fn seat_key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let seat = self.seat();
        match key.code {
            KeyCode::Up => {
                self.choose_seat(view, seat.saturating_sub(1));
                Outcome::Stay
            }
            KeyCode::Down => {
                self.choose_seat(view, seat + 1);
                Outcome::Stay
            }
            KeyCode::Right | KeyCode::Enter => {
                self.focus = Focus::Models;
                Outcome::Stay
            }
            KeyCode::Char(_) => {
                self.focus = Focus::Models;
                self.filter_key(key, view);
                Outcome::Stay
            }
            KeyCode::Backspace if !view.composer.is_empty() => {
                self.focus = Focus::Models;
                self.filter_key(key, view);
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }
}

fn default_row(connection: &str) -> ModelInfo {
    ModelInfo {
        id: String::new(),
        context_length: None,
        input_per_million: None,
        output_per_million: None,
        cached_per_million: None,
        cache_write_per_million: None,
        connection: Some(connection.to_string()),
        created: None,
        tools: None,
        images: None,
        runtime: None,
        reasoning: None,
    }
}

impl Panel for Models {
    fn kind(&self) -> &'static str {
        "models"
    }

    fn title(&self, _view: &View) -> String {
        "models".into()
    }

    fn status(&self, view: &View) -> String {
        if let Some(why) = &self.refusal {
            return wrap::truncate(why, 48);
        }
        let n = self.filtered(view).len();
        if let Some(note) = &view.models_note {
            format!("{n} · {note}")
        } else if self.loading {
            format!("{n} · loading")
        } else {
            format!("{n} · sort {}", self.sort.label())
        }
    }

    fn legend(&self, _view: &View) -> String {
        match self.focus {
            Focus::Seats => "↑↓ seat · → models · esc done".into(),
            // On the first seat the choice is every hat's.
            Focus::Models if self.assign_role.is_none() => {
                "↑↓ move · enter set for all modes · ← seats · → window/price · tab reasoning · s sort · esc done"
                    .into()
            }
            Focus::Models => {
                "↑↓ move · enter set · ← seats · → window/price · tab reasoning · s sort · esc done"
                    .into()
            }
        }
    }

    fn inline_input(&self) -> bool {
        true
    }

    fn input_indent(&self, width: u16) -> u16 {
        // `width` is the body's, as `render` gets it.
        u16::try_from(Self::seats_width(usize::from(width)) + 1).unwrap_or(0)
    }

    fn keys_in_body(&self) -> bool {
        true
    }

    fn input(&self, _view: &View) -> Option<String> {
        Some("filter".into())
    }

    fn prefill(&self, _view: &View) -> Option<String> {
        self.kept_filter.clone()
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height);
        let left_w = Self::seats_width(w);
        let right_w = w.saturating_sub(left_w + 1);
        let seats = self.seat_lines(view, left_w, h, theme);
        // The right side: the search (drawn over its first row), the table,
        // the highlighted model's facts, then its keys.
        let typed = self.typed_id(view);
        // A filter refused as an id says why on the typed row's line.
        let refused = typed
            .is_none()
            .then(|| ryter_app::typed_id_refusal(view.composer.text()))
            .flatten();
        let under = usize::from(typed.is_some() || refused.is_some());
        let rows_h = h.saturating_sub(4 + under).max(1);
        let list = self.filtered(view);
        let n = list.len();
        let total = n + usize::from(typed.is_some());
        let sel = self.selected.min(total.saturating_sub(1));
        // On the typed row the table's last rows stay in view.
        let first = super::window(sel.min(n.saturating_sub(1)), n, rows_h);
        let on_typed = typed.is_some() && sel == n;
        let cells = |m: &ModelInfo| -> Vec<String> {
            if m.id.is_empty() {
                return vec![
                    "default (follows all modes)".into(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    // The connection the session is on now: the row
                    // was made as the panel opened, and All hats may
                    // have moved the session since.
                    view.connection.clone(),
                ];
            }
            // Your own window and price, where you set one (→).
            let own = view.pricing.get(&m.id);
            vec![
                m.id.clone(),
                match view.context_windows.get(&m.id) {
                    Some(w) => format_tokens(*w),
                    // What the local runtime runs it at, marked so.
                    None => match (m.context_length, &m.runtime) {
                        (Some(c), Some(_)) => format!(
                            "{} {}",
                            format_tokens(c),
                            ryter_core::llm::runtime::RUNTIME_MARK
                        ),
                        (Some(c), None) => format_tokens(c),
                        (None, _) => "?".into(),
                    },
                },
                price(
                    own.and_then(|p| p.input_per_million)
                        .or(m.input_per_million),
                ),
                price(
                    own.and_then(|p| p.output_per_million)
                        .or(m.output_per_million),
                ),
                view.reasoning_label(&m.id).to_string(),
                m.connection
                    .clone()
                    .unwrap_or_else(|| view.connection.clone()),
            ]
        };
        // The columns are sized by every model the panel can list, not by
        // the rows on screen: scrolling or searching then never moves the
        // context, price, reasoning and connection columns.
        let measure: Vec<Vec<String>> = self.filtered_by("").into_iter().map(cells).collect();
        let rows: Vec<Vec<String>> = list
            .iter()
            .skip(first)
            .take(rows_h)
            .map(|m| cells(m))
            .collect();
        // Models that can't call tools can't read a file or run a test:
        // listed, but dimmed.
        let toolless: Vec<bool> = list
            .iter()
            .skip(first)
            .take(rows_h)
            .map(|m| m.tools == Some(false))
            .collect();
        // The cursor shows on the side the keys move.
        let cursor = (self.focus == Focus::Models && !on_typed).then(|| sel.saturating_sub(first));
        // The model's name and its prices show at every width. Short of
        // room, reasoning and context go first, then the connection; the
        // facts line below gives all three for the one highlighted.
        let shown: &[usize] = if right_w >= LIST_WIDTH {
            &[0, 1, 2, 3, 4, 5]
        } else if right_w >= 60 {
            &[0, 2, 3, 5]
        } else {
            &[0, 2, 3]
        };
        let pick = |all: &[&'static str]| shown.iter().map(|&i| all[i]).collect::<Vec<_>>();
        let pick_cols = |rows: Vec<Vec<String>>| -> Vec<Vec<String>> {
            rows.into_iter()
                .map(|r| shown.iter().map(|&i| r[i].clone()).collect())
                .collect()
        };
        let measure = pick_cols(measure);
        let rows = pick_cols(rows);
        let aligns = [
            widgets::Al::L,
            widgets::Al::R,
            widgets::Al::R,
            widgets::Al::R,
            widgets::Al::L,
            widgets::Al::L,
        ];
        let mut table = widgets::table_sized(
            &pick(&[
                "model",
                "context",
                "in/M",
                "out/M",
                "reasoning",
                "connection",
            ]),
            &measure,
            &rows,
            &shown.iter().map(|&i| aligns[i]).collect::<Vec<_>>(),
            cursor,
            right_w,
            theme,
        );
        for (i, off) in toolless.iter().enumerate() {
            if *off && Some(i) != cursor {
                if let Some(line) = table.get_mut(i + 1) {
                    for span in &mut line.spans {
                        span.style = span.style.fg(theme.dim);
                    }
                }
            }
        }
        if self.loading && n <= 1 {
            let frame = SPINNER[(view.now_ms / 80) as usize % SPINNER.len()];
            table.push(Line::from(vec![
                Span::styled(format!(" {frame} "), theme.on_panel(theme.accent)),
                Span::styled("loading models…", theme.panel_muted()),
            ]));
        }
        let mut right: Vec<Line<'static>> = vec![widgets::blank(theme)];
        right.extend(table);
        if let Some(id) = &typed {
            // Under the list, a line of its own: "use model id … on …".
            let text = wrap::truncate(
                &format!(" use model id {id} on {} ", self.typed_connection(view)),
                right_w,
            );
            let style = if on_typed && self.focus == Focus::Models {
                theme.selected()
            } else {
                theme.on_panel(theme.accent)
            };
            right.push(Line::from(Span::styled(text, style)));
        } else if let Some(why) = &refused {
            let text = wrap::truncate(&format!(" {why} "), right_w);
            right.push(Line::from(Span::styled(text, theme.on_panel(theme.warn))));
        }
        while right.len() < h.saturating_sub(2) {
            right.push(widgets::blank(theme));
        }
        right.truncate(h.saturating_sub(2));
        // The highlighted model's facts (R-POP-29).
        // The connection leads, so no cut at the edge hides the provider,
        // however long the model's id.
        let facts = if on_typed {
            Some(format!(
                "{} · {} · typed by hand: not in the list, tried when chosen",
                self.typed_connection(view),
                typed.as_deref().unwrap_or_default()
            ))
        } else {
            list.get(sel).map(|m| {
                if m.id.is_empty() {
                    format!("{} · follows all modes: {}", view.connection, view.model)
                } else {
                    let rates = match (m.input_per_million, m.output_per_million) {
                        // A router's price varies by where it routes (listed as
                        // -1): it read "$-1000000/M input".
                        (Some(i), Some(o)) if i < 0.0 || o < 0.0 => "price varies by route".into(),
                        (Some(i), Some(o)) => {
                            format_rates(Some(ryter_core::Rates::per_million(i, o)))
                        }
                        _ => "price unknown".into(),
                    };
                    let reasoning = match view.reasoning_label(&m.id) {
                        "auto" => format!(
                            "auto ({} in {})",
                            view.reasoning_effective(view.mode, &m.id),
                            view.mode_label()
                        ),
                        l => l.to_string(),
                    };
                    let conn = m.connection.as_deref().unwrap_or(&view.connection);
                    // Yours where you set one (→), said so.
                    let window = match view.context_windows.get(&m.id) {
                        Some(w) => format!("{} ctx (yours)", format_tokens(*w)),
                        None => match (m.context_length, &m.runtime) {
                            // The runtime said it: which, from what, and
                            // whether the model is loaded.
                            (Some(c), Some(f)) => {
                                format!("{} ctx ({})", format_tokens(c), f.note)
                            }
                            (Some(c), None) => format!("{} ctx", format_tokens(c)),
                            (None, _) => "ctx ?".into(),
                        },
                    };
                    let rates = match view.pricing.get(&m.id) {
                        Some(p) => match (p.input_per_million, p.output_per_million) {
                            (Some(i), Some(o)) => format!(
                                "{} (yours)",
                                format_rates(Some(ryter_core::Rates::per_million(i, o)))
                            ),
                            _ => rates,
                        },
                        None => rates,
                    };
                    format!(
                        "{conn} · {} · reasoning {reasoning} · {window} · {rates}",
                        m.id
                    )
                }
            })
        };
        right.push(match facts {
            Some(text) => widgets::note(&wrap::truncate(&text, right_w.saturating_sub(2)), theme),
            None => widgets::blank(theme),
        });
        // On the first seat the choice is every hat's.
        let set = if self.assign_role.is_none() {
            "set for all modes"
        } else {
            "set"
        };
        right.push(Line::from(hints(
            &[
                ("enter", set),
                ("←", "seats"),
                ("esc", "done"),
                ("tab", "reasoning"),
                ("s", "sort"),
                ("→", "window/price"),
            ],
            right_w,
            theme,
        )));
        let rule = Span::styled("│", theme.panel_muted());
        let lines = seats
            .into_iter()
            .zip(right)
            .map(|(mut l, r)| {
                l.push(rule.clone());
                l.extend(r.spans);
                Line::from(l)
            })
            .collect();
        Body {
            lines,
            scroll: (n > rows_h).then_some((first, n)),
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if key.code == KeyCode::Esc {
            view.composer.clear();
            return Outcome::Close;
        }
        if self.focus == Focus::Seats {
            return self.seat_key(key, view);
        }
        let n = self.filtered(view).len();
        // The rows, and the typed id's row under them when there is one.
        let typed = self.typed_id(view);
        let total = n + usize::from(typed.is_some());
        match key.code {
            KeyCode::Up => {
                self.selected = super::step(self.selected.min(total.saturating_sub(1)), -1, total);
                Outcome::Stay
            }
            KeyCode::Down => {
                self.selected = super::step(self.selected.min(total.saturating_sub(1)), 1, total);
                Outcome::Stay
            }
            KeyCode::PageUp => {
                self.selected = self.selected.saturating_sub(8);
                Outcome::Stay
            }
            KeyCode::PageDown => {
                self.selected = (self.selected + 8).min(total.saturating_sub(1));
                Outcome::Stay
            }
            // The typed id's row: the seat runs it on its connection.
            KeyCode::Enter if typed.is_some() && self.selected.min(total - 1) == n => {
                let model = typed.unwrap_or_default();
                let connection = self.typed_connection(view);
                view.composer.clear();
                let set = match &self.assign_role {
                    Some(role) => Action::SetHatModel {
                        role: role.clone(),
                        connection,
                        model,
                    },
                    None => Action::SetModel {
                        connection: Some(connection),
                        model,
                    },
                };
                let seat = self.seat();
                self.changed[seat] = true;
                self.focus = Focus::Seats;
                if seat + 1 < SEATS {
                    self.choose_seat(view, seat + 1);
                } else {
                    self.selected = 0;
                }
                Outcome::Act(set)
            }
            KeyCode::Char('s') if view.composer.is_empty() => {
                self.sort = self.sort.next();
                Outcome::Stay
            }
            // This model's window and price, saved as yours.
            // At the filter's end, where → has nothing left to move over.
            KeyCode::Right
                if view.composer.cursor() == view.composer.text().len()
                    && self.selected.min(total.saturating_sub(1)) < n =>
            {
                let Some(m) = self
                    .filtered(view)
                    .get(self.selected.min(n.saturating_sub(1)))
                    .map(|m| (*m).clone())
                    .filter(|m| !m.id.is_empty())
                else {
                    return Outcome::Stay;
                };
                self.kept_filter = Some(view.composer.text().to_string());
                Outcome::Push(Box::new(super::model_override::ModelOverride::new(&m)))
            }
            // Back to the seats, the filter kept.
            KeyCode::Left => {
                self.focus = Focus::Seats;
                Outcome::Stay
            }
            // Tab / Shift+Tab: how hard this model reasons, wherever it
            // runs: auto, each level it takes on its row's connection, the
            // model's own (0.77.0).
            KeyCode::Tab | KeyCode::BackTab => {
                let Some(m) = self
                    .filtered(view)
                    .get(self.selected.min(n.saturating_sub(1)))
                    .map(|m| (*m).clone())
                    .filter(|m| !m.id.is_empty())
                else {
                    return Outcome::Stay;
                };
                Outcome::Act(Action::CycleModelReasoning {
                    connection: m.connection.unwrap_or_else(|| view.connection.clone()),
                    model: m.id,
                    forward: key.code == KeyCode::Tab,
                })
            }
            // Set the seat's model, and go back to the seats, on the next
            // one: the panel stays open until esc.
            KeyCode::Enter => {
                let Some(m) = self
                    .filtered(view)
                    .get(self.selected.min(n.saturating_sub(1)))
                    .cloned()
                    .cloned()
                else {
                    return Outcome::Stay;
                };
                view.composer.clear();
                let set = match &self.assign_role {
                    Some(role) if m.id.is_empty() => Action::ResetHatModel(role.clone()),
                    Some(role) => Action::SetHatModel {
                        role: role.clone(),
                        connection: m.connection.unwrap_or_else(|| view.connection.clone()),
                        model: m.id,
                    },
                    // All hats: the model, on the connection its row came
                    // from; the session moves there if it is not on it.
                    None => Action::SetModel {
                        connection: Some(m.connection.unwrap_or_else(|| view.connection.clone())),
                        model: m.id,
                    },
                };
                let seat = self.seat();
                self.changed[seat] = true;
                self.focus = Focus::Seats;
                if seat + 1 == SEATS {
                    // The last seat stays chosen. Its list must open on the
                    // model just set: reading the seat now would find the
                    // one before, as the set hasn't been applied yet.
                    let (model, connection) = match &set {
                        Action::SetModel { model, connection } => {
                            (model.clone(), connection.clone())
                        }
                        Action::SetHatModel {
                            model, connection, ..
                        } => (model.clone(), Some(connection.clone())),
                        _ => (String::new(), None),
                    };
                    self.highlight(view, &model, connection.as_deref());
                    return Outcome::Act(set);
                }
                self.choose_seat(view, seat + 1);
                Outcome::Act(set)
            }
            _ => {
                self.filter_key(key, view);
                Outcome::Stay
            }
        }
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        // Two panes: room for the seats' models and the list's names.
        (super::WIDE, 22)
    }

    fn on_notice(&mut self, n: &Notice, view: &mut View) {
        match n {
            Notice::Models {
                models,
                covered,
                failed,
            } => self.set_models(view, models, covered, failed),
            Notice::ModelChecked {
                model,
                result: Err(why),
                ..
            } => {
                self.refusal = Some(format!("{model}: {why}"));
            }
            Notice::ModelChecked { result: Ok(()), .. } => {
                self.refusal = None;
            }
            _ => {}
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn row(id: &str, conn: &str, rates: Option<(f64, f64)>) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            context_length: Some(200_000),
            input_per_million: rates.map(|r| r.0),
            output_per_million: rates.map(|r| r.1),
            cached_per_million: None,
            cache_write_per_million: None,
            connection: Some(conn.into()),
            created: None,
            tools: Some(true),
            images: None,
            runtime: None,
            reasoning: None,
        }
    }

    fn key(p: &mut Models, v: &mut View, code: KeyCode) -> Outcome {
        p.key(KeyEvent::new(code, KeyModifiers::NONE), v)
    }

    fn text(p: &Models, v: &View) -> String {
        // The panel's full width: seats on one line each.
        p.render(v, 122, 20, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    /// A list for a connection that has no key now, removed in `/provider`
    /// while its list was out, puts no rows on the picker.
    #[test]
    fn a_list_for_a_connection_without_a_key_is_ignored() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(
            &v,
            &[
                row("x-ai/grok-4.7", "openrouter", Some((2.0, 6.0))),
                row("grok-4.6", "gone", Some((2.0, 6.0))),
            ],
            &["openrouter".into(), "spacexsi".into(), "gone".into()],
            &[],
        );
        let conns: Vec<String> = p
            .filtered(&v)
            .iter()
            .map(|m| m.connection.clone().unwrap_or_default())
            .collect();
        assert_eq!(conns, vec!["openrouter".to_string()]);
        assert!(!p.loading);
    }

    /// A window a local runtime said is marked in the table, and the
    /// highlighted row's facts say which runtime, from what, and whether
    /// the model is loaded (#222).
    #[test]
    fn a_runtime_window_is_marked_as_the_runtimes() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        let mut m = row("qwen3:8b", "openrouter", None);
        m.context_length = Some(8192);
        m.runtime = Some(ryter_core::llm::runtime::RuntimeFacts {
            runtime: "Ollama".into(),
            source: "num_ctx".into(),
            loaded: Some(true),
            note: "from Ollama's num_ctx · loaded".into(),
        });
        p.set_models(&v, &[m], &["openrouter".into()], &[]);
        let t = text(&p, &v);
        assert!(t.contains("8.2k live"), "{t}");
        p.focus = Focus::Models;
        p.selected = p
            .filtered(&v)
            .iter()
            .position(|m| m.id == "qwen3:8b")
            .unwrap();
        let t: String = p
            .render(&v, 170, 20, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(
            t.contains("8.2k ctx (from Ollama's num_ctx · loaded)"),
            "{t}"
        );
        // Your own window wins, and is said to be yours.
        v.context_windows.insert("qwen3:8b".into(), 16_000);
        let t = text(&p, &v);
        assert!(!t.contains("8.2k live"), "{t}");
        assert!(t.contains("16k ctx (yours)"), "{t}");
    }

    /// The `default` row names the connection the session is on now, not
    /// the one it was on when the panel opened: All hats may have moved it.
    #[test]
    fn the_default_row_follows_the_sessions_connection() {
        let mut v = hats_view();
        let p = Models::new(&mut v, Some("plan".into()));
        let row = |t: String| {
            t.lines()
                .find(|l| l.contains("default (follows all modes)"))
                .map(str::to_string)
                .unwrap_or_default()
        };
        let line = row(text(&p, &v));
        assert!(line.contains("openrouter"), "{line}");
        v.connection = "spacexsi".into();
        let line = row(text(&p, &v));
        assert!(
            line.contains("spacexsi") && !line.contains("openrouter"),
            "{line}"
        );
    }

    /// The view with two keyed connections, as the rows of both reach the
    /// picker only for connections it lists as keyed.
    fn hats_view() -> View {
        let mut v = View::new("openrouter".into(), "x-ai/grok-4.7".into(), "/tmp".into());
        v.mode = ryter_core::Role::Build;
        for name in ["openrouter", "spacexsi"] {
            v.connections.push(crate::view::ConnRow {
                name: name.into(),
                kind: name.into(),
                model: String::new(),
                has_key: true,
                openrouter: false,
                routing: None,
            });
        }
        v.hats.insert(
            "build".into(),
            ryter_core::RoleModel {
                connection: Some("openrouter".into()),
                model: Some("qwen/qwen3.7-max".into()),
            },
        );
        v
    }

    fn catalog() -> Vec<ModelInfo> {
        vec![
            row("x-ai/grok-4.7", "openrouter", Some((2.0, 6.0))),
            row("qwen/qwen3.7-max", "openrouter", Some((1.6, 6.4))),
            row("minimax/minimax-m2.7", "openrouter", Some((0.3, 1.2))),
            row("grok-4.6", "spacexsi", Some((2.0, 6.0))),
        ]
    }

    /// In the one mode the seats are the hats: "All hats", then Plan, Build
    /// and Review, each following it until it has a model of its own. One
    /// visit sets them all, and a hat's seat names the hat when it is set.
    #[test]
    fn the_hats_are_the_seats() {
        let mut v = hats_view();
        v.hats.clear();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        let t = text(&p, &v);
        assert!(t.contains("›  All modes grok-4.7"), "{t}");
        for hat in ["Plan", "Build"] {
            assert!(
                t.contains(&format!("{hat:<9} follows all modes")),
                "{hat}:\n{t}"
            );
        }
        assert!(!t.contains("Architect") && !t.contains("Auditor"), "{t}");
        assert_eq!(p.title(&v), "models");

        // Down to Plan, across to its models, and enter gives it one: the
        // cursor goes on to Build.
        key(&mut p, &mut v, KeyCode::Down);
        p.set_models(&v, &catalog(), &[], &[]);
        assert_eq!(p.seat(), 1);
        key(&mut p, &mut v, KeyCode::Right);
        v.composer.set_text("qwen");
        match key(&mut p, &mut v, KeyCode::Enter) {
            Outcome::Act(set) => assert!(
                matches!(
                    &set,
                    Action::SetHatModel { role, model, connection }
                        if role == "plan" && model == "qwen/qwen3.7-max" && connection == "openrouter"
                ),
                "{set:?}"
            ),
            _ => panic!("set the plan mode's model"),
        }
        assert_eq!((p.focus, p.seat()), (Focus::Seats, 2));
        // As the loop applies it, the seat shows it, and the hat it is on
        // says so wherever the model is named.
        v.hats.insert(
            "plan".into(),
            ryter_core::RoleModel {
                connection: Some("openrouter".into()),
                model: Some("qwen/qwen3.7-max".into()),
            },
        );
        let t = text(&p, &v);
        assert!(t.contains("Plan      qwen3.7-max"), "{t}");
        assert!(t.contains("Build     follows all modes"), "{t}");
        assert_eq!(v.hat_model(), "x-ai/grok-4.7", "the build mode follows");
        v.mode = ryter_core::Role::Plan;
        assert_eq!(v.hat_model(), "qwen/qwen3.7-max");
    }

    /// The All hats seat lists every keyed connection's models, as a hat's
    /// seat does, and enter carries the row's connection: a model from
    /// another connection moves the session there. It used to list the
    /// session's connection alone, so with two keys the other's models
    /// were under every hat but not under All hats.
    #[test]
    fn all_hats_lists_every_connection_and_enter_carries_the_rows_connection() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        let t = text(&p, &v);
        assert!(
            t.contains("grok-4.6 ") && t.contains("spacexsi") && t.contains("grok-4.7"),
            "both connections:\n{t}"
        );
        assert!(!t.contains("default"), "{t}");
        for c in "grok-4.6".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetModel { model, connection })
                if model == "grok-4.6" && connection.as_deref() == Some("spacexsi")
        ));
        // The session is on openrouter; a model of its own carries it too.
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "qwen".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetModel { model, connection })
                if model == "qwen/qwen3.7-max" && connection.as_deref() == Some("openrouter")
        ));
    }

    /// An id the list doesn't carry is offered as typed, on the last row,
    /// checked by ryter-app as the window's "Use model id…" is: Enter on it
    /// sets the seat to it, on the seat's connection. An id the list has is
    /// not offered twice.
    #[test]
    fn a_typed_id_the_list_lacks_can_be_used() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "x-ai/grok-4.7:nitro".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        let t = text(&p, &v);
        assert!(
            t.contains("use model id x-ai/grok-4.7:nitro on openrouter"),
            "{t}"
        );
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetModel { model, connection })
                if model == "x-ai/grok-4.7:nitro" && connection.as_deref() == Some("openrouter")
        ));
        // A hat's seat: its own connection, and the hat's model.
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &catalog(), &[], &[]);
        for c in "qwen".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        // The row that matches comes first; the typed row is under it.
        key(&mut p, &mut v, KeyCode::Down);
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, model, connection })
                if role == "build" && model == "qwen" && connection == "openrouter"
        ));
        // A listed id: no typed row.
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "grok-4.6".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert!(!text(&p, &v).contains("use model id"));
    }

    /// An id pasted with a zero-width space gets no typed row, and the
    /// line under the list says why, in ryter-app's words.
    #[test]
    fn a_refused_typed_id_says_why() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "openai/gpt-5\u{200B}".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        let t = text(&p, &v);
        assert!(!t.contains("use model id"), "{t}");
        assert!(
            t.contains("can't use the filter as a model id: a model id is printable"),
            "{t}"
        );
        // A plain search says nothing of the sort.
        v.composer.clear();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "grok".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert!(!text(&p, &v).contains("can't use the filter"));
    }

    /// #250: an id with spaces in it is a model like any other: a listed
    /// one is found by a filter with spaces and chosen whole, and one the
    /// list lacks is offered as typed, the spaces kept, on any seat.
    #[test]
    fn an_id_with_spaces_is_found_typed_and_chosen() {
        let mut v = hats_view();
        let mut rows = catalog();
        rows.push(row("Qwen 3 8B Instruct", "openrouter", None));
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &rows, &[], &[]);
        key(&mut p, &mut v, KeyCode::Right);
        for c in "Qwen 3 8B Instruct".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        let t = text(&p, &v);
        assert!(t.contains("Qwen 3 8B Instruct"), "{t}");
        assert!(
            !t.contains("use model id"),
            "a listed id isn't offered twice:\n{t}"
        );
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetModel { model, connection })
                if model == "Qwen 3 8B Instruct" && connection.as_deref() == Some("openrouter")
        ));

        // Typed, on the build seat: the typed row is the one Enter takes
        // when nothing is listed.
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &rows, &[], &[]);
        for c in "lmstudio-community/Meta Llama 3.1 8B".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        let t = text(&p, &v);
        assert!(
            t.contains("use model id lmstudio-community/Meta Llama 3.1 8B"),
            "{t}"
        );
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, model, connection })
                if role == "build"
                    && model == "lmstudio-community/Meta Llama 3.1 8B"
                    && connection == "openrouter"
        ));
    }

    /// Every seat is set in one visit: the seats beside the list, and
    /// enter sets the seat's model and goes back to the seats, on the next
    /// one. It used to close after every seat, so four seats took four
    /// visits.
    #[test]
    fn every_seat_is_set_without_leaving_the_panel() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        let t = text(&p, &v);
        assert!(
            t.contains("SEATS") && t.contains("›  All modes grok-4.7"),
            "{t}"
        );
        assert!(
            t.contains("Plan      follows all modes") && t.contains("Build     qwen3.7-max"),
            "{t}"
        );
        assert_eq!(p.focus, Focus::Seats);
        assert_eq!(p.title(&v), "models");

        // All hats: → to its models, enter sets it, and the cursor is back
        // on the seats, on the architect.
        assert!(matches!(key(&mut p, &mut v, KeyCode::Right), Outcome::Stay));
        assert_eq!(p.focus, Focus::Models);
        // On this seat the choice is every hat's, and the keys say so.
        assert!(p.legend(&v).contains("enter set for all modes"));
        v.composer.set_text("grok-4.7");
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetModel { model, connection })
                if model == "x-ai/grok-4.7" && connection.as_deref() == Some("openrouter")
        ));
        assert_eq!((p.focus, p.seat()), (Focus::Seats, 1));
        assert!(v.composer.is_empty(), "the filter is cleared");
        p.set_models(&v, &catalog(), &[], &[]);

        // The architect: enter goes to its models, typing filters there.
        key(&mut p, &mut v, KeyCode::Enter);
        for c in "minimax".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, model, .. })
                if role == "plan" && model == "minimax/minimax-m2.7"
        ));
        assert_eq!((p.focus, p.seat()), (Focus::Seats, 2));

        // The builder, the last seat: ← goes back without setting, and
        // typing on the seats side starts a filter at once.
        key(&mut p, &mut v, KeyCode::Right);
        assert!(matches!(key(&mut p, &mut v, KeyCode::Left), Outcome::Stay));
        assert_eq!(p.focus, Focus::Seats);
        for c in "grok-4.6".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert_eq!(p.focus, Focus::Models);
        assert!(
            text(&p, &v).contains("grok-4.6"),
            "every connection for a role"
        );
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, connection, .. })
                if role == "build" && connection == "spacexsi"
        ));
        // Set, the cursor stays on the last seat.
        assert_eq!((p.focus, p.seat()), (Focus::Seats, 2));

        // Each seat set is ticked; esc closes, keeping them.
        let t = text(&p, &v);
        for seat in ["✓ All modes", "✓ Plan", "✓ Build"] {
            assert!(t.contains(seat), "{seat}: {t}");
        }
        assert!(matches!(key(&mut p, &mut v, KeyCode::Esc), Outcome::Close));
    }

    /// ↑↓ moves between seats without wrapping, the list follows the seat
    /// and opens on its model, and opening on a hat
    /// starts in that role's models.
    #[test]
    fn the_list_follows_the_seat() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        assert!(matches!(key(&mut p, &mut v, KeyCode::Up), Outcome::Stay));
        assert_eq!(p.seat(), 0);
        // The first seat's list is every connection's, with no `default`.
        let t = text(&p, &v);
        assert!(t.contains("grok-4.6 ") && !t.contains("default"), "{t}");
        assert!(matches!(key(&mut p, &mut v, KeyCode::Down), Outcome::Stay));
        key(&mut p, &mut v, KeyCode::Down);
        assert_eq!(p.seat(), 2);
        p.set_models(&v, &catalog(), &[], &[]);
        let on = p.filtered(&v)[p.selected].id.clone();
        assert_eq!(
            on, "qwen/qwen3.7-max",
            "the builder's list opens on its model"
        );
        // Build is the last seat: ↓ stops there.
        assert!(matches!(key(&mut p, &mut v, KeyCode::Down), Outcome::Stay));
        assert_eq!(p.seat(), 2);

        let p = Models::new(&mut v, Some("build".into()));
        assert_eq!((p.focus, p.seat()), (Focus::Models, 2));
    }

    /// Keys that only move within the filter (→, home, end) leave the
    /// highlight where it is. → used to send it to the first row, which on
    /// a role is `default`: → then enter dropped the role's model.
    #[test]
    fn moving_in_the_filter_keeps_the_highlight() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &catalog(), &[], &[]);
        let minimax = p
            .filtered(&v)
            .iter()
            .position(|m| m.id == "minimax/minimax-m2.7")
            .unwrap();
        p.selected = minimax;
        for code in [KeyCode::Home, KeyCode::End] {
            assert!(matches!(key(&mut p, &mut v, code), Outcome::Stay));
            assert_eq!(p.selected, minimax, "{code:?}");
        }
        // → at the filter's end opens the row's window and price, and
        // leaves the highlight where it is.
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Right),
            Outcome::Push(_)
        ));
        assert_eq!(p.selected, minimax);
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, model, .. })
                if role == "build" && model == "minimax/minimax-m2.7"
        ));
        // With a filter, typing goes to the first match, and moving within
        // the text doesn't.
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &catalog(), &[], &[]);
        key(&mut p, &mut v, KeyCode::Char('o'));
        assert_eq!(p.selected, 0);
        key(&mut p, &mut v, KeyCode::Down);
        let on = p.selected;
        assert!(on > 0);
        key(&mut p, &mut v, KeyCode::Right);
        key(&mut p, &mut v, KeyCode::Home);
        assert_eq!(p.selected, on);
        key(&mut p, &mut v, KeyCode::Left);
        assert_eq!(p.focus, Focus::Seats, "← on the list goes to the seats");
    }

    /// Setting the last seat keeps it chosen, and its list opens on the
    /// model just set: it used to read the seat before the set landed, so
    /// enter again saved the old model back.
    #[test]
    fn the_last_seat_opens_on_the_model_just_set() {
        let mut v = hats_view();
        v.hats.clear();
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &catalog(), &[], &[]);
        assert_eq!(
            p.filtered(&v)[p.selected].id,
            "",
            "no model of its own yet: the list opens on the row that follows all modes"
        );
        v.composer.set_text("minimax");
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { role, model, .. })
                if role == "build" && model == "minimax/minimax-m2.7"
        ));
        assert_eq!((p.focus, p.seat()), (Focus::Seats, 2));
        assert_eq!(p.filtered(&v)[p.selected].id, "minimax/minimax-m2.7");
        key(&mut p, &mut v, KeyCode::Right);
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { model, .. }) if model == "minimax/minimax-m2.7"
        ));
    }

    /// Narrow, the list drops its connection and reasoning columns, and the
    /// facts line leads with them.
    #[test]
    fn narrow_the_facts_line_names_the_connection() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &catalog(), &[], &[]);
        p.selected = p
            .filtered(&v)
            .iter()
            .position(|m| m.id == "grok-4.6")
            .unwrap();
        let narrow: String = p
            .render(&v, 78, 16, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(!narrow.contains("connection"), "no column: {narrow}");
        assert!(
            narrow.contains("spacexsi · grok-4.6 · reasoning"),
            "{narrow}"
        );
        let wide = text(&p, &v);
        assert!(
            wide.contains("connection") && wide.contains("spacexsi"),
            "{wide}"
        );
    }

    /// One model can be on two connections. The highlight follows the
    /// connection as well as the id, when a seat opens on its model and
    /// after the last seat is set; by id alone it went to the first
    /// connection's row, and enter then moved the seat there. A reviewer's
    /// case: `shared-model` on openrouter and on spacexsi.
    #[test]
    fn a_model_on_two_connections_keeps_its_connection() {
        let mut v = hats_view();
        let mut models = catalog();
        models.push(row("shared-model", "openrouter", Some((1.0, 2.0))));
        models.push(row("shared-model", "spacexsi", Some((1.0, 2.0))));
        v.hats.clear();
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &models, &[], &[]);
        for c in "shared".chars() {
            key(&mut p, &mut v, KeyCode::Char(c));
        }
        assert_eq!(p.selected, 0, "openrouter's copy first");
        key(&mut p, &mut v, KeyCode::Down);
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { connection, model, .. })
                if connection == "spacexsi" && model == "shared-model"
        ));
        let on = p.filtered(&v)[p.selected];
        assert_eq!(
            (on.id.as_str(), on.connection.as_deref()),
            ("shared-model", Some("spacexsi"))
        );
        key(&mut p, &mut v, KeyCode::Right);
        assert!(matches!(
            key(&mut p, &mut v, KeyCode::Enter),
            Outcome::Act(Action::SetHatModel { connection, .. }) if connection == "spacexsi"
        ));
        // Opening on a seat set to the second connection's copy.
        v.hats.insert(
            "build".into(),
            ryter_core::RoleModel {
                connection: Some("spacexsi".into()),
                model: Some("shared-model".into()),
            },
        );
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &models, &[], &[]);
        assert_eq!(
            p.filtered(&v)[p.selected].connection.as_deref(),
            Some("spacexsi")
        );
    }

    /// The model's name and its prices show at every width; the facts line
    /// leads with the connection, so a long id can't push it out of sight.
    #[test]
    fn names_and_prices_show_at_every_width() {
        let mut v = hats_view();
        let models = vec![
            row(
                "deepseek/deepseek-v4.1-flash",
                "openrouter",
                Some((0.02, 0.6)),
            ),
            row(
                "anthropic/claude-3.7-sonnet:thinking",
                "openrouter",
                Some((3.0, 15.0)),
            ),
        ];
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &models, &[], &[]);
        p.selected = p
            .filtered(&v)
            .iter()
            .position(|m| m.id.starts_with("anthropic"))
            .unwrap();
        // The body widths of an 80, 100 and 120 column terminal.
        for width in [70u16, 90, 110] {
            let t: String = p
                .render(&v, width, 16, Theme::truecolor_dark())
                .lines
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            assert!(t.contains("deepseek/deepseek-v4.1-flash "), "{width}: {t}");
            assert!(
                t.contains("$0.02") && t.contains("$0.6") && t.contains("$15"),
                "{width}: {t}"
            );
            assert!(
                t.contains("openrouter · anthropic/claude-3.7-sonnet"),
                "{width}: {t}"
            );
        }
    }

    /// The columns are sized by every model, not by the rows on screen, so
    /// scrolling to a window with a longer name moves nothing to the right
    /// of it.
    #[test]
    fn the_columns_stay_put_while_the_list_scrolls() {
        let mut v = hats_view();
        let mut models: Vec<ModelInfo> = (0..12)
            .map(|i| row(&format!("short/m{i}"), "openrouter", Some((0.1, 0.2))))
            .collect();
        models.push(row(
            "anthropic/claude-3.7-sonnet:thinking-long-name",
            "openrouter",
            Some((3.0, 15.0)),
        ));
        let mut p = Models::new(&mut v, Some("build".into()));
        p.set_models(&v, &models, &[], &[]);
        p.focus = Focus::Models;
        let header_col = |p: &Models| -> (usize, String) {
            let t: String = p
                .render(&v, 110, 8, Theme::truecolor_dark())
                .lines
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            let head = t
                .lines()
                .find(|l| l.contains("in/M"))
                .unwrap_or_else(|| panic!("no header: {t}"))
                .to_string();
            (head.find("in/M").unwrap(), t)
        };
        p.selected = 0;
        let (top, top_screen) = header_col(&p);
        assert!(
            !top_screen.contains("thinking-long-name"),
            "the long name is off the first window: {top_screen}"
        );
        p.selected = p
            .filtered(&v)
            .iter()
            .position(|m| m.id.starts_with("anthropic"))
            .unwrap();
        let (bottom, bottom_screen) = header_col(&p);
        assert!(bottom_screen.contains("thinking-long"), "{bottom_screen}");
        assert_eq!(top, bottom, "in/M moved\n{top_screen}\n{bottom_screen}");
    }

    #[test]
    fn a_varying_price_reads_varies_not_minus_a_million() {
        assert_eq!(price(Some(-1_000_000.0)), "varies");
        assert_eq!(price(Some(0.37)), "$0.37");
        assert_eq!(price(None), "?");
    }

    /// Tab steps the highlighted model through the reasoning choices, and
    /// the list shows each model's choice.
    #[test]
    fn tab_sets_the_highlighted_models_reasoning() {
        let mut v = View::new(
            "openrouter".into(),
            "z-ai/glm-5.3-flashx".into(),
            "/tmp".into(),
        );
        let mut p = Models::new(&mut v, None);
        p.items = vec![ModelInfo {
            id: "z-ai/glm-5.3-flashx".into(),
            context_length: Some(1_000_000),
            input_per_million: Some(0.37),
            output_per_million: Some(1.25),
            cached_per_million: None,
            cache_write_per_million: None,
            connection: Some("openrouter".into()),
            created: None,
            tools: Some(true),
            images: None,
            runtime: None,
            reasoning: None,
        }];
        p.loading = false;
        p.focus = Focus::Models;
        let tab = |p: &mut Models, v: &mut View| {
            p.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), v)
        };
        // The panel names the row's model and connection; the loop works
        // out the next choice from what that model takes there
        // (`ryter_app::effort::cycle`).
        match tab(&mut p, &mut v) {
            Outcome::Act(Action::CycleModelReasoning {
                connection,
                model,
                forward,
            }) => {
                assert_eq!(model, "z-ai/glm-5.3-flashx");
                assert_eq!(connection, "openrouter");
                assert!(forward);
                v.model_reasoning.insert(model, "low".into());
            }
            _ => panic!("tab must cycle the reasoning level"),
        }
        match p.key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT), &mut v) {
            Outcome::Act(Action::CycleModelReasoning { forward, .. }) => assert!(!forward),
            _ => panic!("shift+tab cycles back"),
        }
        let text: String = p
            .render(&v, 100, 12, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(text.contains("reasoning") && text.contains("low"), "{text}");
    }

    /// A failed choose-time check lands in the panel's status so the
    /// refusal is visible before the first message.
    #[test]
    fn a_failed_model_check_shows_in_the_status() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        p.on_notice(
            &Notice::ModelChecked {
                seat: "plan".into(),
                connection: "openrouter".into(),
                model: "refused/model".into(),
                result: Err("out of credits".into()),
            },
            &mut v,
        );
        assert_eq!(p.refusal.as_deref(), Some("refused/model: out of credits"));
        assert!(p.status(&v).contains("credits"), "{}", p.status(&v));
        p.on_notice(
            &Notice::ModelChecked {
                seat: "plan".into(),
                connection: "openrouter".into(),
                model: "ok/model".into(),
                result: Ok(()),
            },
            &mut v,
        );
        assert!(p.refusal.is_none());
    }

    /// A one-connection list (startup's, or `/provider` choosing one) after
    /// the full list replaces that connection's rows and keeps the others',
    /// so the seats never shrink to one connection. A connection that has
    /// lost its key drops out with the next list.
    #[test]
    fn a_one_connection_list_keeps_the_other_connections_rows() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        p.set_models(&v, &catalog(), &[], &[]);
        let ids = |p: &Models, v: &View| -> Vec<(String, String)> {
            p.filtered(v)
                .iter()
                .map(|m| (m.connection.clone().unwrap_or_default(), m.id.clone()))
                .collect()
        };
        assert_eq!(ids(&p, &v).len(), 4);
        // SpaceXSI's own refresh: its row changes, OpenRouter's three stay.
        p.set_models(
            &v,
            &[row("grok-4.8", "spacexsi", Some((2.0, 6.0)))],
            &[],
            &[],
        );
        let got = ids(&p, &v);
        assert_eq!(
            got.iter().filter(|(c, _)| c == "openrouter").count(),
            3,
            "{got:?}"
        );
        assert!(
            got.contains(&("spacexsi".into(), "grok-4.8".into())),
            "{got:?}"
        );
        assert!(
            !got.contains(&("spacexsi".into(), "grok-4.6".into())),
            "{got:?}"
        );
        // OpenRouter's refresh in turn keeps SpaceXSI's new row.
        p.set_models(
            &v,
            &[row("x-ai/grok-4.7", "openrouter", Some((2.0, 6.0)))],
            &[],
            &[],
        );
        let got = ids(&p, &v);
        assert_eq!(
            got,
            vec![
                ("openrouter".to_string(), "x-ai/grok-4.7".to_string()),
                ("spacexsi".to_string(), "grok-4.8".to_string()),
            ]
        );
        // A key removed: the next list drops that connection's rows.
        v.connections.iter_mut().for_each(|c| {
            if c.name == "spacexsi" {
                c.has_key = false;
            }
        });
        p.set_models(
            &v,
            &[row("x-ai/grok-4.7", "openrouter", Some((2.0, 6.0)))],
            &[],
            &[],
        );
        assert_eq!(
            ids(&p, &v),
            vec![("openrouter".to_string(), "x-ai/grok-4.7".to_string())]
        );
        // A hat's seat has the same rows and `default` above them.
        p.choose_seat(&v, 1);
        assert_eq!(p.filtered(&v).len(), 2);
        assert!(p.filtered(&v)[0].id.is_empty());
    }

    /// "Loading" ends when every keyed connection's list has come or
    /// won't, not on the first: startup's one-connection list landing
    /// while the full batch was still out left the other connections on
    /// their built-in rows with the panel saying the list was complete. A
    /// connection whose list didn't come keeps its rows; one whose list
    /// is empty loses them.
    #[test]
    fn loading_ends_when_every_keyed_connection_has_answered() {
        let mut v = hats_view();
        let mut p = Models::new(&mut v, None);
        let rows = |p: &Models, v: &View, c: &str| {
            p.filtered(v)
                .iter()
                .filter(|m| m.connection.as_deref() == Some(c))
                .count()
        };
        assert!(p.loading);
        let builtin = rows(&p, &v, "spacexsi");
        assert!(builtin > 0, "spacexsi's built-in rows");
        // OpenRouter's list first: still loading, SpaceXSI's built-ins stay.
        p.set_models(&v, &catalog()[..3], &["openrouter".into()], &[]);
        assert!(p.loading);
        assert_eq!(rows(&p, &v, "openrouter"), 3);
        assert_eq!(rows(&p, &v, "spacexsi"), builtin);
        assert_eq!(p.status(&v), format!("{} · loading", p.filtered(&v).len()));
        // SpaceXSI's didn't come and it has no cache: nothing more is
        // coming, so loading ends; its built-in rows stay.
        p.set_models(&v, &[], &[], &["spacexsi".into()]);
        assert!(!p.loading);
        assert_eq!(rows(&p, &v, "spacexsi"), builtin);
        assert!(p.status(&v).contains("sort"), "{}", p.status(&v));
        // Its next list is empty: an answer, and its rows go.
        p.set_models(&v, &[], &["spacexsi".into()], &[]);
        assert_eq!(rows(&p, &v, "spacexsi"), 0);
        assert_eq!(rows(&p, &v, "openrouter"), 3);
        assert!(!p.loading);
    }
}
