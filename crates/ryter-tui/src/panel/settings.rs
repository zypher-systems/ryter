//! `/settings` — grouped settings form (`R-POP-47..50`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ryter_core::UiConfig;

use super::widgets::{Field, Form, Kind};
use super::wrap;
use super::{Body, Outcome, Panel};
use crate::action::Action;
use crate::theme::Theme;
use crate::view::View;

/// Settings form.
#[derive(Debug, Clone)]
pub struct Settings {
    form: Form,
    /// Editing the focused text/number field via the composer.
    editing: bool,
    /// `Esc` with edits asks first (`R-POP-50`).
    confirm_discard: bool,
    /// The scout's connection and model as the form has them: chosen in
    /// the scout picker, saved with the rest.
    scout: (Option<String>, Option<String>),
}

fn origin<T: PartialEq>(cur: &T, default: &T) -> &'static str {
    if cur == default { "default" } else { "set" }
}

#[allow(clippy::too_many_arguments)]
fn num(
    id: &'static str,
    label: &str,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    int: bool,
    default: f64,
) -> Field {
    Field::new(
        id,
        label,
        Kind::Number {
            value,
            min,
            max,
            step,
            int,
        },
    )
    .origin(origin(&value, &default))
}

fn select(id: &'static str, label: &str, options: &[&str], cur: &str, default: &str) -> Field {
    let idx = options.iter().position(|o| *o == cur).unwrap_or(0);
    Field::new(
        id,
        label,
        Kind::Select {
            options: options.iter().map(|s| (*s).to_string()).collect(),
            idx,
        },
    )
    .origin(origin(&cur, &default))
}

/// The network group's header: what an empty row means.
const NETWORK_HEADER: &str = "network · empty proxy: HTTPS_PROXY's · none: no proxy";

/// A `[network]` row: empty is none set.
fn net_text(id: &'static str, label: &str, value: Option<&str>) -> Field {
    Field::new(id, label, Kind::Text(value.unwrap_or_default().to_string()))
        .origin(if value.is_some() { "set" } else { "default" })
}

/// What a value of `start in` means, in a line.
fn start_hat_note(value: &str) -> &'static str {
    match value {
        "build" => "straight to work",
        "last" => "the mode this project closed in",
        "plan" => "read and propose first",
        _ => "plans and builds on its own",
    }
}

/// The scout's model row, in words.
fn scout_text(connection: Option<&str>, model: Option<&str>) -> String {
    ryter_app::SidecarSettings {
        scout_connection: connection.map(str::to_string),
        scout_model: model.map(str::to_string),
        ..ryter_app::SidecarSettings::from_config(&ryter_core::config::Config::default())
    }
    .scout_label()
}

