//! `/mcp` — outbound servers and inbound listener (`R-POP-56..59`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use ryter_app::overrides::ServerEdit;
use ryter_core::{AgentEvent, McpServerConfig, McpServerState};

use super::{Body, Outcome, Panel, widgets};
use crate::action::Action;
use crate::chat::wrap;
use crate::theme::Theme;
use crate::view::View;

/// Add-server wizard (`R-POP-57`), and `e`'s edit of a server: the same
/// steps, filled in with what is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Name,
    Command,
    Args,
    /// An env variable's name; empty goes on.
    EnvName,
    /// Its value, typed into the panel and shown as dots, never into the
    /// composer.
    EnvValue,
    Timeout,
    Review,
}

/// The wizard's steps, for "step n of N".
const STEPS: usize = 6;

impl Step {
    fn number(self) -> usize {
        match self {
            Step::Name => 1,
            Step::Command => 2,
            Step::Args => 3,
            Step::EnvName | Step::EnvValue => 4,
            Step::Timeout => 5,
            Step::Review => 6,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Step::Name => "server name",
            Step::Command => "command",
            Step::Args => "arguments",
            Step::EnvName => "env variable",
            Step::EnvValue => "env value",
            Step::Timeout => "timeout seconds",
            Step::Review => "review",
        }
    }

    fn back(self) -> Option<Step> {
        match self {
            Step::Name => None,
            Step::Command => Some(Step::Name),
            Step::Args => Some(Step::Command),
            Step::EnvName => Some(Step::Args),
            Step::EnvValue => Some(Step::EnvName),
            Step::Timeout => Some(Step::EnvName),
            Step::Review => Some(Step::Timeout),
        }
    }
}

/// A value typed for an env variable: never printed, by `Debug` either.
#[derive(Clone, Default, PartialEq, Eq)]
struct Hidden(String);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Hidden({} chars)", self.0.chars().count())
    }
}

/// The server the wizard is making.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Draft {
    /// The name it had, when it is an edit.
    was: Option<String>,
    name: String,
    command: String,
    args: Vec<String>,
    enabled: Option<bool>,
    /// A new value, or `None` to keep the saved one.
    env: std::collections::BTreeMap<String, Option<Hidden>>,
    timeout: Option<u64>,
    /// The variable whose value is being typed.
    key: String,
    /// The value being typed.
    typed: Hidden,
}

impl Draft {
    fn of(name: &str, server: &McpServerConfig) -> Self {
        let m = ryter_app::overrides::masked(server);
        Self {
            was: Some(name.to_string()),
            name: name.to_string(),
            command: m.command,
            args: m.args,
            enabled: m.enabled,
            env: m.env.into_keys().map(|k| (k, None)).collect(),
            timeout: m.timeout_secs,
            ..Self::default()
        }
    }

