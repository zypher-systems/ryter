//! `/context` — context inspector (`R-POP-64..66`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::{AgentEvent, format_tokens};

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// Context inspector.
#[derive(Debug, Clone, Default)]
pub struct Context {
    requested: bool,
    /// The row of what the prompt holds that ↑↓ are on.
    at: usize,
}

impl Panel for Context {
    fn kind(&self) -> &'static str {
        "context"
    }

    fn title(&self, _view: &View) -> String {
        "context".into()
    }

    fn status(&self, view: &View) -> String {
        format!("{}%", (view.ctx_frac() * 100.0).round() as u32)
    }

    fn legend(&self, view: &View) -> String {
        if view.ctx_parts.is_empty() {
            "c compact · r refresh · esc".into()
        } else {
            "↑↓ part · enter open · c compact · r refresh · esc".into()
        }
    }

    fn size(&self, view: &View) -> (u16, u16) {
        let assumed = usize::from(view.ctx_window_assumed);
        let parts = if view.ctx_parts.is_empty() {
            0
        } else {
            view.ctx_parts.len() + 3
        };
        (
            if parts == 0 {
                super::MEDIUM
            } else {
                super::WIDE
            },
            (8 + assumed
                + usize::from(view.ctx_ignored.is_some())
                + usize::from(view.spend_view.last_cache_miss.is_some())
                + view.ctx_breakdown.len()
                + parts)
                .min(34) as u16,
        )
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let used = view.ctx_tokens.unwrap_or(0);
        let window = view.ctx_window_or_default();
        let frac = view.ctx_frac();
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(widgets::gauge(
            "used",
            frac,
            &format!(
                "{}%  {} / {} tokens",
                (frac * 100.0).round() as u32,
                format_tokens(used),
                format_tokens(window)
            ),
            w.saturating_sub(40).clamp(12, 24),
            theme.panel_bg,
            theme,
            widgets::gauge_color(frac, theme),
        ));
        if view.ctx_window_assumed {
            lines.push(widgets::colored(
                &wrap::truncate(
                    &format!(
                        "{} is assumed · /models, → on its row, sets it",
                        format_tokens(window)
                    ),
                    w.saturating_sub(2),
                ),
                theme.warn,
                theme,
            ));
        }
        match view.ctx_messages {
            Some(n) => lines.push(widgets::note(&format!("{n} transcript messages"), theme)),
            None if !self.requested => lines.push(widgets::note("asking the agent…", theme)),
            None => lines.push(widgets::note("message count unavailable", theme)),
        }
        // Why the provider's cache last read nothing of the conversation,
        // as `/spend` says it: one line, and only once there was a miss.
        if let Some(miss) = &view.spend_view.last_cache_miss {
            lines.push(widgets::note(
                &wrap::truncate(
                    &ryter_app::spend_view::last_miss_line(miss),
                    w.saturating_sub(2),
                ),
                theme,
            ));
        }
        lines.push(widgets::blank(theme));
        if view.ctx_breakdown.is_empty() {
            lines.push(widgets::note("no breakdown yet · r to refresh", theme));
        } else {
            let total: u64 = view
                .ctx_breakdown
                .iter()
                .map(|(_, n)| *n)
                .sum::<u64>()
                .max(1);
            let rows: Vec<Vec<String>> = view
                .ctx_breakdown
                .iter()
                .map(|(name, n)| {
                    vec![
                        name.clone(),
                        format_tokens(*n),
                        format!("{}%", (*n * 100 / total).min(100)),
                    ]
                })
                .collect();
            lines.extend(widgets::table(
                &["contributor", "tokens", "share"],
                &rows,
                &[widgets::Al::L, widgets::Al::R, widgets::Al::R],
                None,
                w,
                theme,
            ));
        }
        // What the system prompt holds, part by part: Enter opens a part's
        // file (0.67.0).
        let mut selected_line = None;
        if !view.ctx_parts.is_empty() {
            lines.push(widgets::blank(theme));
            lines.push(widgets::note(ryter_app::wording::CONTEXT_PARTS_HEAD, theme));
            let at = self.at.min(view.ctx_parts.len() - 1);
            let rows: Vec<Vec<String>> = view
                .ctx_parts
                .iter()
                .map(|p| {
                    vec![
                        p.name.clone(),
                        ryter_app::wording::context_part_where(p),
                        format_tokens(p.tokens),
                    ]
                })
                .collect();
            // The table's head is a line before its first row.
            selected_line = Some(lines.len() + 1 + at);
            lines.extend(widgets::table(
                &["part", "from", "tokens"],
                &rows,
                &[widgets::Al::L, widgets::Al::L, widgets::Al::R],
                Some(at),
                w,
                theme,
            ));
        }
        // What `.ryterignore` leaves out of the map, grep, glob and
        // list_dir, and that it is no security boundary.
        if let Some(line) = &view.ctx_ignored {
            lines.push(widgets::note(
                &wrap::truncate(line, w.saturating_sub(2)),
                theme,
            ));
        }
        lines.push(widgets::blank(theme));
        let transcript = view
            .ctx_breakdown
            .iter()
            .filter(|(n, _)| n.contains("transcript") || n.contains("tool"))
            .map(|(_, n)| *n)
            .sum::<u64>();
        let reclaim = transcript.saturating_sub(transcript / 4);
        if reclaim > 0 {
            lines.push(widgets::colored(
                &wrap::truncate(
                    &format!(
                        "c compact · would reclaim about {} tokens",
                        format_tokens(reclaim)
                    ),
                    w.saturating_sub(2),
                ),
                if frac >= 0.85 {
                    theme.warn
                } else {
                    theme.accent
                },
                theme,
            ));
        } else {
            lines.push(widgets::note(
                &format!(
                    "c compact · {}",
                    ryter_app::wording::COMPACT_SUMMARY.to_lowercase()
                ),
                theme,
            ));
        }
        // Taller than the panel: the rows around the chosen one.
        let h = usize::from(height).max(1);
        let total = lines.len();
        if total <= h {
            return Body {
                lines,
                scroll: None,
            };
        }
        let first = selected_line.map_or(0, |l| (l + 2).saturating_sub(h).min(total - h));
        Body {
            lines: lines.into_iter().skip(first).take(h).collect(),
            scroll: Some((first, total)),
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let last = view.ctx_parts.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Char('c') => Outcome::CloseAct(Action::Compact),
            KeyCode::Up => {
                self.at = self.at.min(last).saturating_sub(1);
                Outcome::Stay
            }
            KeyCode::Down => {
                self.at = (self.at + 1).min(last);
                Outcome::Stay
            }
            // A part with a file opens it, read only; Esc comes back here.
            KeyCode::Enter if !view.ctx_parts.is_empty() => {
                match view
                    .ctx_parts
                    .get(self.at.min(last))
                    .and_then(super::output::PromptFile::open)
                {
                    Some(p) => Outcome::Push(Box::new(p)),
                    None => Outcome::Stay,
                }
            }
            KeyCode::Char('r') | KeyCode::Enter => {
                self.requested = true;
                Outcome::Act(Action::Context)
            }
            _ => Outcome::Stay,
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, _view: &mut View) {
        if matches!(ev, AgentEvent::Context { .. }) {
            self.requested = true;
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(view: &View) -> String {
        let body = Context::default().render(view, 64, 12, Theme::truecolor_dark());
        body.lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect()
    }

    fn part(
        name: &str,
        path: &str,
        file: Option<&str>,
        note: Option<&str>,
    ) -> ryter_core::event::ContextPart {
        ryter_core::event::ContextPart {
            name: name.into(),
            path: Some(path.into()),
            file: file.map(str::to_string),
            tokens: 1200,
            note: note.map(str::to_string),
        }
    }

    /// Every part is named with where it comes from and its size; Enter on
    /// one with a file opens it read only, and on one without does nothing.
    #[test]
    fn the_prompt_is_listed_part_by_part_and_enter_opens_a_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pkg/a")).unwrap();
        std::fs::write(dir.path().join("RYTER.md"), "never invent APIs\n").unwrap();
        let file = |rel: &str| dir.path().join(rel).to_string_lossy().into_owned();
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.ctx_parts = vec![
            part("prompt", "shipped", None, None),
            part("instructions", "RYTER.md", Some(&file("RYTER.md")), None),
            part(
                "instructions",
                "pkg/a/AGENTS.md",
                Some(&file("pkg/a/AGENTS.md")),
                Some("comes with the first read in pkg/a/"),
            ),
        ];
        let body = Context::default().render(&v, 100, 40, Theme::truecolor_dark());
        let text: Vec<String> = body
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.to_string()).collect())
            .collect();
        let all = text.join("\n");
        assert!(all.contains("what the prompt holds"), "{all}");
        assert!(
            text.iter().any(|l| l.contains("instructions")
                && l.contains("RYTER.md")
                && l.contains("1.2k")),
            "{all}"
        );
        assert!(
            all.contains("pkg/a/AGENTS.md · comes with the first read in pkg/a/"),
            "{all}"
        );
        let mut p = Context::default();
        let key = |c| KeyEvent::new(c, crossterm::event::KeyModifiers::NONE);
        // The shipped prompt has no file.
        assert!(matches!(p.key(key(KeyCode::Enter), &mut v), Outcome::Stay));
        p.key(key(KeyCode::Down), &mut v);
        let Outcome::Push(mut opened) = p.key(key(KeyCode::Enter), &mut v) else {
            panic!("Enter opens RYTER.md");
        };
        assert_eq!(opened.kind(), "prompt_file");
        let shown: String = opened
            .render(&v, 80, 10, Theme::truecolor_dark())
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(shown.contains("never invent APIs"), "{shown}");
        assert!(matches!(
            opened.key(key(KeyCode::Esc), &mut v),
            Outcome::Close
        ));
        // Not there yet: said, not shown.
        p.key(key(KeyCode::Down), &mut v);
        let Outcome::Push(missing) = p.key(key(KeyCode::Enter), &mut v) else {
            panic!("a waiting file opens too");
        };
        let shown: String = missing
            .render(&v, 80, 10, Theme::truecolor_dark())
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(shown.contains("can't show it"), "{shown}");
    }

    /// A gauge against a guess reads as exact unless it says it is one.
    #[test]
    fn an_assumed_window_is_called_assumed() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.ctx_window = Some(200_000);
        assert!(!rendered(&v).contains("assumed"));
        v.ctx_window_assumed = true;
        assert!(rendered(&v).contains("200k is assumed"), "{}", rendered(&v));
    }

    /// The ignore files' count is shown once it has been asked for.
    #[test]
    fn the_ignored_paths_are_counted() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        assert!(!rendered(&v).contains("ignored"));
        v.ctx_ignored = Some("3 paths ignored by .ryterignore · not a security boundary".into());
        assert!(
            rendered(&v).contains("3 paths ignored by .ryterignore · not a security boundary"),
            "{}",
            rendered(&v)
        );
    }
}