impl Settings {
    /// Build from the live view.
    pub fn new(view: &View) -> Self {
        let d = UiConfig::default();
        let sd = ryter_app::SidecarSettings::from_config(&ryter_core::config::Config::default());
        let sc = &view.sidecar;
        let efforts: Vec<&str> = ryter_app::sidecar_settings::EFFORTS.to_vec();
        let mut theme_opts: Vec<&str> = view.theme_names.iter().map(String::as_str).collect();
        if theme_opts.is_empty() {
            theme_opts = vec!["dark"];
        }
        let fields = vec![
            Field::new("g_startup", "startup", Kind::Header),
            select(
                "start_hat",
                "start in",
                ryter_core::role::START_HATS,
                &view.ui.start_hat,
                &d.start_hat,
            ),
            Field::new("g_turns", "turns", Kind::Header),
            num(
                "rounds",
                "rounds a turn (0 = off)",
                f64::from(view.rounds),
                0.0,
                100_000.0,
                10.0,
                true,
                150.0,
            ),
            num(
                "check_rounds",
                "check rounds (0 = off)",
                f64::from(sc.check_rounds),
                0.0,
                f64::from(ryter_app::sidecar_settings::MAX_ROUNDS),
                1.0,
                true,
                f64::from(sd.check_rounds),
            ),
            num(
                "map_chars",
                "map chars (0 = off)",
                sc.map_chars as f64,
                0.0,
                ryter_app::sidecar_settings::MAX_MAP_CHARS as f64,
                1000.0,
                true,
                sd.map_chars as f64,
            ),
            // How much a session keeps of whole tool outputs (0.80.0); 0
            // saves none.
            num(
                "saved_output_mb",
                ryter_app::sidecar_settings::SAVED_OUTPUT_ROW,
                sc.saved_output_mb as f64,
                0.0,
                ryter_app::sidecar_settings::MAX_SAVED_OUTPUT_MB as f64,
                256.0,
                true,
                sd.saved_output_mb as f64,
            ),
            Field::new("g_reasoning", "reasoning effort", Kind::Header),
            select("effort_plan", "plan", &efforts, sc.effort("plan"), "auto"),
            select(
                "effort_build",
                "build",
                &efforts,
                sc.effort("build"),
                "auto",
            ),
            Field::new("g_scout", "scout", Kind::Header),
            Field::new(
                "scout_model",
                "model",
                Kind::Text(scout_text(
                    sc.scout_connection.as_deref(),
                    sc.scout_model.as_deref(),
                )),
            )
            .origin(
                if sc.scout_connection.is_none() && sc.scout_model.is_none() {
                    "default"
                } else {
                    "set"
                },
            ),
            num(
                "scout_rounds",
                "rounds a question",
                f64::from(sc.scout_rounds),
                1.0,
                f64::from(ryter_app::sidecar_settings::MAX_ROUNDS),
                1.0,
                true,
                f64::from(sd.scout_rounds),
            ),
            Field::new("g_tools", "tools", Kind::Header),
            select(
                "perm",
                "permission mode",
                &["ask", "always", "yolo"],
                &view.perm_mode,
                "ask",
            ),
            Field::new("web", "web tools", Kind::Toggle(view.web))
                .origin(origin(&view.web, &false)),
            Field::new("claude", "read ~/.claude files", Kind::Toggle(view.claude))
                .origin(origin(&view.claude, &true)),
            // Masking secret values in what the tools return (0.80.0): on
            // unless the user turns it off; saved to settings.toml.
            Field::new(
                "redact",
                ryter_app::sidecar_settings::REDACT_ROW,
                Kind::Toggle(sc.redact),
            )
            .origin(origin(&sc.redact, &sd.redact)),
            // The Chromium view_page runs; empty, the first on PATH.
            net_text("browser", "browser", sc.browser.as_deref()),
            // `.ryterignore` narrows what the model is shown; it keeps
            // nothing from it, and the header says so.
            Field::new(
                "g_ignore",
                format!("ignore files · {}", ryter_core::ryterignore::NOT_A_BOUNDARY),
                Kind::Header,
            ),
            Field::new(
                "ryterignore",
                ryter_core::ryterignore::RYTERIGNORE,
                Kind::Toggle(sc.ryterignore),
            )
            .origin(origin(&sc.ryterignore, &sd.ryterignore)),
            Field::new(
                "other_ignores",
                ".aider/.cursorignore",
                Kind::Toggle(sc.other_ignores),
            )
            .origin(origin(&sc.other_ignores, &sd.other_ignores)),
            Field::new("g_sandbox", "sandbox", Kind::Header),
            select(
                "sandbox",
                "profile",
                &["off", "workspace", "read-only"],
                &view.sandbox_profile,
                "off",
            ),
            Field::new("g_mcp", "mcp", Kind::Header),
            Field::new("inbound", "inbound", Kind::Toggle(view.mcp_inbound))
                .origin(origin(&view.mcp_inbound, &true)),
            Field::new(
                "bind",
                "bind address",
                Kind::Text(view.mcp_bind.clone().unwrap_or_default()),
            )
            .origin(if view.mcp_bind.is_none() {
                "default"
            } else {
                "config"
            }),
            Field::new("g_update", "updates", Kind::Header),
            select(
                "update",
                "on launch",
                &["install", "notify", "off"],
                view.update_mode.as_str(),
                ryter_core::config::UpdateMode::default().as_str(),
            ),
            select(
                "update_window",
                "add the window",
                &["auto", "never"],
                view.update_window.as_str(),
                ryter_core::config::WindowChoice::default().as_str(),
            ),
            // A company network's CA and proxy, for every request Ryter
            // makes; the header says what empty means.
            Field::new("g_network", NETWORK_HEADER, Kind::Header),
            net_text("ca_file", "CA file", sc.ca_file.as_deref()),
            net_text("proxy", "proxy", sc.proxy.as_deref()),
            net_text("no_proxy", "no proxy", sc.no_proxy.as_deref()),
            Field::new("g_ui", "ui", Kind::Header),
            select("theme", "theme", &theme_opts, &view.theme_name, &d.theme),
            select(
                "colors",
                "colors",
                &ryter_app::sidecar_settings::COLORS,
                &sc.colors,
                &sd.colors,
            ),
            // What names a session (0.76.0): saved to settings.toml.
            select(
                "session_titles",
                ryter_app::sidecar_settings::SESSION_TITLES_ROW,
                &ryter_app::sidecar_settings::SESSION_TITLES,
                &sc.session_titles,
                &sd.session_titles,
            ),
            Field::new("username", "username", Kind::Text(view.ui.username.clone()))
                .origin(origin(&view.ui.username, &d.username)),
            select(
                "reasoning",
                "reasoning",
                &["collapsed", "expanded", "off"],
                &view.ui.reasoning,
                &d.reasoning,
            ),
            Field::new("mouse", "mouse", Kind::Toggle(view.ui.mouse))
                .origin(origin(&view.ui.mouse, &d.mouse)),
            Field::new("panel", "sidebar", Kind::Toggle(view.ui.panel))
                .origin(origin(&view.ui.panel, &d.panel)),
            Field::new("bell", "bell on a question", Kind::Toggle(view.ui.bell))
                .origin(origin(&view.ui.bell, &d.bell)),
            // Desktop notifications (0.78.0): off until the user turns
            // them on; saved to settings.toml.
            select(
                "notify",
                ryter_app::notify::NOTIFY_ROW,
                &ryter_app::notify::LEVELS,
                &sc.notify,
                &sd.notify,
            ),
            Field::new(
                "notify_unfocused_only",
                ryter_app::notify::UNFOCUSED_ROW,
                Kind::Toggle(sc.notify_unfocused_only),
            )
            .origin(origin(&sc.notify_unfocused_only, &sd.notify_unfocused_only)),
            Field::new(
                "nerd_font",
                "nerd font icons",
                Kind::Toggle(view.ui.nerd_font),
            )
            .origin(origin(&view.ui.nerd_font, &d.nerd_font)),
            select(
                "caps",
                "round chip ends",
                &["auto", "round", "square"],
                &view.ui.caps,
                &d.caps,
            ),
            Field::new("timestamps", "timestamps", Kind::Toggle(view.ui.timestamps))
                .origin(origin(&view.ui.timestamps, &d.timestamps)),
            Field::new(
                "line_numbers",
                "line numbers",
                Kind::Toggle(view.ui.line_numbers),
            )
            .origin(origin(&view.ui.line_numbers, &d.line_numbers)),
            Field::new(
                "open_pages",
                "pages in browser",
                Kind::Toggle(view.ui.open_pages),
            )
            .origin(origin(&view.ui.open_pages, &d.open_pages)),
            // The prompt cache (0.77.0): saved to settings.toml. Keeping
            // it warm is off until the user turns it on: each ping is spend.
            Field::new("g_cache", "prompt cache", Kind::Header),
            select(
                "cache_ttl",
                ryter_app::sidecar_settings::CACHE_TTL_ROW,
                &ryter_app::sidecar_settings::CACHE_TTLS,
                &sc.cache_ttl,
                &sd.cache_ttl,
            ),
            Field::new(
                "keep_warm",
                ryter_app::sidecar_settings::KEEP_WARM_ROW,
                Kind::Toggle(sc.keep_warm),
            )
            .origin(origin(&sc.keep_warm, &sd.keep_warm)),
            // The diagnostic log (0.68.0): ~/.ryter/logs, never sent.
            Field::new("g_diag", "diagnostics · never sent", Kind::Header),
            select(
                "log_level",
                "log level",
                &ryter_core::diag::LEVELS,
                &sc.log_level,
                &sd.log_level,
            ),
        ];
        Self {
            form: Form::new(fields),
            editing: false,
            confirm_discard: false,
            scout: (sc.scout_connection.clone(), sc.scout_model.clone()),
        }
    }

