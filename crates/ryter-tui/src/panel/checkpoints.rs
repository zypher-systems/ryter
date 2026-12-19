//! `/checkpoints` (0.73.0): the session's checkpoints, newest first, with
//! the turn each was taken in, what that turn asked, when, and how many
//! files it changed. Enter shows `/changes` since the one picked; `t` in
//! `/changes` opens this list to pick that base.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::AgentEvent;
use ryter_core::rewind::CheckpointInfo;

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// The checkpoint list.
#[derive(Debug, Clone)]
pub struct Checkpoints {
    /// `None` until the worker answers.
    items: Option<Vec<CheckpointInfo>>,
    selected: usize,
}

/// How `/changes` names the scope since a checkpoint: by its turn, or by
/// its commit when it was taken before turns were numbered.
pub fn since_label(sha: &str, turn: Option<u64>) -> String {
    match turn {
        Some(n) => format!("since turn {n}"),
        None => format!("since {}", sha.chars().take(7).collect::<String>()),
    }
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Checkpoints {
    /// Open, waiting for the list (the caller asks the worker for it).
    pub fn new() -> Self {
        Self {
            items: None,
            selected: 0,
        }
    }

    fn list(&self) -> &[CheckpointInfo] {
        self.items.as_deref().unwrap_or(&[])
    }

    fn cells(c: &CheckpointInfo, now: u64, w: usize) -> Vec<String> {
        let prompt = c.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
        let prompt = if prompt.is_empty() {
            "(taken before turns were numbered)".to_string()
        } else {
            prompt
        };
        let at = c.at.as_deref().and_then(|t| t.parse::<u64>().ok());
        vec![
            c.turn
                .map(|n| format!("#{n}"))
                .unwrap_or_else(|| "—".into()),
            wrap::truncate(&prompt, w.saturating_sub(40).max(12)),
            super::sessions::relative(now, at),
            c.files.len().to_string(),
            c.sha.chars().take(7).collect(),
        ]
    }
}

impl Default for Checkpoints {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel for Checkpoints {
    fn kind(&self) -> &'static str {
        "checkpoints"
    }

    fn title(&self, _view: &View) -> String {
        "checkpoints".into()
    }

    fn status(&self, _view: &View) -> String {
        self.items
            .as_ref()
            .map(|l| l.len().to_string())
            .unwrap_or_default()
    }

    fn legend(&self, _view: &View) -> String {
        "↑↓ checkpoint · ⏎ changes since it · esc".into()
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::WIDE, (self.list().len() + 3).clamp(5, 20) as u16)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height).max(1);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let Some(list) = &self.items else {
            lines.push(widgets::note("reading the session's checkpoints…", theme));
            return Body {
                lines,
                scroll: None,
            };
        };
        if list.is_empty() {
            lines.push(widgets::note(
                &wrap::truncate(
                    "no checkpoints in this session yet: a build turn takes one before it changes files",
                    w.saturating_sub(2),
                ),
                theme,
            ));
            return Body {
                lines,
                scroll: None,
            };
        }
        let n = list.len();
        let sel = self.selected.min(n - 1);
        let rows_h = h.saturating_sub(1).max(1);
        let first = super::window(sel, n, rows_h);
        let now = wall_ms();
        let measure: Vec<Vec<String>> = list.iter().map(|c| Self::cells(c, now, w)).collect();
        let rows: Vec<Vec<String>> = measure.iter().skip(first).take(rows_h).cloned().collect();
        lines.extend(widgets::table_sized(
            &["turn", "prompt", "taken", "files", "commit"],
            &measure,
            &rows,
            &[
                widgets::Al::R,
                widgets::Al::L,
                widgets::Al::R,
                widgets::Al::R,
                widgets::Al::L,
            ],
            Some(sel.saturating_sub(first)),
            w,
            theme,
        ));
        Body {
            lines,
            scroll: (n > rows_h).then_some((first, n)),
        }
    }

    fn key(&mut self, key: KeyEvent, _view: &mut View) -> Outcome {
        let n = self.list().len();
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(n.saturating_sub(1));
                Outcome::Stay
            }
            KeyCode::Enter => match self.list().get(self.selected) {
                Some(c) => Outcome::CloseAct(Action::ChangesSince {
                    sha: c.sha.clone(),
                    turn: c.turn,
                }),
                None => Outcome::Stay,
            },
            _ => Outcome::Stay,
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, _view: &mut View) {
        if let AgentEvent::Checkpoints { items } = ev {
            self.items = Some(items.clone());
            self.selected = 0;
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_is_named_by_its_turn_or_its_commit() {
        assert_eq!(since_label("abcdef0123", Some(3)), "since turn 3");
        assert_eq!(since_label("abcdef0123", None), "since abcdef0");
    }
}
