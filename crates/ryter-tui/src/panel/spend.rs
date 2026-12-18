//! `/spend` — spend detail (`R-POP-43..46`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::format_tokens;

use crate::chat::turn_usd;

use super::{Body, Notice, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;
use ryter_app::spend_view::{
    Figures, Group, SpendView, approx, figures_line, grouping_empty, grouping_label,
    hit_rate_label, last_miss_line, speed_label, ttft_label,
};

/// Spend panel.
#[derive(Debug, Clone, Default)]
pub struct Spend {
    exported: Option<String>,
    scroll: usize,
    /// `p`: this project across sessions, instead of this session.
    project: bool,
    /// `g`: which of the spend review's groupings the table shows, by its
    /// place in [`SpendView::groupings`]: mode first.
    grouping: usize,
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

/// A cost cell: three places under a dime, as the rail and the sidebar
/// say it (a row is never a fake `$0.00`), `+` when some call had no
/// known price, `$?.??` when none had one.
fn usd_cell(f: &Figures) -> String {
    if f.unpriced && f.usd == 0.0 {
        "$?.??".into()
    } else if f.unpriced {
        format!("{}+", turn_usd(f.usd))
    } else {
        turn_usd(f.usd)
    }
}

/// The table's columns, in the order they are drawn.
const HEADERS: [&str; 10] = [
    "", "calls", "input", "output", "cached", "written", "hit", "TTFT", "tok/s", "usd",
];

/// The columns given up, in this order, when the panel is too narrow for
/// them all: the written, cached, input and output tokens. The speed, the
/// hit rate and the cost stay.
const DROP: [usize; 4] = [5, 4, 2, 3];

/// The narrowest the name column is let get before a column is dropped.
const NAME_MIN: usize = 12;

/// One table row of `f`, every column, named `name`.
fn cells(name: String, f: &Figures) -> Vec<String> {
    let about = approx(f.estimated);
    vec![
        name,
        f.calls.to_string(),
        format!("{about}{}", format_tokens(f.input_tokens)),
        format!("{about}{}", format_tokens(f.output_tokens)),
        format_tokens(f.cached_tokens),
        format_tokens(f.cache_write_tokens),
        hit_rate_label(f.cache_hit_rate),
        ttft_label(f.median_ttft_ms),
        speed_label(f.tokens_per_second),
        usd_cell(f),
    ]
}

/// The rows of a grouping, each followed by its sub-rows (a mode's scout,
/// `/btw` and draft calls), indented under it.
fn group_rows(group: &str, rows: &[Group]) -> Vec<Vec<String>> {
    let name = |n: &str| {
        if group == "mode" {
            crate::view::role_label(n).to_string()
        } else {
            n.to_string()
        }
    };
    rows.iter()
        .flat_map(|g| {
            std::iter::once(cells(name(&g.name), &g.figures)).chain(
                g.sub
                    .iter()
                    .map(|s| cells(format!("  └ {}", s.name), &s.figures)),
            )
        })
        .collect()
}

/// The columns that fit `w`: all of them, less those in [`DROP`] until
/// the table fits with a name column at least [`NAME_MIN`] wide.
fn fitting(rows: &[Vec<String>], w: usize) -> Vec<usize> {
    let widths: Vec<usize> = (0..HEADERS.len())
        .map(|i| {
            rows.iter()
                .map(|r| wrap::width(&r[i]))
                .chain([wrap::width(HEADERS[i])])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut keep: Vec<usize> = (0..HEADERS.len()).collect();
    let frame = |keep: &[usize]| {
        keep.iter()
            .map(|&i| {
                if i == 0 {
                    widths[0].min(NAME_MIN)
                } else {
                    widths[i]
                }
            })
            .sum::<usize>()
            + 2 * keep.len()
            + 1
    };
    for d in DROP {
        if frame(&keep) <= w {
            break;
        }
        keep.retain(|&i| i != d);
    }
    keep
}

/// Rows of `rows` with only the columns `keep`.
fn only(rows: &[Vec<String>], keep: &[usize]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| keep.iter().map(|&i| r[i].clone()).collect())
        .collect()
}

/// The grouping a press of `g` (or `G`, back) goes to, of `n`.
fn step(at: usize, n: usize, back: bool) -> usize {
    if back { (at + n - 1) % n } else { (at + 1) % n }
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
            None if self.project => {
                format!("p {other} · c price catalog · e export csv · ↑↓ scroll · esc")
            }
            None => {
                format!("g grouping · p {other} · c price catalog · e export csv · ↑↓ scroll · esc")
            }
        }
    }

    fn size(&self, view: &View) -> (u16, u16) {
        let groupings = view.spend_view.groupings();
        let (_, groups) = groupings[self.grouping % groupings.len()];
        let n: usize = groups.iter().map(|g| 1 + g.sub.len()).sum();
        (super::WIDE, (n.max(1) + 13).min(30) as u16)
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
        // The session's total.
        lines.push(Line::from(vec![
            ratatui::text::Span::styled(" total  ", theme.panel_muted()),
            ratatui::text::Span::styled(
                view.spend_label(),
                theme.panel().add_modifier(ratatui::style::Modifier::BOLD),
            ),
        ]));
        if view.unpriced_calls > 0 {
            lines.push(widgets::colored(
                &format!(
                    "unpriced: {} calls  (no rate for the model · /models, → on its row, sets one)",
                    view.unpriced_calls
                ),
                theme.warn,
                theme,
            ));
        }
        // How fast it came and how well the cache held: the same line the
        // window and `ryter spend` give.
        let review = &view.spend_view;
        if review.total.calls > 0 {
            lines.push(widgets::note(&figures_line(&review.total), theme));
        }
        if let Some(miss) = &review.last_cache_miss {
            lines.push(widgets::note(
                &wrap::truncate(&last_miss_line(miss), w.saturating_sub(2)),
                theme,
            ));
        }
        // `[spend] catalog`, saved to ~/.ryter/models.toml with `c`.
        lines.push(widgets::note(
            if view.spend_catalog {
                "price catalog on · models.dev, pulled once a day · c turns it off"
            } else {
                "price catalog off · shipped tables and your prices only · c turns it on"
            },
            theme,
        ));
        lines.push(widgets::blank(theme));
        // Which grouping the table is: every one the shared review has,
        // the one shown picked out; `g` goes to the next.
        let groupings = view.spend_view.groupings();
        let at = self.grouping % groupings.len();
        let mut spans = vec![ratatui::text::Span::styled(" by  ", theme.panel_muted())];
        let every: Vec<&str> = groupings.iter().map(|(g, _)| grouping_label(g)).collect();
        // Too narrow for every name: the one shown, and where it is.
        let names: Vec<(usize, &str)> = if 5 + wrap::width(&every.join(" · ")) < w {
            every.iter().copied().enumerate().collect()
        } else {
            vec![(at, every[at])]
        };
        for (n, (i, name)) in names.iter().enumerate() {
            if n > 0 {
                spans.push(ratatui::text::Span::styled(" · ", theme.panel_muted()));
            }
            spans.push(ratatui::text::Span::styled(
                name.to_string(),
                if *i == at {
                    theme
                        .on_panel(theme.accent)
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    theme.panel_muted()
                },
            ));
        }
        if names.len() == 1 {
            spans.push(ratatui::text::Span::styled(
                format!("   {} of {} · g next", at + 1, every.len()),
                theme.panel_muted(),
            ));
        }
        lines.push(Line::from(spans));
        let (group, groups) = groupings[at];
        if groups.is_empty() {
            lines.push(widgets::note(
                &format!("  {}", grouping_empty(group)),
                theme,
            ));
        } else {
            let all = group_rows(group, groups);
            let keep = fitting(&all, w);
            let headers: Vec<&str> = keep.iter().map(|&i| HEADERS[i]).collect();
            let aligns: Vec<widgets::Al> = keep
                .iter()
                .map(|&i| {
                    if i == 0 {
                        widgets::Al::L
                    } else {
                        widgets::Al::R
                    }
                })
                .collect();
            lines.extend(widgets::table(
                &headers,
                &only(&all, &keep),
                &aligns,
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

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        match key.code {
            KeyCode::Esc => Outcome::Close,
            KeyCode::Char('e') => Outcome::Act(Action::ExportSpend),
            KeyCode::Char('c') => Outcome::Act(Action::SetCatalog(!view.spend_catalog)),
            KeyCode::Char(c @ ('g' | 'G')) if !self.project => {
                self.grouping = step(
                    self.grouping,
                    SpendView::default().groupings().len(),
                    c == 'G',
                );
                self.scroll = 0;
                Outcome::Stay
            }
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
mod catalog {
    use super::*;
    use crossterm::event::KeyModifiers;

    /// `c` turns the price catalog off and on, and the panel says which.
    #[test]
    fn c_toggles_the_price_catalog() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let theme = Theme::truecolor_dark();
        let mut panel = Spend::default();
        let shown = |p: &Spend, v: &View| -> String {
            p.render(v, 78, 26, theme)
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
        };
        assert!(shown(&panel, &v).contains("price catalog on"));
        let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE);
        assert!(matches!(
            panel.key(c, &mut v),
            Outcome::Act(Action::SetCatalog(false))
        ));
        v.spend_catalog = false;
        assert!(shown(&panel, &v).contains("price catalog off"));
        assert!(matches!(
            panel.key(c, &mut v),
            Outcome::Act(Action::SetCatalog(true))
        ));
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
        v.spend_records = vec![review::rec(
            ryter_core::Role::Build,
            (4000, 0, 40),
            Some(0.004),
            Default::default(),
        )];
        v.refresh_spend();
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

#[cfg(test)]
pub(crate) mod review {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ryter_core::Role;
    use ryter_core::session::{CallDetail, CallKind, SpendRecord};

    /// 2026-12-17 12:00 UTC.
    const DEC_17: u64 = 1_797_508_800_000;

    pub(super) fn rec(
        role: Role,
        (input, cached, output): (u64, u64, u64),
        usd: Option<f64>,
        detail: CallDetail,
    ) -> SpendRecord {
        SpendRecord {
            schema: 1,
            ts: DEC_17.to_string(),
            connection: "anthropic".into(),
            model: "opus".into(),
            role,
            input_tokens: input,
            output_tokens: output,
            cached_tokens: cached,
            cache_write_tokens: 0,
            total_usd: usd,
            incomplete: false,
            scout: false,
            host: None,
            forked: false,
            detail,
        }
    }

    fn timed(call: CallKind, turn: u64, ttft: u64, ms: u64) -> CallDetail {
        CallDetail {
            call: Some(call),
            ttft_ms: Some(ttft),
            duration_ms: Some(ms),
            turn: Some(turn),
            tools: vec!["read_file".into()],
            ..CallDetail::default()
        }
    }

    /// A session of three days: a plan call with a scout under it, a
    /// build call the cache missed after a rewind, and a draft whose
    /// provider said nothing of usage.
    pub(crate) fn session() -> View {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let mut plan = rec(
            Role::Plan,
            (10_000, 8_000, 400),
            Some(0.05),
            timed(CallKind::Turn, 1, 800, 10_800),
        );
        plan.ts = DEC_17.to_string();
        let mut scout = rec(
            Role::Plan,
            (2_000, 0, 100),
            Some(0.01),
            timed(CallKind::Scout, 1, 400, 2_400),
        );
        scout.scout = true;
        let mut build = rec(
            Role::Build,
            (12_000, 0, 600),
            Some(0.09),
            CallDetail {
                cache_change: Some("rewind".into()),
                ..timed(CallKind::Turn, 2, 1_200, 21_200)
            },
        );
        build.ts = (DEC_17 + 86_400_000).to_string();
        let mut draft = rec(
            Role::Build,
            (3_000, 0, 50),
            None,
            CallDetail {
                call: Some(CallKind::Draft),
                estimated: true,
                ..CallDetail::default()
            },
        );
        draft.ts = (DEC_17 + 2 * 86_400_000).to_string();
        v.spend_records = vec![plan, scout, build, draft];
        v.refresh_spend();
        v
    }

    fn shown(p: &Spend, v: &View, w: u16) -> String {
        p.render(v, w, 40, Theme::truecolor_dark())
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

    fn press(p: &mut Spend, v: &mut View, c: char) {
        let _ = p.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), v);
    }

    /// The total's speed and cache line, the last miss, and the mode table
    /// with its speed and hit-rate columns, the scout and the draft under
    /// their modes, the estimate marked.
    #[test]
    fn the_session_shows_speed_hit_rate_and_sub_rows() {
        let mut v = session();
        let p = Spend::default();
        let t = shown(&p, &v, 110);
        assert!(t.contains(&figures_line(&v.spend_view.total)), "{t}");
        assert!(t.contains("cache hit 33%"), "{t}");
        assert!(t.contains("last cache miss: rewind (turn 2, opus)"), "{t}");
        for h in ["hit", "TTFT", "tok/s", "written", "cached"] {
            assert!(t.contains(h), "{h}: {t}");
        }
        assert!(t.contains("└ scout") && t.contains("└ draft"), "{t}");
        assert!(t.contains("≈3.0k") || t.contains("≈3k"), "{t}");
        // plan: 8k of its 12k cached; TTFT the median of 800 and 400.
        let plan = t
            .lines()
            .find(|l| l.trim_start().starts_with("plan"))
            .unwrap();
        assert!(plan.contains("67%") && plan.contains("600 ms"), "{plan}");
        // No word of limits or advice anywhere on the review.
        let lower = t.to_lowercase();
        for word in ["budget", "limit", "warning", "too ", "consider", "try "] {
            assert!(!lower.contains(word), "{word}: {t}");
        }
        // Nothing to say before any call.
        v.spend_records.clear();
        v.refresh_spend();
        let t = shown(&p, &v, 110);
        assert!(
            !t.contains("cache hit") && !t.contains("last cache miss"),
            "{t}"
        );
        assert!(t.contains("nothing spent yet"), "{t}");
    }

    /// `g` goes through every grouping the shared review has, `G` back;
    /// the day view lists the session's days in order.
    #[test]
    fn g_goes_through_the_groupings_and_day_is_one() {
        let mut v = session();
        let mut p = Spend::default();
        assert!(p.legend(&v).starts_with("g grouping"));
        let names: Vec<&str> = v.spend_view.groupings().iter().map(|(g, _)| *g).collect();
        assert_eq!(names.len(), 9);
        for _ in 0..names.iter().position(|g| *g == "day").unwrap() {
            press(&mut p, &mut v, 'g');
        }
        let t = shown(&p, &v, 110);
        let days: Vec<usize> = ["2026-12-17", "2026-12-18", "2026-12-19"]
            .iter()
            .map(|d| t.find(d).unwrap_or_else(|| panic!("{d}: {t}")))
            .collect();
        assert!(days.windows(2).all(|w| w[0] < w[1]), "{t}");
        press(&mut p, &mut v, 'g');
        let t = shown(&p, &v, 110);
        assert!(t.contains("2026-12 "), "{t}");
        // Round to mode again, and back with G.
        press(&mut p, &mut v, 'g');
        assert!(shown(&p, &v, 110).contains("└ scout"));
        press(&mut p, &mut v, 'G');
        assert!(shown(&p, &v, 110).contains("2026-12 "));
        // The tool view; an MCP view with nothing named says so.
        let mut p = Spend::default();
        for _ in 0..4 {
            press(&mut p, &mut v, 'g');
        }
        assert!(shown(&p, &v, 110).contains("read_file"));
        press(&mut p, &mut v, 'g');
        assert!(shown(&p, &v, 110).contains("no call named an MCP server"));
        // The project view has no groupings: `g` does nothing there.
        let mut p = Spend::default();
        press(&mut p, &mut v, 'p');
        press(&mut p, &mut v, 'g');
        assert_eq!(p.grouping, 0);
    }

    /// Narrower, the token columns go first; the speed, the hit rate and
    /// the cost stay.
    #[test]
    fn narrow_keeps_speed_hit_rate_and_cost() {
        let v = session();
        let p = Spend::default();
        let t = shown(&p, &v, 60);
        for h in ["hit", "TTFT", "tok/s", "usd"] {
            assert!(t.contains(h), "{h}: {t}");
        }
        assert!(!t.contains("written"), "{t}");
        // The table fits, from its head down.
        let head = t.lines().position(|l| l.contains("usd")).unwrap();
        for line in t.lines().skip(head) {
            assert!(wrap::width(line) <= 60, "{line}");
        }
    }
}