    /// Copy form values back into the view (the loop persists).
    fn apply(&self, view: &mut View) {
        let f = &self.form;
        let number = |id: &str| -> Option<f64> {
            match f.get(id).map(|x| &x.kind) {
                Some(Kind::Number { value, .. }) => Some(*value),
                _ => None,
            }
        };
        let toggle = |id: &str| -> Option<bool> {
            match f.get(id).map(|x| &x.kind) {
                Some(Kind::Toggle(b)) => Some(*b),
                _ => None,
            }
        };
        let text = |id: &str| -> Option<String> {
            match f.get(id).map(|x| &x.kind) {
                Some(Kind::Text(s)) => Some(s.clone()),
                _ => None,
            }
        };
        let sel = |id: &str| -> Option<String> { f.get(id).map(Field::value_text) };
        if let Some(v) = number("rounds") {
            let v = v.max(0.0) as u32;
            if v != view.rounds {
                // The user's own number: it is theirs to keep.
                view.rounds_from_flag = false;
            }
            view.rounds = v;
        }
        if let Some(v) = sel("perm") {
            view.perm_mode = v;
        }
        if let Some(v) = toggle("web") {
            view.web = v;
        }
        if let Some(v) = toggle("claude") {
            view.claude = v;
        }
        if let Some(v) = sel("sandbox") {
            view.sandbox_profile = v;
        }
        if let Some(v) = toggle("inbound") {
            view.mcp_inbound = v;
        }
        if let Some(v) = text("bind") {
            view.mcp_bind = (!v.trim().is_empty()).then(|| v.trim().to_string());
        }
        if let Some(v) = sel("update").and_then(|v| ryter_core::config::UpdateMode::parse(&v)) {
            view.update_mode = v;
        }
        if let Some(v) =
            sel("update_window").and_then(|v| ryter_core::config::WindowChoice::parse(&v))
        {
            view.update_window = v;
        }
        if let Some(v) = sel("theme") {
            view.ui.theme = v;
        }
        if let Some(v) = text("username") {
            view.ui.username = v;
        }
        if let Some(v) = sel("reasoning") {
            view.ui.reasoning = v;
        }
        if let Some(v) = toggle("mouse") {
            view.ui.mouse = v;
        }
        if let Some(v) = toggle("panel") {
            view.ui.panel = v;
        }
        if let Some(v) = toggle("bell") {
            view.ui.bell = v;
        }
        if let Some(v) = toggle("nerd_font") {
            view.ui.nerd_font = v;
        }
        if let Some(v) = sel("caps") {
            view.ui.caps = v;
        }
        if let Some(v) = sel("start_hat") {
            view.ui.start_hat = v;
        }
        if let Some(v) = toggle("timestamps") {
            view.ui.timestamps = v;
        }
        if let Some(v) = toggle("line_numbers") {
            view.ui.line_numbers = v;
        }
        if let Some(v) = toggle("open_pages") {
            view.ui.open_pages = v;
        }
        let sc = &mut view.sidecar;
        if let Some(v) = number("check_rounds") {
            sc.check_rounds = v.max(0.0) as u32;
        }
        if let Some(v) = number("map_chars") {
            sc.map_chars = v.max(0.0) as usize;
        }
        if let Some(v) = number("saved_output_mb") {
            sc.saved_output_mb = v.max(0.0) as u64;
        }
        for (id, mode) in [("effort_plan", "plan"), ("effort_build", "build")] {
            if let Some(v) = sel(id) {
                sc.reasoning_effort.insert(mode.to_string(), v);
            }
        }
        (sc.scout_connection, sc.scout_model) = self.scout.clone();
        if let Some(v) = number("scout_rounds") {
            sc.scout_rounds = v.max(1.0) as u32;
        }
        if let Some(v) = sel("colors") {
            sc.colors = v;
        }
        if let Some(v) = toggle("ryterignore") {
            sc.ryterignore = v;
        }
        if let Some(v) = toggle("other_ignores") {
            sc.other_ignores = v;
        }
        if let Some(v) = sel("log_level") {
            sc.log_level = v;
        }
        if let Some(v) = sel("session_titles") {
            sc.session_titles = v;
        }
        if let Some(v) = sel("cache_ttl") {
            sc.cache_ttl = v;
        }
        if let Some(v) = toggle("keep_warm") {
            sc.keep_warm = v;
        }
        if let Some(v) = sel("notify") {
            sc.notify = v;
        }
        if let Some(v) = toggle("notify_unfocused_only") {
            sc.notify_unfocused_only = v;
        }
        if let Some(v) = toggle("redact") {
            sc.redact = v;
        }
        // Checked and tidied when saved (ryter_app::sidecar_settings): an
        // empty row is none set.
        let set = |v: String| (!v.trim().is_empty()).then_some(v);
        if let Some(v) = text("ca_file") {
            sc.ca_file = set(v);
        }
        if let Some(v) = text("proxy") {
            sc.proxy = set(v);
        }
        if let Some(v) = text("no_proxy") {
            sc.no_proxy = set(v);
        }
        if let Some(v) = text("browser") {
            sc.browser = set(v);
        }
    }
}

impl Settings {
    /// The row field `index` is drawn on, as [`Form::render`] lays them out:
    /// a header takes a blank row above it (but for the first), and an
    /// error takes a row under its field.
    fn row_of(&self, index: usize) -> usize {
        let before: usize = self
            .form
            .fields
            .iter()
            .take(index)
            .enumerate()
            .map(|(i, f)| match f.kind {
                Kind::Header => 1 + usize::from(i > 0),
                _ => 1 + usize::from(f.error.is_some()),
            })
            .sum();
        // The field's own blank row, when it is a header.
        let own = self
            .form
            .fields
            .get(index)
            .is_some_and(|f| matches!(f.kind, Kind::Header) && index > 0);
        before + usize::from(own)
    }
}

/// What each sandbox profile lets the model's commands reach, side by side,
/// with the chosen one picked out. The facts are `ryter_core::sandbox`'s:
/// its module documentation lists what a profile grants.
///
/// `off` keeps your keys by rule only: Ryter refuses to read them, and
/// nothing stops a command that tries. Under the other two the system
/// refuses.
const SANDBOX_ROWS: &[(&str, [&str; 3])] = &[
    ("project files", ["read, write", "read, write", "read"]),
    ("rest of home", ["read, write", "no", "no"]),
    ("your tools", ["yes", "yes", "yes"]),
    ("your keys", ["rule only †", "never", "never"]),
    ("/tmp", ["read, write", "read, write", "read, write"]),
    ("network", ["yes", "yes", "yes"]),
    ("unix sockets", ["yes", "no *", "no *"]),
    ("docker", ["yes", "tcp:// only *", "tcp:// only *"]),
];

