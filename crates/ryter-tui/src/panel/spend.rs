//! `/spend` — spend detail (`R-POP-43..46`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::{format_tokens, format_usd};

use crate::chat::turn_usd;

use super::{Body, Notice, Outcome, Panel, widgets};
use crate::action::Action;
use crate::theme::Theme;
use crate::view::{SpendRow, View};

/// Spend panel.
#[derive(Debug, Clone, Default)]
pub struct Spend {
    exported: Option<String>,
    scroll: usize,
    /// `p`: this project across sessions, instead of this session.
    project: bool,
}

/// `$14.20`, or `$14.20+` when some calls had no known price (never a
/// silent undercount).
pub fn project_label(p: &ryter_core::project::ProjectSpend) -> String {
    if p.calls > 0 && p.calls == p.unpriced_calls {
        "$?.??".into()
    } else if p.unpriced_calls > 0 {
        format!("{}+", crate::chat::turn_usd(p.total_usd))
    } else {
        // As the sidebar says it: three places under a dime, never a
        // fake `$0.00` for a project that has cost something.
        crate::chat::turn_usd(p.total_usd)
    }
}

/// `[name, usd]` rows, largest first, at most `n`.
fn usd_rows(map: &std::collections::BTreeMap<String, f64>, n: usize) -> Vec<Vec<String>> {
    let mut v: Vec<(&String, &f64)> = map.iter().filter(|(_, u)| **u > 0.0).collect();
    v.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.into_iter()
        .take(n)
        .map(|(k, u)| vec![crate::view::role_label(k).to_string(), turn_usd(*u)])
        .collect()
}

/// The project view: this repository's cost across every session.
fn project_lines(view: &View, w: usize, theme: Theme) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let Some(p) = &view.project_spend else {
        lines.push(widgets::note("no project spend recorded yet", theme));
        return lines;
    };
    let two = [widgets::Al::L, widgets::Al::R];
    lines.push(widgets::text(
        &format!(
            "project  {}   across {} session(s) · {}",
            project_label(p),
            p.sessions,
            p.root.display()
        ),
        theme,
    ));
    // Crew mode is gone; what it spent here before is still in the
    // project's total, and is said when there is any.
    let crew = p.crew_usd();
    lines.push(widgets::note(
        &if crew > 0.005 {
            format!(
                "this month {} · modes {} · crew mode (removed) {}",
                turn_usd(p.this_month()),
                turn_usd(p.solo_usd()),
                turn_usd(crew)
            )
        } else {
            format!("this month {}", turn_usd(p.this_month()))
        },
        theme,
    ));
    if p.unpriced_calls > 0 {
        lines.push(widgets::colored(
            &format!(
                "unpriced: {} of {} calls had no known rate and are left out of the total",
                p.unpriced_calls, p.calls
            ),
            theme.warn,
            theme,
        ));
    }
    for (title, map, n) in [
        ("by mode", &p.by_role, 8),
        ("by model", &p.by_model, 8),
        ("by month", &p.by_month, 12),
    ] {
        lines.push(widgets::blank(theme));
        lines.push(widgets::note(title, theme));
        let mut rows = usd_rows(map, n);
        if title == "by month" {
            rows.sort_by(|a, b| b[0].cmp(&a[0]));
        }
        if rows.is_empty() {
            lines.push(widgets::note("  nothing yet", theme));
        } else {
            lines.extend(widgets::table(&["", "usd"], &rows, &two, None, w, theme));
        }
    }
    lines
}

