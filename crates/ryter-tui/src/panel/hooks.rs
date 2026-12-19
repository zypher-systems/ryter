//! `/hooks` — lifecycle hooks (`R-POP-56`, `R-POP-57`, `R-POP-61`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;
use ryter_core::{HookConfig, HookEvent};

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pane {
    Home,
    /// Event is a Select (R-POP-61).
    Event {
        idx: usize,
    },
    Target {
        event: String,
    },
    Matcher {
        event: String,
        target: String,
    },
    /// Seconds it may take; empty is the default.
    Timeout {
        hook: HookConfig,
    },
    Review {
        hook: HookConfig,
    },
    ConfirmRemove(usize),
}

/// Hooks panel.
#[derive(Debug, Clone)]
pub struct Hooks {
    pane: Pane,
    selected: usize,
    error: Option<String>,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            pane: Pane::Home,
            selected: 0,
            error: None,
        }
    }
}

fn target_of(h: &HookConfig) -> String {
    h.command
        .clone()
        .or_else(|| h.url.clone())
        .unwrap_or_default()
}

/// Steps in adding a hook.
const STEPS: usize = 5;

/// A hook's timeout as the list and the review show it.
fn timeout_of(h: &HookConfig) -> String {
    format!(
        "{}s",
        h.timeout_secs
            .unwrap_or(ryter_core::hooks::DEFAULT_TIMEOUT_SECS)
    )
}

fn step_of(p: &Pane) -> Option<(usize, &'static str)> {
    match p {
        Pane::Event { .. } => Some((1, "event")),
        Pane::Target { .. } => Some((2, "command or url")),
        Pane::Matcher { .. } => Some((3, "tool matcher (optional)")),
        Pane::Timeout { .. } => Some((4, "timeout")),
        Pane::Review { .. } => Some((5, "review")),
        _ => None,
    }
}

impl Hooks {
    fn go(&mut self, view: &mut View, pane: Pane) {
        view.composer.clear();
        self.error = None;
        self.pane = pane;
    }
}

