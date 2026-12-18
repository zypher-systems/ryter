//! `/doctor` → `b`: save a bug report, as the window's Settings > Doctor
//! does. The transcript goes in only when its box is ticked; nothing is
//! sent anywhere.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_app::diag;

use super::{Body, Notice, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// The rows: the transcript's box, the folder, save.
const ROWS: usize = 3;

/// The bug report form.
#[derive(Debug, Clone)]
pub struct BugReport {
    selected: usize,
    transcript: bool,
    /// The folder typed; empty is the default.
    folder: String,
    /// The default folder, as shown.
    default_folder: String,
    /// Typing the folder.
    editing: bool,
    /// What the last save said.
    result: Option<Result<String, String>>,
}

impl BugReport {
    /// A form over `default_folder` (`~/.ryter/bug-reports`, as shown).
    pub fn new(default_folder: String) -> Self {
        Self {
            selected: 0,
            transcript: false,
            folder: String::new(),
            default_folder,
            editing: false,
            result: None,
        }
    }

    fn save(&self) -> Action {
        Action::SaveBugReport {
            transcript: self.transcript,
            folder: self.folder.clone(),
        }
    }
}

impl Panel for BugReport {
    fn kind(&self) -> &'static str {
        "bug report"
    }

    fn title(&self, _view: &View) -> String {
        diag::SAVE_LABEL.to_lowercase()
    }

    fn status(&self, _view: &View) -> String {
        "nothing is sent".into()
    }

    fn legend(&self, _view: &View) -> String {
        if self.editing {
            "type · enter keep (empty: the default) · esc back".into()
        } else {
            "↑↓ move · space tick · enter change · s save · esc back".into()
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        self.editing.then(|| "folder".into())
    }

    fn prefill(&self, _view: &View) -> Option<String> {
        self.editing.then(|| self.folder.clone())
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::MEDIUM, 14)
    }

    fn render(&self, _view: &View, width: u16, _height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let folder = if self.folder.trim().is_empty() {
            self.default_folder.clone()
        } else {
            self.folder.trim().to_string()
        };
        let mut lines: Vec<Line<'static>> = vec![
            widgets::list_row(
                if self.transcript { "[x]" } else { "[ ]" },
                diag::TRANSCRIPT_LABEL,
                "",
                "",
                self.selected == 0,
                w,
                theme,
                None,
            ),
            widgets::list_row(
                "·",
                "folder",
                &folder,
                if self.folder.trim().is_empty() {
                    "default"
                } else {
                    "yours"
                },
                self.selected == 1,
                w,
                theme,
                None,
            ),
            widgets::list_row(
                "↓",
                diag::SAVE_LABEL,
                "",
                "",
                self.selected == 2,
                w,
                theme,
                Some(theme.accent),
            ),
            widgets::blank(theme),
        ];
        let room = w.saturating_sub(2);
        for row in wrap::wrap_plain(diag::ABOUT, room) {
            lines.push(widgets::note(&row, theme));
        }
        if self.selected == 0 {
            for row in wrap::wrap_plain(diag::TRANSCRIPT_NOTE, room) {
                lines.push(widgets::note(&row, theme));
            }
        }
        match &self.result {
            Some(Ok(line)) => {
                for row in wrap::wrap_plain(&format!("✓ {line}"), room) {
                    lines.push(widgets::colored(&row, theme.success, theme));
                }
            }
            Some(Err(why)) => {
                for row in wrap::wrap_plain(&format!("✕ {why}"), room) {
                    lines.push(widgets::colored(&row, theme.error, theme));
                }
            }
            None => {}
        }
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if self.editing {
            return match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    self.folder = view.composer.text().trim().to_string();
                    self.editing = false;
                    view.composer.clear();
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    Outcome::Stay
                }
            };
        }
        match key.code {
            KeyCode::Esc | KeyCode::Left => Outcome::Close,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = super::step(self.selected, -1, ROWS);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                self.selected = super::step(self.selected, 1, ROWS);
                Outcome::Stay
            }
            KeyCode::Char('t') => {
                self.transcript = !self.transcript;
                Outcome::Stay
            }
            KeyCode::Char(' ') if self.selected == 0 => {
                self.transcript = !self.transcript;
                Outcome::Stay
            }
            KeyCode::Enter => match self.selected {
                0 => {
                    self.transcript = !self.transcript;
                    Outcome::Stay
                }
                1 => {
                    self.editing = true;
                    Outcome::Stay
                }
                _ => {
                    self.result = None;
                    Outcome::Act(self.save())
                }
            },
            KeyCode::Char('s') => {
                self.result = None;
                Outcome::Act(self.save())
            }
            _ => Outcome::Stay,
        }
    }

    fn on_notice(&mut self, n: &Notice, _view: &mut View) {
        if let Notice::BugReport(r) = n {
            self.result = Some(r.clone());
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

    fn press(v: &mut View, code: KeyCode) -> Action {
        let a = crate::panel::handle_key(v, KeyEvent::new(code, KeyModifiers::NONE));
        crate::panel::sync_composer(v);
        a
    }

    fn shown(v: &View) -> String {
        let p = v.panels.top().expect("open");
        p.render(v, 78, 11, Theme::truecolor_dark())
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

    #[test]
    fn the_transcript_is_left_out_until_ticked_and_a_folder_can_be_typed() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.panels
            .push(Box::new(BugReport::new("~/.ryter/bug-reports".into())));
        let text = shown(&v);
        assert!(
            text.contains("[ ] Include this session's transcript"),
            "{text}"
        );
        assert!(text.contains("~/.ryter/bug-reports"));
        assert!(text.contains("Nothing is sent"));
        // Saved as it stands: no transcript, the default folder.
        match press(&mut v, KeyCode::Char('s')) {
            Action::SaveBugReport { transcript, folder } => {
                assert!(!transcript);
                assert!(folder.is_empty());
            }
            other => panic!("{other:?}"),
        }
        // Tick the box, type a folder, save from its row.
        press(&mut v, KeyCode::Char(' '));
        assert!(shown(&v).contains("[x] Include"));
        press(&mut v, KeyCode::Down);
        press(&mut v, KeyCode::Enter);
        assert_eq!(v.panels.wants_input(&v).as_deref(), Some("folder"));
        v.composer.set_text("/tmp/reports");
        press(&mut v, KeyCode::Enter);
        assert!(v.panels.wants_input(&v).is_none());
        assert!(shown(&v).contains("/tmp/reports"));
        press(&mut v, KeyCode::Down);
        match press(&mut v, KeyCode::Enter) {
            Action::SaveBugReport { transcript, folder } => {
                assert!(transcript);
                assert_eq!(folder, "/tmp/reports");
            }
            other => panic!("{other:?}"),
        }
        crate::panel::on_notice(
            &mut v,
            &Notice::BugReport(Ok("Bug report saved to /x".into())),
        );
        assert!(shown(&v).contains("✓ Bug report saved to /x"));
    }
}