fn rows(map: &std::collections::BTreeMap<String, SpendRow>, wide: bool) -> Vec<Vec<String>> {
    let mut v: Vec<(&String, &SpendRow)> = map.iter().collect();
    v.sort_by(|a, b| {
        b.1.usd
            .partial_cmp(&a.1.usd)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    v.into_iter()
        .map(|(name, r)| {
            vec![
                name.clone(),
                r.calls.to_string(),
                format_tokens(r.input),
                format_tokens(r.output),
                format_tokens(r.cached),
                if r.unpriced && r.usd == 0.0 {
                    "$?.??".into()
                } else if r.unpriced {
                    format!("{}+", turn_usd(r.usd))
                } else {
                    // Three places under a dime, as the rail and the
                    // sidebar say it: a row is never a fake `$0.00`.
                    turn_usd(r.usd)
                },
            ]
        })
        .map(|mut row| {
            if wide {
                row.insert(5, format_tokens(map[&row[0]].written));
            }
            row
        })
        .collect()
}

const HEADERS: [&str; 7] = ["", "calls", "input", "output", "cached", "written", "usd"];

/// Whether the panel holds the written column too; narrower, the table
/// keeps the columns it always had.
fn wide(w: usize) -> bool {
    w >= 56
}

fn headers(wide: bool) -> Vec<&'static str> {
    HEADERS
        .iter()
        .copied()
        .filter(|h| wide || *h != "written")
        .collect()
}

fn aligns(wide: bool) -> Vec<widgets::Al> {
    std::iter::once(widgets::Al::L)
        .chain(std::iter::repeat_n(widgets::Al::R, headers(wide).len() - 1))
        .collect()
}

/// CSV body for the export (`R-POP-46`).
pub fn csv(view: &View) -> String {
    let mut s = String::from(
        "group,name,calls,input_tokens,output_tokens,cached_tokens,cache_write_tokens,usd,unpriced\n",
    );
    for (group, map) in [
        ("role", &view.spend_rows_role),
        ("connection", &view.spend_rows_conn),
    ] {
        for (name, r) in map {
            s.push_str(&format!(
                "{group},{name},{},{},{},{},{},{:.6},{}\n",
                r.calls, r.input, r.output, r.cached, r.written, r.usd, r.unpriced
            ));
        }
    }
    s
}

impl Panel for Spend {
    fn kind(&self) -> &'static str {
        "spend"
    }

    fn title(&self, _view: &View) -> String {
        if self.project {
            "spend · project".into()
        } else {
            "spend · session".into()
        }
    }

    fn status(&self, view: &View) -> String {
        match (&view.project_spend, self.project) {
            (Some(p), true) => project_label(p),
            _ => view.spend_label(),
        }
    }

    fn legend(&self, _view: &View) -> String {
        let other = if self.project { "session" } else { "project" };
        match &self.exported {
            Some(p) => format!("wrote {p} · esc"),
            None => format!("p {other} · e export csv · ↑↓ scroll · esc"),
        }
    }

    fn size(&self, view: &View) -> (u16, u16) {
        let n = view.spend_rows_role.len() + view.spend_rows_conn.len();
        (super::MEDIUM, (n + 12).min(28) as u16)
    }

    fn render(&self, view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        if self.project {
            let h = usize::from(height).max(1);
            let lines = project_lines(view, w, theme);
            let total = lines.len();
            let first = self.scroll.min(total.saturating_sub(h));
            return Body {
                lines: lines.into_iter().skip(first).take(h).collect(),
                scroll: (total > h).then_some((first, total)),
            };
        }
        let h = usize::from(height).max(1);
        let mut lines: Vec<Line<'static>> = Vec::new();
        // Total with budget gauge (R-POP-43).
        lines.push(Line::from(vec![
            ratatui::text::Span::styled(" total  ", theme.panel_muted()),
            ratatui::text::Span::styled(
                view.spend_label(),
                theme.panel().add_modifier(ratatui::style::Modifier::BOLD),
            ),
        ]));
        let mark = view.budget_mark();
        if mark > 0.0 {
            // Same rule as the sidebar card: when calls were made and none
            // had a price there is no honest percentage, and `$0.00` would
            // claim one (`RYTER.md`). Before any call, nothing is spent.
            let (frac, color, label) = match view.spent() {
                Some(spent) => {
                    let frac = spent / mark;
                    let color = if spent >= mark {
                        theme.error
                    } else if spent >= view.warn_usd {
                        theme.warn
                    } else {
                        theme.success
                    };
                    (
                        frac,
                        color,
                        format!(
                            "{}%  {} of {}",
                            (frac * 100.0).round().min(999.0) as u32,
                            ryter_core::format_usd_fine(spent),
                            ryter_core::format_usd_fine(mark)
                        ),
                    )
                }
                None => (
                    0.0,
                    theme.dim,
                    format!(
                        "?%  {} of {}",
                        format_usd(None),
                        ryter_core::format_usd_fine(mark)
                    ),
                ),
            };
            lines.push(widgets::gauge(
                "budget",
                frac,
                &label,
                w.saturating_sub(40).clamp(12, 24),
                theme.panel_bg,
                theme,
                color,
            ));
        }
        if view.budget_usd <= 0.0 {
            lines.push(widgets::colored(
                "no budget · /budget <amount> sets one: Ryter asks when spend reaches it",
                theme.dim,
                theme,
            ));
        }
        if view.unpriced_calls > 0 {
            lines.push(widgets::colored(
                &format!(
                    "unpriced: {} calls  (no rate for the model · set [prices] in settings.toml)",
                    view.unpriced_calls
                ),
                theme.warn,
                theme,
            ));
        }
        lines.push(widgets::blank(theme));
        lines.push(widgets::note("by mode", theme));
        if view.spend_rows_role.is_empty() {
            lines.push(widgets::note("  nothing spent yet", theme));
        } else {
            lines.extend(widgets::table(
                &headers(wide(w)),
                &rows(&view.spend_rows_role, wide(w)),
                &aligns(wide(w)),
                None,
                w,
                theme,
            ));
        }
        lines.push(widgets::blank(theme));
        lines.push(widgets::note("by connection", theme));
        if view.spend_rows_conn.is_empty() {
            lines.push(widgets::note("  nothing spent yet", theme));
        } else {
            lines.extend(widgets::table(
                &headers(wide(w)),
                &rows(&view.spend_rows_conn, wide(w)),
                &aligns(wide(w)),
                None,
                w,
                theme,
            ));
        }
        let total = lines.len();
        let first = self.scroll.min(total.saturating_sub(h));
        let lines: Vec<Line<'static>> = lines.into_iter().skip(first).take(h).collect();
        Body {
            lines,
            scroll: (total > h).then_some((first, total)),
        }
    }

    fn key(&mut self, key: KeyEvent, _view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Char('e') => Outcome::Act(Action::ExportSpend),
            KeyCode::Char('p') => {
                self.project = !self.project;
                self.scroll = 0;
                Outcome::Stay
            }
            KeyCode::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                Outcome::Stay
            }
            KeyCode::Down => {
                self.scroll += 1;
                Outcome::Stay
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                Outcome::Stay
            }
            KeyCode::PageDown => {
                self.scroll += 8;
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    fn on_notice(&mut self, n: &Notice, _view: &mut View) {
        if let Notice::Exported(p) = n {
            self.exported = Some(p.clone());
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

    fn text(body: Body) -> String {
        body.lines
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

    /// `p` switches between this session and the project across sessions;
    /// unpriced calls are said, not hidden.
    #[test]
    fn p_shows_the_project_across_sessions() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let mut p = ryter_core::project::ProjectSpend::default();
        p.add(ryter_core::Role::Plan, "opus", Some(0.91));
        p.add(ryter_core::Role::Build, "flash", Some(0.09));
        p.add(ryter_core::Role::Audit, "grok", None);
        v.project_spend = Some(p);
        let theme = Theme::truecolor_dark();
        let mut panel = Spend::default();
        assert!(!text(panel.render(&v, 78, 26, theme)).contains("across"));
        panel.key(
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
            &mut v,
        );
        let t = text(panel.render(&v, 78, 26, theme));
        assert!(t.contains("$1.00+"), "{t}");
        assert!(t.contains("this month $1.00") && !t.contains("crew"), "{t}");
        assert!(t.contains("1 of 3 calls had no known rate"), "{t}");
        assert!(t.contains("plan") && t.contains("opus"), "{t}");
        assert_eq!(panel.title(&v), "spend · project");
        // A project worked on in crew mode, before it was removed: what
        // that cost is still in the total, and is said.
        if let Some(p) = v.project_spend.as_mut() {
            p.add(ryter_core::Role::Crew, "glm", Some(2.0));
        }
        let t = text(panel.render(&v, 78, 26, theme));
        assert!(
            t.contains("modes $1.00") && t.contains("crew mode (removed) $2.00"),
            "{t}"
        );
    }
}

#[cfg(test)]
mod money {
    use super::*;

    fn text(body: Body) -> String {
        body.lines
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

    /// A row's cost is never a fake `$0.00`: a build that cost $0.004 says
    /// so, as the rail and the sidebar do, and the project's rows the same.
    #[test]
    fn a_rows_cost_is_never_a_fake_zero() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.spend_rows_role.insert(
            "build".into(),
            crate::view::SpendRow {
                calls: 4,
                input: 4000,
                output: 40,
                cached: 0,
                written: 0,
                usd: 0.004,
                unpriced: false,
            },
        );
        let theme = Theme::truecolor_dark();
        let mut panel = Spend::default();
        let session = text(panel.render(&v, 78, 26, theme));
        assert!(session.contains("$0.004"), "{session}");
        assert!(!session.contains("$0.00 "), "{session}");
        let mut p = ryter_core::project::ProjectSpend::default();
        p.add(ryter_core::Role::Build, "m", Some(0.004));
        v.project_spend = Some(p);
        let _ = panel.key(
            KeyEvent::new(KeyCode::Char('p'), crossterm::event::KeyModifiers::NONE),
            &mut v,
        );
        let project = text(panel.render(&v, 78, 26, theme));
        assert!(project.contains("$0.004"), "{project}");
        assert!(!project.contains("$0.00 "), "{project}");
    }
}
