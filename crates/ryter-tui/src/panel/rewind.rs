//! The rewind picker (0.73.0): Esc Esc on an empty prompt, or `/rewind`.
//! The user's turns, newest first; the ones folded into a compaction are
//! greyed and can't be picked. A turn picked, the three-way choice
//! (conversation and files, conversation only, files only) with the
//! prompt cache's warning. Refused over the user's own edits, the same
//! rewind can be forced from here.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_app::wording;
use ryter_core::AgentEvent;
use ryter_core::rewind::{RewindScope, TurnInfo};

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    /// Waiting for the worker's list of turns.
    Loading,
    /// Picking the turn.
    Pick,
    /// Picking what to take back.
    Choose {
        /// The turn picked.
        turn: u64,
        /// Index into [`wording::REWIND_CHOICES`].
        choice: usize,
    },
    /// Sent; waiting for the worker's word.
    Waiting,
    /// Refused over the user's edits: force it, or keep them.
    Force {
        turn: u64,
        scope: RewindScope,
        message: String,
    },
}

/// The rewind picker.
#[derive(Debug, Clone)]
pub struct Rewind {
    /// Newest first.
    items: Vec<TurnInfo>,
    selected: usize,
    stage: Stage,
    note: Option<String>,
}

/// The scope of choice `i` in [`wording::REWIND_CHOICES`].
pub fn choice_scope(i: usize) -> RewindScope {
    wording::REWIND_CHOICES
        .get(i)
        .and_then(|(word, _)| word.parse().ok())
        .unwrap_or(RewindScope::Both)
}

/// A turn's text on one row.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Rewind {
    /// Open, waiting for the turns (the caller asks the worker for them).
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            stage: Stage::Loading,
            note: None,
        }
    }

    /// The worker's list arrived (oldest first, as it sends it).
    pub fn fill(&mut self, items: &[TurnInfo]) {
        self.items = items.iter().rev().cloned().collect();
        self.selected = self.items.iter().position(|t| t.rewindable).unwrap_or(0);
        if self.stage == Stage::Loading {
            self.stage = Stage::Pick;
        }
    }

    /// Move to the next turn that can be picked, `delta` away; compacted
    /// ones are passed over.
    fn step(&mut self, delta: isize) {
        let n = self.items.len() as isize;
        let mut i = self.selected as isize;
        loop {
            i += delta;
            if i < 0 || i >= n {
                return;
            }
            if self.items[i as usize].rewindable {
                self.selected = i as usize;
                return;
            }
        }
    }

    fn picked(&self) -> Option<&TurnInfo> {
        self.items.get(self.selected).filter(|t| t.rewindable)
    }

    fn turn_text(&self, turn: u64) -> String {
        self.items
            .iter()
            .find(|t| t.number == turn)
            .map(|t| one_line(&t.text))
            .unwrap_or_default()
    }

    fn turn_row(&self, i: usize, t: &TurnInfo, w: usize, theme: Theme) -> Line<'static> {
        let text = one_line(&t.text);
        if !t.rewindable {
            let tail = format!("  {}", wording::REWIND_COMPACTED);
            let room = w.saturating_sub(8 + wrap::width(&tail));
            return widgets::note(
                &format!(
                    "#{:<3} {}{tail}",
                    t.number,
                    wrap::truncate(&text, room.max(4))
                ),
                theme,
            );
        }
        let status = if t.checkpoint.is_some() {
            "files changed since"
        } else {
            ""
        };
        widgets::list_row(
            &format!("#{:<3}", t.number),
            &text,
            "",
            status,
            i == self.selected,
            w,
            theme,
            None,
        )
    }
}

impl Default for Rewind {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel for Rewind {
    fn kind(&self) -> &'static str {
        "rewind"
    }

    fn title(&self, _view: &View) -> String {
        "rewind".into()
    }

    fn status(&self, _view: &View) -> String {
        let n = self.items.iter().filter(|t| t.rewindable).count();
        match self.stage {
            Stage::Loading => String::new(),
            _ => format!("{n} turn{}", if n == 1 { "" } else { "s" }),
        }
    }

