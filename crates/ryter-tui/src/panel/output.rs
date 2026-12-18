//! The pager for a tool step's whole output, saved because it was too long
//! for the model (#220). Read only: it shows the file and changes nothing.
//! Enter on an empty prompt opens the newest; ←→ step to the others.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::{Line, Span};

use super::{Body, Outcome, Panel, widgets};
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// Rows a PgUp/PgDn moves.
const PAGE: usize = 20;

/// The saved outputs of the conversation on screen, one shown.
#[derive(Debug, Clone)]
pub struct SavedOutput {
    /// Every saved output on screen, oldest first: the file and its size.
    items: Vec<(String, u64)>,
    /// The one shown.
    at: usize,
    /// Its lines, cleaned for the screen, or why it couldn't be read.
    text: Result<Vec<String>, String>,
    /// The first line shown.
    scroll: usize,
}

/// The saved outputs of the tool steps on screen, oldest first.
pub fn saved_outputs(view: &View) -> Vec<(String, u64)> {
    view.messages
        .iter()
        .filter_map(|m| m.meta.saved.clone())
        .collect()
}

impl SavedOutput {
    /// Open on the newest saved output; `None` when there is none.
    pub fn newest(view: &View) -> Option<Self> {
        let items = saved_outputs(view);
        let at = items.len().checked_sub(1)?;
        let mut p = Self {
            items,
            at,
            text: Ok(Vec::new()),
            scroll: 0,
        };
        p.load(view);
        Some(p)
    }

    /// Read the one shown, through the same check the window's viewer
    /// makes: only a file in this session's own `out/` folder.
    fn load(&mut self, view: &View) {
        self.scroll = 0;
        let (path, _) = &self.items[self.at];
        self.text = match &view.ryter_home {
            Some(home) => ryter_core::session::read_saved_output(
                home,
                &view.session_id,
                std::path::Path::new(path),
            )
            .map(|t| t.lines().map(for_screen).collect())
            .map_err(|e| e.to_string()),
            None => Err("no Ryter home to read it from".into()),
        };
    }

    fn lines(&self) -> usize {
        self.text.as_ref().map_or(0, Vec::len)
    }
}

/// A line as the terminal can show it: tabs as spaces, and no escape
/// sequences or other control characters, which would move the cursor or
/// recolor the screen.
pub(super) fn for_screen(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI (`ESC [ … final`): skip to its final byte.
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

impl Panel for SavedOutput {
    fn kind(&self) -> &'static str {
        "saved_output"
    }

    fn title(&self, _view: &View) -> String {
        ryter_app::wording::SAVED_OUTPUT_TITLE.into()
    }

    fn status(&self, _view: &View) -> String {
        let (path, bytes) = &self.items[self.at];
        let name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut s = format!("{name} · {} KB", bytes.div_ceil(1024));
        if self.items.len() > 1 {
            s.push_str(&format!(" · {} of {}", self.at + 1, self.items.len()));
        }
        s
    }

    fn legend(&self, _view: &View) -> String {
        if self.items.len() > 1 {
            "↑↓ scroll · pgup pgdn page · ←→ older newer · esc close".into()
        } else {
            "↑↓ scroll · pgup pgdn page · esc close".into()
        }
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::WIDE, 30)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        pager_body(&self.text, self.scroll, width, height, theme)
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            KeyCode::Left if self.at > 0 => {
                self.at -= 1;
                self.load(view);
            }
            KeyCode::Right if self.at + 1 < self.items.len() => {
                self.at += 1;
                self.load(view);
            }
            code => {
                let lines = self.lines();
                scroll_key(&mut self.scroll, lines, code);
            }
        }
        Outcome::Stay
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

/// A read-only pager's rows: `text` from line `scroll`, wrapped to
/// `width`, as many as fit in `height`; or why it can't be shown.
pub(super) fn pager_body(
    text: &Result<Vec<String>, String>,
    scroll: usize,
    width: u16,
    height: u16,
    theme: Theme,
) -> Body {
    let w = usize::from(width).saturating_sub(2).max(8);
    let h = usize::from(height).max(1);
    let lines = match text {
        Ok(lines) => lines,
        Err(why) => {
            return Body {
                lines: wrap::wrap_plain(&format!("can't show it: {why}"), w)
                    .iter()
                    .map(|l| widgets::note(l, theme))
                    .collect(),
                scroll: None,
            };
        }
    };
    if lines.is_empty() {
        return Body {
            lines: vec![widgets::note("(empty)", theme)],
            scroll: None,
        };
    }
    let total = lines.len();
    let first = scroll.min(total.saturating_sub(1));
    let mut out: Vec<Line<'static>> = Vec::new();
    'fill: for line in &lines[first..] {
        let rows = wrap::wrap_plain(line, w);
        for row in if rows.is_empty() {
            vec![String::new()]
        } else {
            rows
        } {
            if out.len() >= h {
                break 'fill;
            }
            out.push(Line::from(Span::styled(format!(" {row}"), theme.panel())));
        }
    }
    Body {
        lines: out,
        scroll: (total > 1).then_some((first, total)),
    }
}

/// A pager's scrolling keys, over `lines` lines.
pub(super) fn scroll_key(scroll: &mut usize, lines: usize, code: KeyCode) {
    let last = lines.saturating_sub(1);
    match code {
        KeyCode::Up => *scroll = scroll.saturating_sub(1),
        KeyCode::Down => *scroll = (*scroll + 1).min(last),
        KeyCode::PageUp => *scroll = scroll.saturating_sub(PAGE),
        KeyCode::PageDown => *scroll = (*scroll + PAGE).min(last),
        KeyCode::Home => *scroll = 0,
        KeyCode::End => *scroll = last.saturating_sub(PAGE),
        _ => {}
    }
}

/// A file the system prompt holds, opened from `/context`: read only, as
/// the window's viewer shows it.
#[derive(Debug, Clone)]
pub struct PromptFile {
    /// The file as the user knows it.
    path: String,
    /// Its lines, cleaned for the screen, or why it couldn't be read.
    text: Result<Vec<String>, String>,
    /// The first line shown.
    scroll: usize,
}

impl PromptFile {
    /// Open the file of a `/context` row; `None` for a row with no file.
    pub fn open(part: &ryter_core::event::ContextPart) -> Option<Self> {
        part.file.as_ref()?;
        let text = ryter_core::instructions::read_for_view(part)
            .map(|t| t.lines().map(for_screen).collect())
            .map_err(|e| e.to_string());
        Some(Self {
            path: part
                .path
                .clone()
                .or_else(|| part.file.clone())
                .unwrap_or_default(),
            text,
            scroll: 0,
        })
    }
}

impl Panel for PromptFile {
    fn kind(&self) -> &'static str {
        "prompt_file"
    }

    fn title(&self, _view: &View) -> String {
        ryter_app::wording::PROMPT_FILE_TITLE.into()
    }

    fn status(&self, _view: &View) -> String {
        self.path.clone()
    }

    fn legend(&self, _view: &View) -> String {
        "↑↓ scroll · pgup pgdn page · esc back".into()
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::WIDE, 30)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        pager_body(&self.text, self.scroll, width, height, theme)
    }

    fn key(&mut self, key: KeyEvent, _view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            code => scroll_key(
                &mut self.scroll,
                self.text.as_ref().map_or(0, Vec::len),
                code,
            ),
        }
        Outcome::Stay
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_controls_never_reach_the_terminal() {
        assert_eq!(for_screen("\u{1b}[31mred\u{1b}[0m\tx\r"), "red    x");
    }
}