impl Panel for Hooks {
    fn kind(&self) -> &'static str {
        "hooks"
    }

    fn title(&self, _view: &View) -> String {
        match &self.pane {
            Pane::Home | Pane::ConfirmRemove(_) => "hooks".into(),
            _ => "hooks · add".into(),
        }
    }

    fn status(&self, view: &View) -> String {
        match step_of(&self.pane) {
            Some((s, _)) => format!("step {s} of {STEPS}"),
            None => format!("{}", view.hooks.len()),
        }
    }

    fn legend(&self, _view: &View) -> String {
        match &self.pane {
            Pane::Home => "enter details · a add · d remove · esc".into(),
            Pane::Event { .. } => "↑↓ choose · enter next · esc back".into(),
            Pane::Review { .. } => "enter write ~/.ryter/hooks.toml · esc back".into(),
            Pane::ConfirmRemove(_) => "⏎ remove · n keep · esc".into(),
            _ => "type · enter next · esc back".into(),
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        match &self.pane {
            Pane::Target { .. } => Some("command or url".into()),
            Pane::Matcher { .. } => Some("matcher".into()),
            Pane::Timeout { .. } => Some("seconds".into()),
            Pane::ConfirmRemove(_) => None,
            _ => None,
        }
    }

    fn size(&self, view: &View) -> (u16, u16) {
        // The event step lists every event; the rest, the hooks.
        let rows = match self.pane {
            Pane::Event { .. } => HookEvent::all().len() + 4,
            _ => view.hooks.len() + 6,
        };
        (super::MEDIUM, rows.clamp(8, 20) as u16)
    }

    fn render(&self, view: &View, width: u16, _height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let mut lines: Vec<Line<'static>> = Vec::new();
        match &self.pane {
            Pane::Home | Pane::ConfirmRemove(_) => {
                if view.hooks.is_empty() {
                    lines.push(widgets::note("no hooks configured", theme));
                }
                let rows: Vec<Vec<String>> = view
                    .hooks
                    .iter()
                    .map(|h| {
                        let kind = if h.url.is_some() { "url" } else { "command" };
                        vec![
                            h.event.clone(),
                            h.matcher.clone().unwrap_or_else(|| "*".into()),
                            // A trusted project's hook: its approve is
                            // never taken, and it isn't saved to yours.
                            if h.project {
                                format!("{kind} · {}", ryter_app::wording::PROJECT_HOOK_TAG)
                            } else {
                                kind.into()
                            },
                            timeout_of(h),
                            target_of(h),
                        ]
                    })
                    .collect();
                if !rows.is_empty() {
                    lines.extend(widgets::table(
                        &["event", "matcher", "kind", "timeout", "target"],
                        &rows,
                        &[
                            widgets::Al::L,
                            widgets::Al::L,
                            widgets::Al::L,
                            widgets::Al::R,
                            widgets::Al::L,
                        ],
                        Some(self.selected.min(view.hooks.len().saturating_sub(1))),
                        w,
                        theme,
                    ));
                }
                lines.push(widgets::blank(theme));
                lines.push(widgets::list_row(
                    "+",
                    "add hook",
                    "a add · appended to ~/.ryter/hooks.toml",
                    "",
                    self.selected == view.hooks.len(),
                    w,
                    theme,
                    Some(theme.accent),
                ));
                if let Pane::ConfirmRemove(i) = &self.pane {
                    if let Some(h) = view.hooks.get(*i) {
                        lines.push(widgets::blank(theme));
                        lines.push(widgets::colored(
                            &format!("remove {} → {}?", h.event, target_of(h)),
                            theme.warn,
                            theme,
                        ));
                    }
                }
            }
            Pane::Event { idx } => {
                lines.push(widgets::step_line(1, STEPS, "event", theme));
                lines.push(widgets::blank(theme));
                for (i, e) in HookEvent::all().iter().enumerate() {
                    lines.push(widgets::list_row(
                        "◇",
                        e.as_str(),
                        e.describe(),
                        "",
                        i == *idx,
                        w,
                        theme,
                        None,
                    ));
                }
            }
            Pane::Target { .. } => {
                lines.push(widgets::step_line(2, STEPS, "command or url", theme));
                lines.push(widgets::blank(theme));
                lines.push(widgets::text(
                    "shell command (receives JSON on stdin) or an http(s):// URL to POST to",
                    theme,
                ));
            }
            Pane::Matcher { .. } => {
                lines.push(widgets::step_line(3, STEPS, "tool matcher", theme));
                lines.push(widgets::blank(theme));
                lines.push(widgets::text(
                    "glob on the tool name for Pre/Post hooks, e.g. `bash*`; empty = all",
                    theme,
                ));
            }
            Pane::Timeout { .. } => {
                lines.push(widgets::step_line(4, STEPS, "timeout", theme));
                lines.push(widgets::blank(theme));
                lines.push(widgets::text(
                    &format!(
                        "seconds the hook may take before it is stopped; empty = {}",
                        ryter_core::hooks::DEFAULT_TIMEOUT_SECS
                    ),
                    theme,
                ));
            }
            Pane::Review { hook } => {
                lines.push(widgets::step_line(5, STEPS, "review", theme));
                lines.push(widgets::blank(theme));
                lines.push(widgets::note("will append to ~/.ryter/hooks.toml:", theme));
                let mut rows = vec![
                    "[[hooks]]".to_string(),
                    format!("event = \"{}\"", hook.event),
                ];
                if let Some(c) = &hook.command {
                    rows.push(format!("command = \"{c}\""));
                }
                if let Some(u) = &hook.url {
                    rows.push(format!("url = \"{u}\""));
                }
                if let Some(m) = &hook.matcher {
                    rows.push(format!("matcher = \"{m}\""));
                }
                if let Some(t) = hook.timeout_secs {
                    rows.push(format!("timeout_secs = {t}"));
                }
                for r in rows {
                    lines.push(widgets::colored(
                        &wrap::truncate(&r, w.saturating_sub(2)),
                        theme.code_fg,
                        theme,
                    ));
                }
            }
        }
        if let Some(e) = &self.error {
            lines.push(widgets::blank(theme));
            lines.push(widgets::colored(&format!("✕ {e}"), theme.error, theme));
        }
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        match self.pane.clone() {
            Pane::Home => {
                let n = view.hooks.len() + 1;
                match key.code {
                    KeyCode::Esc => Outcome::Close,
                    KeyCode::Up => {
                        self.selected = super::step(self.selected, -1, n);
                        Outcome::Stay
                    }
                    KeyCode::Down => {
                        self.selected = super::step(self.selected, 1, n);
                        Outcome::Stay
                    }
                    KeyCode::Char('a') => {
                        self.go(view, Pane::Event { idx: 0 });
                        Outcome::Stay
                    }
                    KeyCode::Enter => {
                        if self.selected >= view.hooks.len() {
                            self.go(view, Pane::Event { idx: 0 });
                        } else if let Some(h) = view.hooks.get(self.selected) {
                            let mut line = h.event.clone();
                            if let Some(c) = &h.command {
                                line.push_str(&format!("  command={c}"));
                            }
                            if let Some(u) = &h.url {
                                line.push_str(&format!("  url={u}"));
                            }
                            if let Some(m) = &h.matcher {
                                line.push_str(&format!("  matcher={m}"));
                            }
                            line.push_str(&format!("  timeout={}", timeout_of(h)));
                            if h.project {
                                line.push_str(&format!(
                                    "  ({})",
                                    ryter_app::wording::PROJECT_HOOK_ABOUT
                                ));
                            }
                            view.system(line);
                        }
                        Outcome::Stay
                    }
                    // A trusted project's hook is the project's file's:
                    // removed here it would be back at the next start.
                    KeyCode::Char('d')
                        if view.hooks.get(self.selected).is_some_and(|h| h.project) =>
                    {
                        view.error(ryter_app::wording::PROJECT_HOOK_KEPT);
                        Outcome::Stay
                    }
                    KeyCode::Char('d') if self.selected < view.hooks.len() => {
                        self.go(view, Pane::ConfirmRemove(self.selected));
                        Outcome::Stay
                    }
                    _ => Outcome::Stay,
                }
            }
            // A question like every other: Enter removes, `n` keeps.
            Pane::ConfirmRemove(i) => match key.code {
                KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                    self.go(view, Pane::Home);
                    Outcome::Stay
                }
                KeyCode::Enter | KeyCode::Char('y' | 'Y') if i < view.hooks.len() => {
                    view.hooks.remove(i);
                    self.go(view, Pane::Home);
                    self.selected = 0;
                    Outcome::Act(Action::SaveHooks)
                }
                _ => Outcome::Stay,
            },
            Pane::Event { idx } => match key.code {
                KeyCode::Esc => {
                    self.go(view, Pane::Home);
                    Outcome::Stay
                }
                KeyCode::Up | KeyCode::Left => {
                    self.pane = Pane::Event {
                        idx: super::step(idx, -1, HookEvent::all().len()),
                    };
                    Outcome::Stay
                }
                KeyCode::Down | KeyCode::Right => {
                    self.pane = Pane::Event {
                        idx: super::step(idx, 1, HookEvent::all().len()),
                    };
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let event = HookEvent::all()[idx].as_str().to_string();
                    self.go(view, Pane::Target { event });
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            },
            Pane::Target { event } => match key.code {
                KeyCode::Esc => {
                    let idx = HookEvent::all()
                        .iter()
                        .position(|e| e.as_str() == event)
                        .unwrap_or(0);
                    self.go(view, Pane::Event { idx });
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let target = view.composer.text().trim().to_string();
                    if target.is_empty() {
                        self.error = Some("command or url required".into());
                        return Outcome::Stay;
                    }
                    self.go(view, Pane::Matcher { event, target });
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    self.error = None;
                    Outcome::Stay
                }
            },
            Pane::Matcher { event, target } => match key.code {
                KeyCode::Esc => {
                    self.go(view, Pane::Target { event });
                    view.composer.set_text(&target);
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    // The window's form builds and checks a hook the same way.
                    let hook =
                        ryter_core::hooks::hook_from_target(&event, &target, view.composer.text());
                    if let Err(why) = ryter_core::hooks::check_hook(&hook) {
                        self.error = Some(why);
                        return Outcome::Stay;
                    }
                    self.go(view, Pane::Timeout { hook });
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    Outcome::Stay
                }
            },
            Pane::Timeout { hook } => match key.code {
                KeyCode::Esc => {
                    let target = target_of(&hook);
                    let matcher = hook.matcher.clone().unwrap_or_default();
                    self.go(
                        view,
                        Pane::Matcher {
                            event: hook.event,
                            target,
                        },
                    );
                    view.composer.set_text(&matcher);
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    // The window's field reads the same way.
                    match ryter_core::hooks::parse_timeout(view.composer.text()) {
                        Ok(timeout_secs) => {
                            let hook = HookConfig {
                                timeout_secs,
                                ..hook
                            };
                            self.go(view, Pane::Review { hook });
                        }
                        Err(why) => self.error = Some(why),
                    }
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    self.error = None;
                    Outcome::Stay
                }
            },
            Pane::Review { hook } => match key.code {
                KeyCode::Esc => {
                    let typed = hook.timeout_secs.map(|t| t.to_string()).unwrap_or_default();
                    self.go(view, Pane::Timeout { hook });
                    view.composer.set_text(&typed);
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    view.hooks.push(hook);
                    self.go(view, Pane::Home);
                    self.selected = view.hooks.len().saturating_sub(1);
                    Outcome::Act(Action::SaveHooks)
                }
                _ => Outcome::Stay,
            },
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}