    fn legend(&self, _view: &View) -> String {
        match self.stage {
            Stage::Loading | Stage::Waiting => "esc".into(),
            Stage::Pick => "↑↓ turn · ⏎ choose · esc".into(),
            Stage::Choose { .. } => "↑↓ or 1 2 3 · ⏎ rewind · esc back".into(),
            Stage::Force { .. } => "⏎ rewind anyway · n keep · esc".into(),
        }
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        let rows = match self.stage {
            Stage::Choose { .. } | Stage::Force { .. } => 9,
            _ => self.items.len() + 3,
        };
        (super::WIDE, rows.clamp(6, 20) as u16)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let h = usize::from(height).max(1);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut scroll = None;
        match &self.stage {
            Stage::Loading => lines.push(widgets::note("reading the session's turns…", theme)),
            Stage::Waiting => lines.push(widgets::note("rewinding…", theme)),
            Stage::Pick if self.items.is_empty() => {
                lines.push(widgets::note("no turn in this session yet", theme));
            }
            Stage::Pick => {
                lines.push(widgets::note(
                    &wrap::truncate(
                        "rewind to before a turn of yours: its text comes back in the prompt",
                        w.saturating_sub(2),
                    ),
                    theme,
                ));
                let rows_h = h
                    .saturating_sub(1 + usize::from(self.note.is_some()))
                    .max(1);
                let n = self.items.len();
                let first = super::window(self.selected, n, rows_h);
                for (i, t) in self.items.iter().enumerate().skip(first).take(rows_h) {
                    lines.push(self.turn_row(i, t, w, theme));
                }
                if n > rows_h {
                    scroll = Some((first, n));
                }
            }
            Stage::Choose { turn, choice } => {
                lines.push(widgets::text(
                    &wrap::truncate(
                        &format!("rewind to before turn {turn}: “{}”", self.turn_text(*turn)),
                        w.saturating_sub(2),
                    ),
                    theme,
                ));
                lines.push(widgets::blank(theme));
                for (i, (_, label)) in wording::REWIND_CHOICES.iter().enumerate() {
                    lines.push(widgets::list_row(
                        &(i + 1).to_string(),
                        label,
                        "",
                        "",
                        i == *choice,
                        w,
                        theme,
                        None,
                    ));
                }
                lines.push(widgets::blank(theme));
                for l in wrap::wrap_plain(wording::REWIND_CACHE, w.saturating_sub(2)) {
                    lines.push(widgets::colored(&l, theme.warn, theme));
                }
            }
            Stage::Force { message, .. } => {
                for l in wrap::wrap_plain(message, w.saturating_sub(2)) {
                    lines.push(widgets::colored(&l, theme.warn, theme));
                }
                lines.push(widgets::blank(theme));
                lines.push(widgets::text(
                    "rewind anyway? /redo then brings your version back",
                    theme,
                ));
            }
        }
        if let Some(n) = &self.note {
            lines.truncate(h.saturating_sub(1));
            lines.push(widgets::colored(n, theme.warn, theme));
        }
        lines.truncate(h);
        Body { lines, scroll }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        self.note = None;
        match self.stage.clone() {
            Stage::Loading | Stage::Waiting => match key.code {
                KeyCode::Esc => Outcome::Close,
                _ => Outcome::Stay,
            },
            Stage::Pick => match key.code {
                KeyCode::Esc => Outcome::Close,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.step(-1);
                    Outcome::Stay
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.step(1);
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    if let Some(t) = self.picked() {
                        self.stage = Stage::Choose {
                            turn: t.number,
                            choice: 0,
                        };
                    }
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            },
            Stage::Choose { turn, choice } => {
                let n = wording::REWIND_CHOICES.len();
                let pick = |c: usize, me: &mut Self| -> Outcome {
                    if view.busy {
                        me.note = Some("wait for the turn to finish before rewinding".into());
                        me.stage = Stage::Choose { turn, choice: c };
                        return Outcome::Stay;
                    }
                    me.stage = Stage::Waiting;
                    Outcome::Act(Action::Rewind {
                        turn,
                        scope: choice_scope(c),
                        force: false,
                    })
                };
                match key.code {
                    KeyCode::Esc => {
                        self.stage = Stage::Pick;
                        Outcome::Stay
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.stage = Stage::Choose {
                            turn,
                            choice: choice.saturating_sub(1),
                        };
                        Outcome::Stay
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.stage = Stage::Choose {
                            turn,
                            choice: (choice + 1).min(n - 1),
                        };
                        Outcome::Stay
                    }
                    KeyCode::Char(c @ '1'..='3') => pick(c as usize - '1' as usize, self),
                    KeyCode::Enter => pick(choice, self),
                    _ => Outcome::Stay,
                }
            }
            Stage::Force { turn, scope, .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                    self.stage = Stage::Waiting;
                    Outcome::Act(Action::Rewind {
                        turn,
                        scope,
                        force: true,
                    })
                }
                KeyCode::Esc | KeyCode::Char('n' | 'N') => Outcome::Close,
                _ => Outcome::Stay,
            },
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, _view: &mut View) {
        match ev {
            AgentEvent::Turns { items } => self.fill(items),
            AgentEvent::Rewound {
                turn,
                scope,
                message,
                done: false,
                clash,
                ..
            } if !clash.is_empty() => {
                self.stage = Stage::Force {
                    turn: *turn,
                    scope: *scope,
                    message: message.clone(),
                };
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

    fn turn(n: u64, rewindable: bool) -> TurnInfo {
        TurnInfo {
            number: n,
            message: rewindable.then_some(n as usize * 2),
            text: format!("ask {n}"),
            rewindable,
            checkpoint: None,
        }
    }

    #[test]
    fn the_choices_are_the_shared_words() {
        assert_eq!(choice_scope(0), RewindScope::Both);
        assert_eq!(choice_scope(1), RewindScope::Conversation);
        assert_eq!(choice_scope(2), RewindScope::Files);
    }

    /// Newest first; compacted turns are passed over by the arrows and
    /// can't be picked.
    #[test]
    fn compacted_turns_are_shown_but_not_picked() {
        let mut p = Rewind::new();
        p.fill(&[turn(1, false), turn(2, false), turn(3, true), turn(4, true)]);
        assert_eq!(p.items[0].number, 4);
        assert_eq!(p.picked().map(|t| t.number), Some(4));
        p.step(1);
        assert_eq!(p.picked().map(|t| t.number), Some(3));
        p.step(1);
        assert_eq!(p.picked().map(|t| t.number), Some(3), "turn 2 is compacted");
        let mut all_compacted = Rewind::new();
        all_compacted.fill(&[turn(1, false)]);
        assert!(all_compacted.picked().is_none());
    }
}