    fn edit(&self) -> ServerEdit {
        ServerEdit {
            name: self.name.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            enabled: self.enabled,
            env: self
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.as_ref().map(|h| h.0.clone())))
                .collect(),
            timeout_secs: self.timeout,
            project: false,
        }
    }

    /// What a step's field opens with.
    fn field(&self, step: Step) -> String {
        match step {
            Step::Name => self.name.clone(),
            Step::Command => self.command.clone(),
            Step::Args => ryter_app::overrides::args_text(&self.args),
            Step::Timeout => self.timeout.map(|t| t.to_string()).unwrap_or_default(),
            _ => String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pane {
    Home,
    Inbound,
    Add(Step),
    ConfirmRemove(String),
}

/// MCP panel.
#[derive(Debug, Clone)]
pub struct Mcp {
    pane: Pane,
    selected: usize,
    error: Option<String>,
    /// The server being added or edited.
    draft: Draft,
}

impl Default for Mcp {
    fn default() -> Self {
        Self {
            pane: Pane::Home,
            selected: 0,
            error: None,
            draft: Draft::default(),
        }
    }
}

/// `ryter mcp serve` — stdio command clients spawn.
pub const STDIO_CMD: &str = ryter_app::host::STDIO_COMMAND;

/// JSON snippet for a client `mcp.json`.
pub const CLIENT_SNIPPET: &str = ryter_app::host::CLIENT_SNIPPET;

/// A server's state in its row's words and color.
fn state_chip(state: Option<&McpServerState>, theme: Theme) -> (String, ratatui::style::Color) {
    match state {
        None => ("not connected".into(), theme.dim),
        Some(s) => (
            s.text(),
            match s {
                McpServerState::Up { .. } => theme.success,
                McpServerState::Down { .. } => theme.error,
                McpServerState::Connecting => theme.warn,
                McpServerState::Disabled => theme.dim,
            },
        ),
    }
}

/// Unix URI for attach, if listening.
pub fn unix_uri(view: &View) -> Option<String> {
    view.mcp_listen.as_ref().map(|p| {
        if p.starts_with('/') {
            format!("unix://{p}")
        } else {
            format!("unix:///{p}")
        }
    })
}

impl Mcp {
    fn server_names(view: &View) -> Vec<String> {
        view.mcp_servers.keys().cloned().collect()
    }

    /// A trusted project's server: listed, reconnected, never changed here.
    fn is_project(view: &View, name: &str) -> bool {
        view.mcp_servers.get(name).is_some_and(|s| s.project)
    }

    /// Home rows: inbound + servers + add.
    fn home_len(view: &View) -> usize {
        1 + view.mcp_servers.len() + 1
    }

    /// Inbound rows.
    const INBOUND_LEN: usize = 6;

    fn enter_step(&mut self, view: &mut View, step: Step) {
        view.composer.clear();
        view.composer.set_text(&self.draft.field(step));
        self.error = None;
        self.draft.typed = Hidden::default();
        self.pane = Pane::Add(step);
    }

    /// A key on one of the wizard's steps.
    fn add_key(&mut self, step: Step, key: KeyEvent, view: &mut View) -> Outcome {
        if step == Step::EnvValue {
            return self.value_key(key, view);
        }
        match key.code {
            KeyCode::Esc => {
                match step.back() {
                    Some(s) => self.enter_step(view, s),
                    None => {
                        self.pane = Pane::Home;
                        self.draft = Draft::default();
                        view.composer.clear();
                    }
                }
                Outcome::Stay
            }
            KeyCode::Enter => {
                let text = view.composer.text().trim().to_string();
                let d = &mut self.draft;
                match step {
                    Step::Name => {
                        // A name kept as it was stays as written; a new or
                        // changed one is made safe.
                        let name = if d.was.as_deref() == Some(text.as_str()) {
                            text.clone()
                        } else {
                            ryter_app::overrides::server_name(&text)
                        };
                        if name.is_empty() {
                            self.error = Some("name required".into());
                            return Outcome::Stay;
                        }
                        if d.was.as_deref() != Some(name.as_str())
                            && view.mcp_servers.contains_key(&name)
                        {
                            self.error = Some(format!("`{name}` already exists"));
                            return Outcome::Stay;
                        }
                        d.name = name;
                        self.enter_step(view, Step::Command);
                    }
                    Step::Command => {
                        if text.is_empty() {
                            self.error = Some("command required".into());
                            return Outcome::Stay;
                        }
                        d.command = text;
                        self.enter_step(view, Step::Args);
                    }
                    Step::Args => match ryter_app::overrides::parse_args(&text) {
                        Ok(args) => {
                            d.args = args;
                            self.enter_step(view, Step::EnvName);
                        }
                        Err(e) => {
                            self.error = Some(e);
                            return Outcome::Stay;
                        }
                    },
                    Step::EnvName => {
                        if text.is_empty() {
                            self.enter_step(view, Step::Timeout);
                        } else if let Some(gone) = text.strip_prefix('-') {
                            if d.env.remove(gone.trim()).is_none() {
                                self.error = Some(format!("no variable called {}", gone.trim()));
                                return Outcome::Stay;
                            }
                            self.enter_step(view, Step::EnvName);
                        } else if !ryter_app::overrides::env_name_ok(&text) {
                            self.error =
                                Some("letters, digits and _, not starting with a digit".into());
                            return Outcome::Stay;
                        } else {
                            d.key = text;
                            self.enter_step(view, Step::EnvValue);
                        }
                    }
                    Step::Timeout => match ryter_app::overrides::parse_timeout(&text) {
                        Ok(t) => {
                            d.timeout = t;
                            view.composer.clear();
                            self.error = None;
                            self.pane = Pane::Add(Step::Review);
                        }
                        Err(e) => {
                            self.error = Some(e);
                            return Outcome::Stay;
                        }
                    },
                    Step::Review => {
                        let was = d.was.clone();
                        let edit = d.edit();
                        self.draft = Draft::default();
                        self.pane = Pane::Home;
                        self.selected = 0;
                        return Outcome::Act(Action::EditMcpServer { was, edit });
                    }
                    Step::EnvValue => {}
                }
                Outcome::Stay
            }
            _ => {
                if step != Step::Review {
                    super::edit_field(&mut view.composer, key);
                    self.error = None;
                }
                Outcome::Stay
            }
        }
    }

    /// Keys while an env value is typed: into the panel, never the composer.
    fn value_key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        let chord = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => self.enter_step(view, Step::EnvName),
            KeyCode::Enter if self.draft.typed.0.is_empty() => {
                self.error = Some("type a value, or esc".into());
            }
            KeyCode::Enter => {
                let value = std::mem::take(&mut self.draft.typed);
                let k = std::mem::take(&mut self.draft.key);
                self.draft.env.insert(k, Some(value));
                self.enter_step(view, Step::EnvName);
            }
            KeyCode::Backspace => {
                self.draft.typed.0.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.draft.typed.0.clear();
            }
            KeyCode::Char(c) if !chord => {
                self.draft.typed.0.push(c);
                self.error = None;
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// The draft's env rows: a new value as dots, a saved one as kept.
    fn env_rows(&self, w: usize, theme: Theme) -> Vec<Line<'static>> {
        if self.draft.env.is_empty() {
            return vec![widgets::note("  no env variables", theme)];
        }
        self.draft
            .env
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    Some(_) => "•••••••• (new)",
                    None => "•••••••• (saved, kept)",
                };
                widgets::colored(
                    &wrap::truncate(&format!("  {k} = {value}"), w.saturating_sub(2)),
                    theme.code_fg,
                    theme,
                )
            })
            .collect()
    }
}