/// When each profile is the one to use, in two short lines.
const SANDBOX_WHEN: [[&str; 2]; 3] = [
    ["you watch", "each step"],
    ["tools run", "unasked"],
    ["you only want", "a review"],
];

const SANDBOX_PROFILES: [&str; 3] = ["off", "workspace", "read-only"];

fn sandbox_table(chosen: &str, width: usize, theme: Theme) -> Vec<Line<'static>> {
    const LABEL: usize = 16;
    const COL: usize = 14;
    let picked = SANDBOX_PROFILES.iter().position(|p| *p == chosen);
    let dim = theme.panel_muted();
    let plain = theme.panel();
    let strong = Style::default()
        .fg(theme.accent)
        .bg(theme.panel_bg)
        .add_modifier(Modifier::BOLD);
    let cell_style = |col: usize| if picked == Some(col) { strong } else { plain };
    let row = |label: &str, cells: [String; 3], head: bool| -> Line<'static> {
        let mut spans = vec![Span::styled(
            format!(" {}", wrap::pad_right(label, LABEL)),
            dim,
        )];
        for (i, cell) in cells.into_iter().enumerate() {
            let style = if head && picked != Some(i) {
                dim
            } else {
                cell_style(i)
            };
            spans.push(Span::styled(wrap::pad_right(&cell, COL), style));
        }
        Line::from(spans)
    };
    let note = |text: &str| -> Vec<Line<'static>> {
        wrap::wrap_plain(text, width.saturating_sub(2))
            .into_iter()
            .map(|l| Line::from(Span::styled(format!(" {l}"), dim)))
            .collect()
    };
    let blank = || Line::from(Span::styled("", plain));
    let mut out = vec![blank()];
    // The chosen profile's name stands out: capitals, as well as colour,
    // for a terminal with none.
    let names: [String; 3] = std::array::from_fn(|i| {
        if picked == Some(i) {
            SANDBOX_PROFILES[i].to_ascii_uppercase()
        } else {
            SANDBOX_PROFILES[i].to_string()
        }
    });
    out.push(row("", names, true));
    for (label, cells) in SANDBOX_ROWS {
        out.push(row(label, cells.map(str::to_string), false));
    }
    out.push(blank());
    for line in 0..2 {
        let label = if line == 0 { "use it when" } else { "" };
        out.push(row(
            label,
            std::array::from_fn(|i| SANDBOX_WHEN[i][line].to_string()),
            false,
        ));
    }
    out.push(blank());
    out.extend(note(
        "* no Unix sockets, where the system allows (/doctor says): a service already \
         running (systemd --user, tmux, an agent, docker's socket) can't be asked. Docker on \
         tcp:// can, and reaches the whole machine. Rootless podman can't run under \
         workspace or read-only.",
    ));
    out.extend(note(
        "† Ryter refuses to read your keys, but nothing stops a command that tries.",
    ));
    // The same words on every system: the panel is drawn the same everywhere.
    out.extend(note(
        "workspace and read-only need Linux, and apply the next time Ryter starts.",
    ));
    out.push(blank());
    out
}

