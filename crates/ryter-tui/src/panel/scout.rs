//! The scout's model, chosen from `/settings`: the same list `/models`
//! shows (every keyed connection's models), with the calling mode's model
//! at its top. The scout is a tool, not a mode, so it has no `/models`
//! seat; the choice goes back to the `/settings` form under this panel,
//! which saves it with the rest.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ryter_core::{ModelInfo, format_tokens};

use super::models::Models;
use super::{Body, Notice, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// What the top row says: the scout asks on the calling mode's model.
pub const CALLING_MODE: &str = "the calling mode's model";

/// The scout's model picker.
#[derive(Debug, Clone)]
pub struct ScoutPicker {
    /// The rows, kept as `/models` keeps them.
    list: Models,
    selected: usize,
}

impl ScoutPicker {
    /// Open on the scout's model as `/settings` has it.
    pub fn new(view: &mut View, connection: Option<&str>, model: Option<&str>) -> Self {
        // A mode's seat carries the "follows" row the scout's first row is.
        let list = Models::new(view, Some("plan".into()));
        let mut p = Self { list, selected: 0 };
        if let Some(m) = model {
            let rows = p.rows(view);
            let on = |r: &&ModelInfo| {
                r.id == m
                    && connection
                        .is_none_or(|c| r.connection.as_deref().unwrap_or(&view.connection) == c)
            };
            p.selected = rows.iter().position(on).unwrap_or(0);
        }
        p
    }

    fn rows<'a>(&'a self, view: &View) -> Vec<&'a ModelInfo> {
        self.list.filtered_by(view.composer.text())
    }

    /// A typed id the list doesn't carry, offered under the rows.
    fn typed(&self, view: &View) -> Option<String> {
        let id = ryter_app::typed_model_id(view.composer.text()).ok()?;
        (!self.list.items.iter().any(|m| m.id == id)).then_some(id)
    }

    fn label(view: &View, m: &ModelInfo) -> (String, String) {
        if m.id.is_empty() {
            return (CALLING_MODE.into(), String::new());
        }
        let conn = m
            .connection
            .clone()
            .unwrap_or_else(|| view.connection.clone());
        let ctx = m
            .context_length
            .map(|c| format!("{} ctx", format_tokens(c)))
            .unwrap_or_default();
        (m.id.clone(), format!("{conn}  {ctx}"))
    }
}

impl Panel for ScoutPicker {
    fn kind(&self) -> &'static str {
        "scout"
    }

    fn title(&self, _view: &View) -> String {
        "scout model".into()
    }

    fn status(&self, _view: &View) -> String {
        if self.list.loading {
            "loading…".into()
        } else {
            String::new()
        }
    }

    fn legend(&self, _view: &View) -> String {
        "↑↓ move · type to filter · enter choose · esc back".into()
    }

    fn inline_input(&self) -> bool {
        true
    }

    fn input(&self, _view: &View) -> Option<String> {
        Some("filter".into())
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::MEDIUM, 20)
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height).max(2);
        let rows = self.rows(view);
        let typed = self.typed(view);
        // A filter refused as an id says why, on a line under the rows.
        let refused = typed
            .is_none()
            .then(|| ryter_app::typed_id_refusal(view.composer.text()))
            .flatten();
        let total = rows.len() + usize::from(typed.is_some());
        let list_h = h.saturating_sub(1 + usize::from(refused.is_some())).max(1);
        let sel = self.selected.min(total.saturating_sub(1));
        let first = super::window(sel, total, list_h);
        let mut lines = Vec::new();
        let line = |i: usize, left: String, right: String| -> Line<'static> {
            let on = i == sel;
            let bg = if on {
                theme.selection_bg
            } else {
                theme.panel_bg
            };
            let mark = if on { "›" } else { " " };
            let right_w = wrap::width(&right);
            let left = wrap::truncate(&left, w.saturating_sub(right_w + 5));
            let pad = w.saturating_sub(wrap::width(&left) + right_w + 4);
            Line::from(vec![
                Span::styled(mark, Style::default().fg(theme.accent).bg(bg)),
                Span::styled(format!(" {left}"), Style::default().fg(theme.fg).bg(bg)),
                Span::styled(" ".repeat(pad + 1), Style::default().bg(bg)),
                Span::styled(right, Style::default().fg(theme.dim).bg(bg)),
            ])
        };
        for (i, m) in rows.iter().enumerate().skip(first).take(list_h) {
            let (l, r) = Self::label(view, m);
            lines.push(line(i, l, r));
        }
        if let Some(id) = &typed {
            let i = rows.len();
            if i >= first && i < first + list_h {
                lines.push(line(
                    i,
                    format!("use {id}"),
                    "on the calling mode's connection".into(),
                ));
            }
        }
        if total == 0 {
            lines.push(widgets::note("No model matches.", theme));
        }
        while lines.len() < list_h {
            lines.push(widgets::blank(theme));
        }
        if let Some(why) = &refused {
            lines.push(Line::from(Span::styled(
                wrap::truncate(&format!(" {why}"), w),
                Style::default().fg(theme.warn).bg(theme.panel_bg),
            )));
        }
        lines.push(widgets::note(
            "The scout answers questions with the read tools alone: a cheap model does.",
            theme,
        ));
        Body {
            lines,
            scroll: (total > list_h).then_some((first, total)),
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let rows = self.rows(view).len();
        let typed = self.typed(view);
        let total = rows + usize::from(typed.is_some());
        match key.code {
            KeyCode::Esc => {
                view.composer.clear();
                Outcome::Close
            }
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
            KeyCode::Enter => {
                let sel = self.selected.min(total.saturating_sub(1));
                let picked = if sel == rows {
                    typed.map(|id| (None, Some(id)))
                } else {
                    self.rows(view).get(sel).map(|m| {
                        if m.id.is_empty() {
                            (None, None)
                        } else {
                            (
                                Some(
                                    m.connection
                                        .clone()
                                        .unwrap_or_else(|| view.connection.clone()),
                                ),
                                Some(m.id.clone()),
                            )
                        }
                    })
                };
                let Some((connection, model)) = picked else {
                    return Outcome::Stay;
                };
                view.composer.clear();
                Outcome::CloseAct(Action::ScoutPicked { connection, model })
            }
            _ => {
                let before = view.composer.text().to_string();
                super::edit_field(&mut view.composer, key);
                if view.composer.text() != before {
                    self.selected = 0;
                }
                Outcome::Stay
            }
        }
    }

    fn on_notice(&mut self, n: &Notice, view: &mut View) {
        if let Notice::Models {
            models,
            covered,
            failed,
        } = n
        {
            self.list.set_models(view, models, covered, failed);
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}