impl Panel for Mcp {
    fn kind(&self) -> &'static str {
        "mcp"
    }

    fn title(&self, _view: &View) -> String {
        match &self.pane {
            Pane::Home => "mcp".into(),
            Pane::Inbound => "mcp · inbound".into(),
            Pane::Add(_) => match &self.draft.was {
                Some(n) => format!("mcp · edit {n}"),
                None => "mcp · add server".into(),
            },
            Pane::ConfirmRemove(n) => format!("mcp · remove {n}"),
        }
    }

    fn status(&self, view: &View) -> String {
        match &self.pane {
            Pane::Home => view.mcp_summary().unwrap_or_else(|| "0/0 up".into()),
            Pane::Add(s) => format!("step {} of {STEPS}", s.number()),
            _ => String::new(),
        }
    }

    fn legend(&self, _view: &View) -> String {
        match &self.pane {
            Pane::Home => {
                "enter open/toggle · e edit · r reconnect · d remove · esc  · changes apply immediately"
                    .into()
            }
            Pane::Inbound => "enter toggle/copy · v reveal token · esc back".into(),
            Pane::Add(Step::Review) => "enter write ~/.ryter/mcp.toml · esc back".into(),
            Pane::Add(Step::EnvName) => {
                "type a name · enter its value next · -NAME removes · empty enter: next · esc back"
                    .into()
            }
            Pane::Add(Step::EnvValue) => "type it (hidden) · enter keep · esc back".into(),
            Pane::Add(_) => "type · enter next · esc back".into(),
            Pane::ConfirmRemove(_) => "⏎ remove · n keep · esc".into(),
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        match &self.pane {
            Pane::Add(s) if !matches!(s, Step::Review | Step::EnvValue) => Some(s.title().into()),
            _ => None,
        }
    }

    fn prefill(&self, _view: &View) -> Option<String> {
        match &self.pane {
            Pane::Add(s) => Some(self.draft.field(*s)),
            _ => None,
        }
    }

    /// An env value is the panel's own text: it never reaches the composer.
    fn takes_text(&self) -> bool {
        self.pane == Pane::Add(Step::EnvValue)
    }

    fn paste(&mut self, text: &str) -> bool {
        if self.pane != Pane::Add(Step::EnvValue) {
            return false;
        }
        self.draft
            .typed
            .0
            .push_str(text.split(['\n', '\r']).next().unwrap_or_default());
        true
    }

    fn size(&self, view: &View) -> (u16, u16) {
        (
            super::MEDIUM,
            (Self::home_len(view)
                .max(Self::INBOUND_LEN)
                // The wizard's env rows, under its lines.
                .max(match self.pane {
                    Pane::Add(_) => self.draft.env.len() + 8,
                    _ => 0,
                })
                + 6)
            .clamp(10, 22) as u16,
        )
    }

    fn render(&self, view: &View, width: u16, _height: u16, theme: Theme) -> Body {
        let w = usize::from(width);
        let mut lines: Vec<Line<'static>> = Vec::new();
        match &self.pane {
            Pane::Home | Pane::ConfirmRemove(_) => {
                let inbound_status = match (&view.mcp_listen, &view.mcp_tcp_listen) {
                    (Some(_), Some(t)) => format!("unix + tcp {t}"),
                    (Some(_), None) => "unix socket".into(),
                    (None, Some(t)) => format!("tcp {t}"),
                    (None, None) if view.mcp_inbound => "enabled · restart to bind".into(),
                    (None, None) => "off".into(),
                };
                lines.push(widgets::list_row(
                    if view.mcp_listen.is_some() || view.mcp_tcp_listen.is_some() {
                        "●"
                    } else {
                        "○"
                    },
                    "inbound",
                    "let other agents drive this session",
                    &inbound_status,
                    self.selected == 0,
                    w,
                    theme,
                    Some(if view.mcp_listen.is_some() {
                        theme.success
                    } else {
                        theme.dim
                    }),
                ));
                lines.push(widgets::blank(theme));
                lines.push(widgets::note("outbound servers", theme));
                let rows = view.mcp_rows();
                for (i, ((name, cfg), (_, state))) in
                    view.mcp_servers.iter().zip(rows.iter()).enumerate()
                {
                    let (status, color) = state_chip(state.as_ref(), theme);
                    let cmd = format!("{} {}", cfg.command, cfg.args.join(" "))
                        .trim()
                        .to_string();
                    // A trusted project's server, tagged as /hooks tags
                    // a project's hook.
                    let cmd = if cfg.project {
                        format!("{} · {cmd}", ryter_app::wording::PROJECT_SERVER_TAG)
                    } else {
                        cmd
                    };
                    lines.push(widgets::list_row(
                        if cfg.enabled { "●" } else { "○" },
                        name,
                        &cmd,
                        &wrap::truncate(&status, 28),
                        self.selected == 1 + i,
                        w,
                        theme,
                        Some(color),
                    ));
                }
                if view.mcp_servers.is_empty() {
                    lines.push(widgets::note("  none configured", theme));
                }
                // The whole reason a selected server is down: its row has
                // room for the start of it only.
                if let Some((name, Some(McpServerState::Down { reason }))) =
                    self.selected.checked_sub(1).and_then(|i| rows.get(i))
                {
                    lines.push(widgets::colored(
                        &wrap::truncate(
                            &format!("  {name}: {reason} · r reconnects it"),
                            w.saturating_sub(2),
                        ),
                        theme.error,
                        theme,
                    ));
                }
                // What a selected project's server is, and why it can't
                // be changed here.
                if let Some(name) = self
                    .selected
                    .checked_sub(1)
                    .and_then(|i| rows.get(i))
                    .map(|(n, _)| n)
                    .filter(|n| Self::is_project(view, n))
                {
                    lines.push(widgets::colored(
                        &wrap::truncate(
                            &format!("  {name}: {}", ryter_app::wording::PROJECT_SERVER_ABOUT),
                            w.saturating_sub(2),
                        ),
                        theme.dim,
                        theme,
                    ));
                }
                lines.push(widgets::list_row(
                    "+",
                    "add server",
                    "stdio command → ~/.ryter/mcp.toml",
                    "",
                    self.selected == 1 + view.mcp_servers.len(),
                    w,
                    theme,
                    Some(theme.accent),
                ));
                if let Pane::ConfirmRemove(n) = &self.pane {
                    lines.push(widgets::blank(theme));
                    lines.push(widgets::colored(
                        &format!("remove server `{n}`?"),
                        theme.warn,
                        theme,
                    ));
                }
            }
            Pane::Inbound => {
                let rows: [(&str, String, String); Self::INBOUND_LEN] = [
                    (
                        "inbound",
                        "accept prompts from other agents".into(),
                        if view.mcp_inbound {
                            "[ on ]".into()
                        } else {
                            "[ off ]".into()
                        },
                    ),
                    ("stdio command", STDIO_CMD.into(), "enter copies".into()),
                    (
                        "unix socket",
                        unix_uri(view).unwrap_or_else(|| "not listening".into()),
                        String::new(),
                    ),
                    (
                        "tcp bind",
                        view.mcp_bind.clone().unwrap_or_else(|| "off".into()),
                        view.mcp_tcp_listen
                            .clone()
                            .map(|t| format!("listening {t}"))
                            .unwrap_or_default(),
                    ),
                    (
                        "bearer token",
                        match view.mcp_tokens.iter().find(|(n, _)| n == "default") {
                            Some((n, t)) if view.mcp_reveal.as_deref() == Some(n.as_str()) => {
                                t.clone()
                            }
                            Some(_) => "••••••••  (v to reveal)".into(),
                            None => "none · enter creates one".into(),
                        },
                        "enter rotates".into(),
                    ),
                    (
                        "client snippet",
                        "mcp.json for Cursor / Claude".into(),
                        "enter copies".into(),
                    ),
                ];
                for (i, (label, value, status)) in rows.iter().enumerate() {
                    lines.push(widgets::list_row(
                        "·",
                        label,
                        value,
                        status,
                        self.selected == i,
                        w,
                        theme,
                        None,
                    ));
                }
            }
            Pane::Add(step) => {
                lines.push(widgets::step_line(
                    step.number(),
                    STEPS,
                    step.title(),
                    theme,
                ));
                lines.push(widgets::blank(theme));
                let d = &self.draft;
                match step {
                    Step::Name => lines.push(widgets::text("letters, digits, - and _", theme)),
                    Step::Command => {
                        lines.push(widgets::text("executable to spawn, e.g. `npx`", theme))
                    }
                    Step::Args => lines.push(widgets::text(
                        "space-separated, \"quoted\" when one has spaces; empty for none",
                        theme,
                    )),
                    Step::EnvName => {
                        lines.push(widgets::text(
                            "variables the server starts with (keys are not passed on otherwise)",
                            theme,
                        ));
                        lines.push(widgets::note(
                            "a name, then its value · a saved one is kept unless retyped",
                            theme,
                        ));
                        lines.extend(self.env_rows(w, theme));
                    }
                    Step::EnvValue => {
                        let dots = "•".repeat(d.typed.0.chars().count().min(w.saturating_sub(12)));
                        lines.push(widgets::text(&format!("value for {}", d.key), theme));
                        lines.push(widgets::colored(&format!("  {dots}▏"), theme.warn, theme));
                        lines.push(widgets::note(
                            "hidden as you type · never shown again · goes to ~/.ryter/mcp.toml",
                            theme,
                        ));
                    }
                    Step::Timeout => lines.push(widgets::text(
                        "how long a tool call may run; empty for 120",
                        theme,
                    )),
                    Step::Review => {
                        lines.push(widgets::note("will write to ~/.ryter/mcp.toml:", theme));
                        lines.push(widgets::blank(theme));
                        let mut rows = vec![
                            format!("[servers.{}]", d.name),
                            format!("command = \"{}\"", d.command),
                            format!(
                                "args = [{}]",
                                d.args
                                    .iter()
                                    .map(|a| format!("{a:?}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            format!("enabled = {}", d.enabled.unwrap_or(true)),
                        ];
                        if let Some(t) = d.timeout {
                            rows.push(format!("timeout_secs = {t}"));
                        }
                        for row in rows {
                            lines.push(widgets::colored(
                                &wrap::truncate(&row, w.saturating_sub(2)),
                                theme.code_fg,
                                theme,
                            ));
                        }
                        lines.extend(self.env_rows(w, theme));
                        if d.was.is_some() {
                            lines.push(widgets::note("saving reconnects it", theme));
                        }
                    }
                }
                if let Some(e) = &self.error {
                    lines.push(widgets::blank(theme));
                    lines.push(widgets::colored(&format!("✕ {e}"), theme.error, theme));
                }
            }
        }
        Body {
            lines,
            scroll: None,
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        match self.pane.clone() {
            Pane::Home => {
                let n = Self::home_len(view);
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
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if self.selected == 0 {
                            self.pane = Pane::Inbound;
                            self.selected = 0;
                            return Outcome::Stay;
                        }
                        let names = Self::server_names(view);
                        if let Some(name) = names.get(self.selected - 1) {
                            // A trusted project's server is its file's:
                            // turned off here it would be back next start.
                            if Self::is_project(view, name) {
                                view.error(ryter_app::wording::PROJECT_SERVER_KEPT);
                                return Outcome::Stay;
                            }
                            if let Some(s) = view.mcp_servers.get_mut(name) {
                                s.enabled = !s.enabled;
                            }
                            return Outcome::Act(Action::SaveMcp);
                        }
                        self.draft = Draft::default();
                        self.enter_step(view, Step::Name);
                        Outcome::Stay
                    }
                    // On a server's row, that server alone; elsewhere, all.
                    KeyCode::Char('r') => match self
                        .selected
                        .checked_sub(1)
                        .and_then(|i| Self::server_names(view).get(i).cloned())
                    {
                        Some(name) => Outcome::Act(Action::ReconnectMcp(name)),
                        None => Outcome::Act(Action::SaveMcp),
                    },
                    // Edit the server on this row: the wizard, filled in.
                    KeyCode::Char('e') => {
                        if let Some(name) = self
                            .selected
                            .checked_sub(1)
                            .and_then(|i| Self::server_names(view).get(i).cloned())
                        {
                            if Self::is_project(view, &name) {
                                view.error(ryter_app::wording::PROJECT_SERVER_KEPT);
                            } else if let Some(server) = view.mcp_servers.get(&name) {
                                self.draft = Draft::of(&name, server);
                                self.enter_step(view, Step::Name);
                            }
                        }
                        Outcome::Stay
                    }
                    KeyCode::Char('d') => {
                        let names = Self::server_names(view);
                        if self.selected >= 1 {
                            if let Some(name) = names.get(self.selected - 1) {
                                if Self::is_project(view, name) {
                                    view.error(ryter_app::wording::PROJECT_SERVER_KEPT);
                                } else {
                                    self.pane = Pane::ConfirmRemove(name.clone());
                                    view.composer.clear();
                                }
                            }
                        }
                        Outcome::Stay
                    }
                    _ => Outcome::Stay,
                }
            }
            // The one question's keys: Enter yes, n (or Esc) no.
            Pane::ConfirmRemove(name) => match key.code {
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.pane = Pane::Home;
                    Outcome::Stay
                }
                KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                    view.mcp_servers.remove(&name);
                    view.mcp_status.remove(&name);
                    self.pane = Pane::Home;
                    self.selected = 0;
                    Outcome::Act(Action::SaveMcp)
                }
                _ => Outcome::Stay,
            },
            Pane::Inbound => match key.code {
                KeyCode::Esc => {
                    self.pane = Pane::Home;
                    self.selected = 0;
                    view.mcp_reveal = None;
                    Outcome::Stay
                }
                KeyCode::Up => {
                    self.selected = super::step(self.selected, -1, Self::INBOUND_LEN);
                    Outcome::Stay
                }
                KeyCode::Down => {
                    self.selected = super::step(self.selected, 1, Self::INBOUND_LEN);
                    Outcome::Stay
                }
                KeyCode::Char('v') => {
                    view.mcp_reveal = if view.mcp_reveal.is_some() {
                        None
                    } else {
                        Some("default".into())
                    };
                    Outcome::Stay
                }
                KeyCode::Enter | KeyCode::Char(' ') => match self.selected {
                    0 => {
                        view.mcp_inbound = !view.mcp_inbound;
                        Outcome::Act(Action::SaveMcp)
                    }
                    1 => {
                        view.system(format!("mcp stdio: {STDIO_CMD}"));
                        Outcome::Act(Action::CopyText(STDIO_CMD.into()))
                    }
                    2 => {
                        let uri = unix_uri(view).unwrap_or_else(|| {
                            "unix socket not listening (restart with inbound on)".into()
                        });
                        view.system(uri);
                        Outcome::Stay
                    }
                    3 => {
                        if view.mcp_bind.is_some() {
                            view.mcp_bind = None;
                            Outcome::Act(Action::SaveMcp)
                        } else {
                            view.mcp_bind = Some("127.0.0.1:8765".into());
                            // TCP listens at each start only with inbound on.
                            if !view.mcp_inbound {
                                view.mcp_inbound = true;
                                view.system("inbound MCP is on too: TCP needs it at each start");
                            }
                            if view.mcp_tokens.is_empty() {
                                view.mcp_tokens
                                    .push(("default".into(), ryter_core::new_inbound_token()));
                                view.mcp_reveal = Some("default".into());
                            }
                            Outcome::Act(Action::McpListenTcp)
                        }
                    }
                    4 => Outcome::Act(Action::McpRotateToken),
                    _ => {
                        view.system(CLIENT_SNIPPET);
                        Outcome::Act(Action::CopyText(CLIENT_SNIPPET.into()))
                    }
                },
                _ => Outcome::Stay,
            },
            Pane::Add(step) => self.add_key(step, key, view),
        }
    }

    fn on_event(&mut self, ev: &AgentEvent, view: &mut View) {
        if let AgentEvent::McpStatus { servers } = ev {
            view.take_mcp_status(servers);
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}