impl Panel for Settings {
    fn kind(&self) -> &'static str {
        "settings"
    }

    fn title(&self, _view: &View) -> String {
        "settings".into()
    }

    fn status(&self, _view: &View) -> String {
        if self.form.dirty {
            "unsaved".into()
        } else {
            String::new()
        }
    }

    fn legend(&self, _view: &View) -> String {
        if self.confirm_discard {
            "⏎ save · n discard · esc keep editing".into()
        } else if self.editing {
            "type · enter apply · esc cancel".into()
        } else {
            "↑↓ move · space/←→ change · enter edit · esc done".into()
        }
    }

    fn input(&self, _view: &View) -> Option<String> {
        self.editing.then(|| {
            self.form
                .current()
                .map(|f| f.label.clone())
                .unwrap_or_else(|| "value".into())
        })
    }

    /// A field is edited from what it holds, not from nothing.
    fn prefill(&self, _view: &View) -> Option<String> {
        self.editing
            .then(|| self.form.current().map(Field::value_text))
            .flatten()
    }

    fn size(&self, _view: &View) -> (u16, u16) {
        (super::MEDIUM, 26)
    }

    fn render(&self, _view: &View, width: u16, height: u16, theme: Theme) -> Body {
        let mut rows = self.form.render(usize::from(width), theme, true);
        // What a field's value means, in a line under it; and under the
        // sandbox field, the profiles compared.
        let note = |text: &str| {
            vec![ratatui::text::Line::from(ratatui::text::Span::styled(
                format!("    {text}"),
                theme.panel_muted(),
            ))]
        };
        let at = |id: &str| self.form.fields.iter().position(|f| f.id == id);
        let mut inserts: Vec<(usize, Vec<ratatui::text::Line<'static>>)> = Vec::new();
        if let Some(i) = at("start_hat") {
            inserts.push((i, note(start_hat_note(&self.form.fields[i].value_text()))));
        }
        let sandbox = at("sandbox");
        if let Some(i) = sandbox {
            let chosen = self.form.fields[i].value_text();
            inserts.push((i, sandbox_table(&chosen, usize::from(width), theme)));
        }
        if let Some(i) = at("session_titles") {
            inserts.push((
                i,
                note(ryter_app::sidecar_settings::session_titles_note(
                    &self.form.fields[i].value_text(),
                )),
            ));
        }
        // A longer note, wrapped to the panel.
        let notes = |text: &str| -> Vec<ratatui::text::Line<'static>> {
            wrap::wrap_plain(text, usize::from(width).saturating_sub(6))
                .into_iter()
                .flat_map(|l| note(&l))
                .collect()
        };
        if let Some(i) = at("cache_ttl") {
            inserts.push((
                i,
                notes(ryter_app::sidecar_settings::cache_ttl_note(
                    &self.form.fields[i].value_text(),
                )),
            ));
        }
        if let Some(i) = at("keep_warm") {
            let on = matches!(self.form.fields[i].kind, Kind::Toggle(true));
            inserts.push((i, notes(&ryter_app::sidecar_settings::keep_warm_note(on))));
        }
        if let Some(i) = at("notify") {
            inserts.push((
                i,
                notes(ryter_app::notify::level_note(
                    &self.form.fields[i].value_text(),
                )),
            ));
        }
        if let Some(i) = at("notify_unfocused_only") {
            let on = matches!(self.form.fields[i].kind, Kind::Toggle(true));
            inserts.push((i, notes(ryter_app::notify::unfocused_note(on))));
        }
        if let Some(i) = at("redact") {
            let on = matches!(self.form.fields[i].kind, Kind::Toggle(true));
            inserts.push((i, notes(ryter_app::sidecar_settings::redact_note(on))));
        }
        if let Some(i) = at("saved_output_mb") {
            let on = self.form.fields[i].value_text() != "0";
            inserts.push((i, notes(ryter_app::sidecar_settings::saved_output_note(on))));
        }
        inserts.sort_by_key(|(i, _)| *i);
        // Each field given rows, with how many rows were added up to and
        // under it; and the sandbox table's size.
        let mut added: Vec<(usize, usize)> = Vec::new();
        let mut shift = 0;
        let mut table_rows = 0;
        for (i, lines) in inserts {
            let after =
                (self.row_of(i) + 1 + usize::from(self.form.fields[i].error.is_some()) + shift)
                    .min(rows.len());
            let n = lines.len();
            if Some(i) == sandbox {
                table_rows = n;
            }
            rows.splice(after..after, lines);
            shift += n;
            added.push((i, shift));
        }
        // The rows added above field `field`.
        let above = |field: usize| -> usize {
            added
                .iter()
                .rev()
                .find(|(i, _)| *i < field)
                .map_or(0, |(_, s)| *s)
        };
        let total = rows.len();
        let h = usize::from(height).max(1);
        // Keep the selected row visible. On the sandbox field, that is the
        // table under it too: aim at its middle.
        let selected = self.form.selected;
        let mut sel_row = self.row_of(selected) + above(selected);
        if sandbox == Some(selected) {
            sel_row += table_rows.div_ceil(2);
        }
        let mut first = super::window(sel_row, total, h);
        // On a short panel the field itself stays in view, above as much of
        // the table as fits.
        if let Some(i) = sandbox.filter(|i| *i == selected) {
            first = first.min(self.row_of(i) + above(i));
        }
        let mut lines: Vec<_> = rows.into_iter().skip(first).take(h).collect();
        if self.confirm_discard {
            lines = super::widgets::save_prompt(lines, usize::from(width), h, theme);
        }
        Body {
            lines,
            scroll: (total > h).then_some((first, total)),
        }
    }

    fn key(&mut self, key: KeyEvent, view: &mut View) -> Outcome {
        if self.confirm_discard {
            return match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    if self.form.has_errors() {
                        self.confirm_discard = false;
                        return Outcome::Stay;
                    }
                    self.apply(view);
                    self.form.dirty = false;
                    Outcome::CloseAct(Action::SaveSettings)
                }
                KeyCode::Char('n' | 'N') => Outcome::Close,
                KeyCode::Esc => {
                    self.confirm_discard = false;
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        if self.editing {
            return match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    view.composer.clear();
                    Outcome::Stay
                }
                KeyCode::Enter => {
                    let text = view.composer.text().to_string();
                    if self.form.set_from_text(&text) {
                        self.editing = false;
                        view.composer.clear();
                    }
                    Outcome::Stay
                }
                _ => {
                    super::edit_field(&mut view.composer, key);
                    Outcome::Stay
                }
            };
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if self.form.dirty {
                    self.confirm_discard = true;
                    Outcome::Stay
                } else {
                    Outcome::Close
                }
            }
            KeyCode::Char('s') if ctrl => {
                if self.form.has_errors() {
                    return Outcome::Stay;
                }
                self.apply(view);
                self.form.dirty = false;
                Outcome::Act(Action::SaveSettings)
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.form.step(-1);
                Outcome::Stay
            }
            KeyCode::Down | KeyCode::Tab => {
                self.form.step(1);
                Outcome::Stay
            }
            KeyCode::Left => {
                self.form.adjust(-1);
                Outcome::Stay
            }
            KeyCode::Right | KeyCode::Char(' ') => {
                self.form.adjust(1);
                Outcome::Stay
            }
            // The scout's model is picked from the models' list.
            KeyCode::Enter if self.form.current().is_some_and(|f| f.id == "scout_model") => {
                let picker = super::scout::ScoutPicker::new(
                    view,
                    self.scout.0.as_deref(),
                    self.scout.1.as_deref(),
                );
                Outcome::PushAct(Box::new(picker), Action::ListAllModels)
            }
            KeyCode::Enter => {
                match self.form.current().map(|f| &f.kind) {
                    Some(Kind::Toggle(_)) => {
                        self.form.adjust(1);
                    }
                    Some(Kind::Text(s)) => {
                        view.composer.set_text(s);
                        self.editing = true;
                    }
                    Some(Kind::Number { .. }) => {
                        let v = self
                            .form
                            .current()
                            .map(Field::value_text)
                            .unwrap_or_default();
                        view.composer.set_text(&v);
                        self.editing = true;
                    }
                    Some(Kind::Select { .. }) => {
                        self.form.adjust(1);
                    }
                    _ => {}
                }
                Outcome::Stay
            }
            _ => Outcome::Stay,
        }
    }

    fn on_notice(&mut self, n: &super::Notice, _view: &mut View) {
        if let super::Notice::ScoutPicked { connection, model } = n {
            self.scout = (connection.clone(), model.clone());
            if let Some(f) = self.form.get_mut("scout_model") {
                f.kind = Kind::Text(scout_text(connection.as_deref(), model.as_deref()));
                f.origin = if connection.is_none() && model.is_none() {
                    "default"
                } else {
                    "set"
                }
                .into();
            }
            self.form.dirty = true;
        }
    }

    fn box_clone(&self) -> Box<dyn Panel> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View::new("c".into(), "m".into(), "/tmp".into())
    }

    fn rows(s: &Settings, v: &View, width: u16, height: u16) -> Vec<String> {
        s.render(v, width, height, Theme::truecolor_dark())
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|sp| sp.content.as_ref()).collect())
            .collect()
    }

    /// Whether an update adds the window is a row under updates, and saving
    /// the panel carries it to the view (the loop saves it).
    #[test]
    fn the_window_row_is_changed_and_saved() {
        use ryter_core::config::WindowChoice;
        let mut v = view();
        assert_eq!(v.update_window, WindowChoice::Auto);
        let mut s = Settings::new(&v);
        let at = s
            .form
            .fields
            .iter()
            .position(|f| f.id == "update_window")
            .unwrap();
        assert_eq!(s.form.fields[at - 1].id, "update", "beside the update row");
        s.form.selected = at;
        let shown = rows(&s, &v, 72, 26).join("\n");
        assert!(shown.contains("add the window"), "{shown}");
        assert!(shown.contains("‹ auto ›"), "{shown}");
        s.form.adjust(1);
        let out = s.key(
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            &mut v,
        );
        assert!(matches!(out, Outcome::Act(Action::SaveSettings)));
        assert_eq!(v.update_window, WindowChoice::Never);
        // And it opens on what was saved.
        let s = Settings::new(&v);
        assert_eq!(s.form.fields[at].value_text(), "never");
    }

    fn ctrl_s() -> KeyEvent {
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)
    }

    /// The network rows are typed in like any text row, and a save carries
    /// them to the view, for the check and save both screens share.
    #[test]
    fn the_network_rows_are_typed_and_saved() {
        let mut v = view();
        let mut s = Settings::new(&v);
        let shown = rows(&s, &v, 72, 90).join("\n");
        for want in ["NETWORK", "CA file", "proxy", "no proxy"] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        let enter = || KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for (id, typed) in [
            ("ca_file", "~/corp-ca.pem"),
            ("proxy", "proxy.corp:3128"),
            ("no_proxy", "localhost, .corp"),
        ] {
            s.form.selected = at(&s, id);
            s.key(enter(), &mut v);
            v.composer.set_text(typed);
            s.key(enter(), &mut v);
            assert_eq!(s.form.fields[at(&s, id)].value_text(), typed, "{id}");
        }
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        let sc = &v.sidecar;
        assert_eq!(sc.ca_file.as_deref(), Some("~/corp-ca.pem"));
        assert_eq!(sc.proxy.as_deref(), Some("proxy.corp:3128"));
        // What the save makes of them (the CA file is checked only when
        // saved, so it is left out here).
        let cfg = ryter_core::config::Config::default();
        let mut only_proxy = sc.clone();
        only_proxy.ca_file = None;
        let checked = only_proxy.checked(&cfg).unwrap();
        assert_eq!(checked.proxy.as_deref(), Some("http://proxy.corp:3128"));
        assert_eq!(checked.no_proxy.as_deref(), Some("localhost,.corp"));
        // Emptied, a row is none set.
        s.form.selected = at(&s, "proxy");
        s.key(enter(), &mut v);
        v.composer.set_text("");
        s.key(enter(), &mut v);
        s.key(ctrl_s(), &mut v);
        assert_eq!(v.sidecar.proxy, None);
    }

    /// The browser view_page runs is a text row of the tools group, and a
    /// save carries it to the view; emptied, it is the one on PATH.
    #[test]
    fn the_browser_row_is_typed_and_saved() {
        let mut v = view();
        let mut s = Settings::new(&v);
        let enter = || KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        s.form.selected = at(&s, "browser");
        s.key(enter(), &mut v);
        v.composer.set_text("/opt/chromium/chrome");
        s.key(enter(), &mut v);
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert_eq!(v.sidecar.browser.as_deref(), Some("/opt/chromium/chrome"));
        s.form.selected = at(&s, "browser");
        s.key(enter(), &mut v);
        v.composer.set_text("");
        s.key(enter(), &mut v);
        s.key(ctrl_s(), &mut v);
        assert_eq!(v.sidecar.browser, None);
    }

    /// `notify` (0.78.0): off by default, with what each level does under
    /// it in the window's words, and "only when unfocused" beside it, both
    /// saved through the sidecar (settings.toml).
    #[test]
    fn the_notify_rows_are_changed_and_saved() {
        use ryter_app::notify::{NOTIFY_ROW, UNFOCUSED_ROW, level_note, unfocused_note};
        let mut v = view();
        assert_eq!(v.sidecar.notify, "off");
        assert!(v.sidecar.notify_unfocused_only);
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "notify");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains(NOTIFY_ROW), "{shown}");
        assert!(shown.contains("‹ off ›"), "{shown}");
        assert!(shown.contains(level_note("off")), "{shown}");
        s.form.adjust(1);
        s.form.adjust(1);
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("‹ question+done ›"), "{shown}");
        s.form.selected = at(&s, "notify_unfocused_only");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains(UNFOCUSED_ROW), "{shown}");
        assert!(shown.contains(&unfocused_note(true)[..30]), "{shown}");
        s.key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &mut v,
        );
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert_eq!(v.sidecar.notify, "question+done");
        assert!(!v.sidecar.notify_unfocused_only);
    }

    /// `session titles` (0.76.0): first-message or plan, with what each
    /// does under it in the words the window shows, saved through the
    /// sidecar (settings.toml), and the rows below it still in view.
    #[test]
    fn the_session_titles_row_is_changed_and_saved() {
        use ryter_app::sidecar_settings::{SESSION_TITLES_ROW, session_titles_note};
        let mut v = view();
        assert_eq!(v.sidecar.session_titles, "first-message");
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "session_titles");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains(SESSION_TITLES_ROW), "{shown}");
        assert!(shown.contains("‹ first-message ›"), "{shown}");
        assert!(
            shown.contains(session_titles_note("first-message")),
            "{shown}"
        );
        s.form.adjust(1);
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("‹ plan ›"), "{shown}");
        assert!(shown.contains(session_titles_note("plan")), "{shown}");
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert_eq!(v.sidecar.session_titles, "plan");
        // The last row is reachable, past the notes added above it.
        let mut s = Settings::new(&v);
        assert_eq!(s.form.fields[at(&s, "session_titles")].value_text(), "plan");
        s.form.selected = at(&s, "log_level");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("log level"), "{shown}");
    }

    /// The prompt cache's rows (0.77.0): the TTL, 5m or 1h, and keeping
    /// it warm, off until turned on, each with what it does under it in
    /// the window's words (a ping is spend, shown as cache warm), saved
    /// through the sidecar (settings.toml).
    #[test]
    fn the_cache_rows_are_changed_and_saved() {
        use ryter_app::sidecar_settings::{
            CACHE_TTL_ROW, KEEP_WARM_ROW, cache_ttl_note, keep_warm_note,
        };
        let mut v = view();
        assert_eq!(
            (v.sidecar.cache_ttl.as_str(), v.sidecar.keep_warm),
            ("5m", false)
        );
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "cache_ttl");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("PROMPT CACHE"), "{shown}");
        assert!(shown.contains(CACHE_TTL_ROW), "{shown}");
        assert!(shown.contains("‹ 5m ›"), "{shown}");
        assert!(shown.contains(cache_ttl_note("5m")), "{shown}");
        assert!(shown.contains(KEEP_WARM_ROW), "{shown}");
        assert!(shown.contains(&keep_warm_note(false)), "{shown}");
        s.form.adjust(1);
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("‹ 1h ›"), "{shown}");
        assert!(shown.contains("2× input"), "{shown}");
        s.form.selected = at(&s, "keep_warm");
        s.key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &mut v,
        );
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains("cache warm"), "{shown}");
        assert!(!shown.contains(&keep_warm_note(false)), "{shown}");
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert_eq!(
            (v.sidecar.cache_ttl.as_str(), v.sidecar.keep_warm),
            ("1h", true)
        );
        let s = Settings::new(&v);
        assert_eq!(s.form.fields[at(&s, "cache_ttl")].value_text(), "1h");
        assert!(matches!(
            s.form.fields[at(&s, "keep_warm")].kind,
            Kind::Toggle(true)
        ));
    }

    /// Masking secret values (0.80.0): on by default, with what it does
    /// under it in the window's words, turned off and saved through the
    /// sidecar (settings.toml).
    #[test]
    fn the_masking_row_is_on_by_default_and_saved() {
        use ryter_app::sidecar_settings::{REDACT_ROW, redact_note};
        let mut v = view();
        assert!(v.sidecar.redact);
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "redact");
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains(REDACT_ROW), "{shown}");
        assert!(shown.contains("«secret:NAME»"), "{shown}");
        s.key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &mut v,
        );
        let shown = rows(&s, &v, 90, 26).join("\n");
        assert!(shown.contains(redact_note(false)), "{shown}");
        assert!(
            !shown.contains(redact_note(true).split(';').next().unwrap()),
            "{shown}"
        );
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert!(!v.sidecar.redact);
        let s = Settings::new(&v);
        assert!(matches!(
            s.form.fields[at(&s, "redact")].kind,
            Kind::Toggle(false)
        ));
    }

    /// How much saved output a session keeps (0.80.0): a gigabyte by
    /// default, with what it does under it in the window's words, changed
    /// and saved through the sidecar (settings.toml); 0 says none is kept.
    #[test]
    fn the_saved_output_row_is_a_gigabyte_by_default_and_saved() {
        use ryter_app::sidecar_settings::{SAVED_OUTPUT_ROW, saved_output_note};
        let mut v = view();
        assert_eq!(v.sidecar.saved_output_mb, 1024);
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "saved_output_mb");
        let shown = rows(&s, &v, 90, 40).join("\n");
        assert!(shown.contains(SAVED_OUTPUT_ROW), "{shown}");
        assert!(shown.contains("out/ folder"), "{shown}");
        s.form.adjust(1);
        assert!(matches!(
            s.key(ctrl_s(), &mut v),
            Outcome::Act(Action::SaveSettings)
        ));
        assert_eq!(v.sidecar.saved_output_mb, 1280);
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.toml"), "").unwrap();
        let mut cfg = ryter_core::config::load_at(home.path(), None, false).unwrap();
        ryter_app::sidecar_settings::save(home.path(), &mut cfg, &v.sidecar).unwrap();
        let cfg = ryter_core::config::load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.limits.saved_output_mb, 1280);
        v.sidecar.saved_output_mb = 0;
        let s = Settings::new(&v);
        assert_eq!(s.form.fields[at(&s, "saved_output_mb")].value_text(), "0");
        let shown = rows(&s, &v, 90, 40).join("\n");
        assert!(
            shown.contains(saved_output_note(false).split(';').next().unwrap()),
            "{shown}"
        );
    }

    fn at(s: &Settings, id: &str) -> usize {
        s.form.fields.iter().position(|f| f.id == id).unwrap()
    }

    /// Check rounds, the map's size, each mode's reasoning effort and the
    /// colors are rows of their own, and a save carries them to the view
    /// (the loop saves them through ryter-app). Saved and loaded again,
    /// the panel opens on them.
    #[test]
    fn the_config_only_rows_are_changed_and_saved() {
        let mut v = view();
        let mut s = Settings::new(&v);
        let shown = rows(&s, &v, 72, 80).join("\n");
        for want in [
            "check rounds (0 = off)",
            "map chars (0 = off)",
            "REASONING EFFORT",
            "SCOUT",
            "rounds a question",
            "the calling mode's model",
            "colors",
            "IGNORE FILES · NOT A SECURITY BOUNDARY",
            ".ryterignore",
            ".aider/.cursorignore",
        ] {
            assert!(shown.contains(want), "{want}: {shown}");
        }
        s.form.selected = at(&s, "check_rounds");
        s.form.adjust(1);
        s.form.selected = at(&s, "map_chars");
        s.form.adjust(-1);
        s.form.selected = at(&s, "effort_plan");
        s.form.adjust(1);
        s.form.selected = at(&s, "effort_build");
        s.form.adjust(-1);
        s.form.selected = at(&s, "scout_rounds");
        s.form.adjust(1);
        s.form.selected = at(&s, "colors");
        s.form.adjust(2);
        s.form.selected = at(&s, "ryterignore");
        s.form.adjust(1);
        s.form.selected = at(&s, "other_ignores");
        s.form.adjust(1);
        let out = s.key(ctrl_s(), &mut v);
        assert!(matches!(out, Outcome::Act(Action::SaveSettings)));
        let sc = &v.sidecar;
        assert_eq!(
            (sc.check_rounds, sc.map_chars, sc.scout_rounds),
            (4, 11_000, 13)
        );
        assert_eq!((sc.effort("plan"), sc.effort("build")), ("low", "off"));
        assert_eq!(sc.colors, "256");
        assert_eq!((sc.ryterignore, sc.other_ignores), (false, true));
        // Through the save both screens use, and back from disk.
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.toml"), "").unwrap();
        let mut cfg = ryter_core::config::load_at(home.path(), None, false).unwrap();
        ryter_app::sidecar_settings::save(home.path(), &mut cfg, &v.sidecar).unwrap();
        let cfg = ryter_core::config::load_at(home.path(), None, false).unwrap();
        let mut again = view();
        again.sidecar = ryter_app::SidecarSettings::from_config(&cfg);
        let s = Settings::new(&again);
        for (id, want) in [
            ("check_rounds", "4"),
            ("map_chars", "11000"),
            ("effort_plan", "low"),
            ("effort_build", "off"),
            ("scout_rounds", "13"),
            ("colors", "256"),
            ("ryterignore", "[ off ]"),
            ("other_ignores", "[ on ]"),
        ] {
            assert_eq!(s.form.fields[at(&s, id)].value_text(), want, "{id}");
        }
    }

    /// Enter on the scout's model opens a picker over the models' list and
    /// asks for every keyed connection's models; the row picked comes back
    /// to the form, and a save carries it to the view. The top row goes
    /// back to the calling mode's model.
    #[test]
    fn the_scouts_model_is_picked_from_the_models_list() {
        let mut v = view();
        v.connections = vec![crate::view::ConnRow {
            name: "c".into(),
            kind: "openrouter".into(),
            model: "m".into(),
            has_key: true,
            openrouter: true,
            routing: None,
        }];
        let mut s = Settings::new(&v);
        s.form.selected = at(&s, "scout_model");
        let Outcome::PushAct(mut picker, Action::ListAllModels) =
            s.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut v)
        else {
            panic!("the picker opens and the models are asked for");
        };
        assert_eq!(picker.kind(), "scout");
        let model = |id: &str| ryter_core::ModelInfo {
            id: id.into(),
            context_length: Some(200_000),
            input_per_million: None,
            output_per_million: None,
            cached_per_million: None,
            cache_write_per_million: None,
            connection: Some("c".into()),
            created: None,
            tools: None,
            images: None,
            runtime: None,
            reasoning: None,
        };
        picker.on_notice(
            &super::super::Notice::Models {
                models: vec![model("cheap/reader"), model("big/thinker")],
                covered: vec!["c".into()],
                failed: vec![],
            },
            &mut v,
        );
        let drawn: String = picker
            .render(&v, 72, 12, Theme::truecolor_dark())
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|sp| sp.content.to_string()))
            .collect();
        assert!(drawn.contains("the calling mode's model"), "{drawn}");
        assert!(drawn.contains("cheap/reader"), "{drawn}");
        // An id pasted with a zero-width space isn't offered as typed, and
        // the picker says why.
        v.composer.set_text("cheap/reader:nitro\u{200B}");
        let drawn: String = picker
            .render(&v, 72, 12, Theme::truecolor_dark())
            .lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|sp| sp.content.to_string()))
            .collect();
        assert!(!drawn.contains("use cheap"), "{drawn}");
        assert!(
            drawn.contains("can't use the filter as a model id"),
            "{drawn}"
        );
        v.composer.clear();
        // Filter to the cheap one and take it.
        for c in "cheap".chars() {
            picker.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), &mut v);
        }
        let Outcome::CloseAct(Action::ScoutPicked { connection, model }) =
            picker.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut v)
        else {
            panic!("enter picks the row");
        };
        assert_eq!(
            (connection.as_deref(), model.as_deref()),
            (Some("c"), Some("cheap/reader"))
        );
        s.on_notice(
            &super::super::Notice::ScoutPicked { connection, model },
            &mut v,
        );
        assert!(s.form.dirty);
        let shown = rows(&s, &v, 72, 70).join("\n");
        assert!(shown.contains("c · cheap/reader"), "{shown}");
        s.key(ctrl_s(), &mut v);
        assert_eq!(v.sidecar.scout_connection.as_deref(), Some("c"));
        assert_eq!(v.sidecar.scout_model.as_deref(), Some("cheap/reader"));
        // The top row: back to the calling mode's.
        s.on_notice(
            &super::super::Notice::ScoutPicked {
                connection: None,
                model: None,
            },
            &mut v,
        );
        s.key(ctrl_s(), &mut v);
        assert_eq!(
            (
                v.sidecar.scout_connection.clone(),
                v.sidecar.scout_model.clone()
            ),
            (None, None)
        );
    }

    /// The sandbox profiles are compared under the field that picks one,
    /// with the chosen one picked out, and the table moves with the choice.
    #[test]
    fn sandbox_profiles_are_compared_under_the_field() {
        let mut v = view();
        v.sandbox_profile = "off".into();
        let mut s = Settings::new(&v);
        let at = s
            .form
            .fields
            .iter()
            .position(|f| f.id == "sandbox")
            .unwrap();
        s.form.selected = at;
        let shown = rows(&s, &v, 72, 26);
        let all = shown.join("\n");
        let field = shown.iter().position(|l| l.contains("‹ off ›")).unwrap();
        // The table is right under the field, all of it on screen.
        for (below, want) in [
            (2, "OFF           workspace     read-only"),
            (3, "project files   read, write   read, write   read"),
            (4, "rest of home    read, write   no            no"),
            (5, "your tools      yes           yes           yes"),
            (6, "your keys       rule only †   never         never"),
            (7, "/tmp            read, write   read, write   read, write"),
            (8, "network         yes           yes           yes"),
            (9, "unix sockets    yes           no *          no *"),
            (
                10,
                "docker          yes           tcp:// only * tcp:// only *",
            ),
            (
                12,
                "use it when     you watch     tools run     you only want",
            ),
            (13, "each step     unasked       a review"),
        ] {
            assert!(
                shown[field + below].contains(want),
                "row {below}: {:?}\n{all}",
                shown[field + below]
            );
        }
        assert!(
            all.contains("* no Unix sockets, where the system allows"),
            "{all}"
        );
        assert!(all.contains("† Ryter refuses to read your keys"), "{all}");
        // Choosing another profile moves the mark.
        s.form.adjust(1);
        let all = rows(&s, &v, 72, 26).join("\n");
        assert!(
            all.contains("off           WORKSPACE     read-only"),
            "{all}"
        );
        s.form.adjust(1);
        let all = rows(&s, &v, 72, 26).join("\n");
        assert!(
            all.contains("off           workspace     READ-ONLY"),
            "{all}"
        );
        // Every row fits the panel, and a field below the table is still reached.
        assert!(rows(&s, &v, 72, 26).iter().all(|l| l.chars().count() <= 72));
        // On a short panel the field stays in view above the table.
        s.form.selected = at;
        let short = rows(&s, &v, 72, 12);
        assert!(short[0].contains("‹ read-only ›"), "{short:?}");
        assert!(
            short.iter().any(|l| l.contains("project files")),
            "{short:?}"
        );
        s.form.selected = s
            .form
            .fields
            .iter()
            .position(|f| f.id == "inbound")
            .unwrap();
        let below = rows(&s, &v, 72, 26).join("\n");
        assert!(below.contains("› inbound"), "{below}");
    }
}
