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

    fn legend(&self, _view: &View) -> String {
        "c compact · r refresh · esc".into()
    }

    fn size(&self, view: &View) -> (u16, u16) {
        let assumed = usize::from(view.ctx_window_assumed);
        (
            super::MEDIUM,
            (8 + assumed + usize::from(view.ctx_ignored.is_some()) + view.ctx_breakdown.len())
                .min(24) as u16,
        )
    }

    fn render(&self, view: &View, width: u16, _height: u16, theme: Theme) -> Body {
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
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, _view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Char('c') => Outcome::CloseAct(Action::Compact),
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
