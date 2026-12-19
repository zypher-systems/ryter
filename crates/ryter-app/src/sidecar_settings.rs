//! Settings that were `config.toml`-only until 0.64.0, saved the same way
//! by both screens: the scout (`[scout]`), check rounds
//! (`[limits] check_rounds`), the project map's size (`[map] chars`), each
//! mode's reasoning effort (`[reasoning_effort]`), the terminal's colors
//! (`[ui] colors`), the ignore files read (`[ignore]`, `.ryterignore`) and
//! the network's CA file and proxy (`[network]`, #222), what names a
//! session (`[ui] session_titles`, 0.76.0), and the prompt cache's TTL and
//! keeping it warm (`[cache]`, 0.77.0), and desktop notifications (`[ui]
//! notify` and `notify_unfocused_only`, 0.78.0), and masking secret values
//! (`[security] redact`, 0.80.0), and how much saved output a session
//! keeps (`[limits] saved_output_mb`, 0.80.0).
//!
//! They go to `~/.ryter/settings.toml` with the rest of `/settings`, never
//! to `config.toml`. As for the settings already saved there, the saved
//! value wins over `~/.ryter/config.toml`'s, and a trusted project's own
//! `.ryter/config.toml` wins over both. This is the start of #177: the TUI
//! and the window call [`save`] here instead of each building the change.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use ryter_core::config::{self, Config, HAT_ROLES};

/// Reasoning effort a mode can be set to, in the order both screens list
/// them. `auto` is the mode's own default (plan reasons `high`, build
/// `medium`); `off` sends nothing, so the model decides.
pub const EFFORTS: [&str; 5] = ["auto", "low", "medium", "high", "off"];

/// What `[ui] colors` takes, in the order both screens list them. `mono`
/// draws without color, as `NO_COLOR` does.
pub const COLORS: [&str; 5] = ["auto", "truecolor", "256", "16", "mono"];

/// The most characters the map may be set to from a screen.
pub const MAX_MAP_CHARS: usize = 1_000_000;

/// The most rounds a scout question or the check loop may be set to.
pub const MAX_ROUNDS: u32 = 1_000;

/// Where the TUI changes check rounds, for the notice that says it ran out.
pub const TUI_CHECK_ROUNDS: &str = "/settings → check rounds";

/// Where the window changes check rounds, for the same notice.
pub const WINDOW_CHECK_ROUNDS: &str = "Settings → Session → Check rounds";

/// The settings this module saves, as both screens show them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarSettings {
    /// The connection the scout runs on; `None` is the calling mode's.
    pub scout_connection: Option<String>,
    /// The model the scout runs on; `None` is the calling mode's (or the
    /// scout's connection's default model, when one is named).
    pub scout_model: Option<String>,
    /// Model rounds one scout question may use.
    pub scout_rounds: u32,
    /// Rounds a build turn goes on while the project's check still fails;
    /// `0` ends the turn on the model's word.
    pub check_rounds: u32,
    /// The most characters the project map may run to; `0` leaves it out.
    pub map_chars: usize,
    /// Each mode's reasoning effort (`plan`, `build`), one of [`EFFORTS`].
    pub reasoning_effort: BTreeMap<String, String>,
    /// `[ui] colors`, one of [`COLORS`].
    pub colors: String,
    /// `[ignore] ryterignore`: `.ryterignore` narrows the map, grep, glob
    /// and list_dir. Not a security boundary.
    #[serde(default = "yes")]
    pub ryterignore: bool,
    /// `[ignore] others`: `.aiderignore` and `.cursorignore` do too.
    #[serde(default)]
    pub other_ignores: bool,
    /// `[logs] level`: the diagnostic log in `~/.ryter/logs`, one of
    /// [`ryter_core::diag::LEVELS`]. `off` writes nothing.
    #[serde(default = "log_off")]
    pub log_level: String,
    /// `[network] ca_file`: extra roots to trust; `None` is none.
    #[serde(default)]
    pub ca_file: Option<String>,
    /// `[network] proxy`: `None` is the environment's (`HTTPS_PROXY`),
    /// `none` is no proxy at all.
    #[serde(default)]
    pub proxy: Option<String>,
    /// `[network] no_proxy`: hosts that go direct; `None` is `NO_PROXY`'s.
    #[serde(default)]
    pub no_proxy: Option<String>,
    /// `[browser] path`: the Chromium `view_page` runs; `None` is the
    /// first on `PATH`.
    #[serde(default)]
    pub browser: Option<String>,
    /// `[ui] session_titles` (0.76.0): what names a session, one of
    /// [`SESSION_TITLES`].
    #[serde(default = "first_message")]
    pub session_titles: String,
    /// `[cache] ttl` (0.77.0): one of [`CACHE_TTLS`].
    #[serde(default = "five_minutes")]
    pub cache_ttl: String,
    /// `[cache] keep_warm` (0.77.0): off unless the user turns it on.
    #[serde(default)]
    pub keep_warm: bool,
    /// `[ui] notify` (0.78.0): one of [`crate::notify::LEVELS`]; off
    /// unless the user turns it on.
    #[serde(default = "log_off")]
    pub notify: String,
    /// `[ui] notify_unfocused_only` (0.78.0): on by default.
    #[serde(default = "yes")]
    pub notify_unfocused_only: bool,
    /// `[security] redact` (0.80.0): on by default.
    #[serde(default = "yes")]
    pub redact: bool,
    /// `[limits] saved_output_mb` (0.80.0): the most a session keeps of
    /// whole tool outputs, in megabytes; `0` saves none.
    #[serde(default = "saved_output_mb")]
    pub saved_output_mb: u64,
}

fn saved_output_mb() -> u64 {
    config::DEFAULT_SAVED_OUTPUT_MB
}

/// The most a session's saved output may be set to, in megabytes (a
/// terabyte).
pub const MAX_SAVED_OUTPUT_MB: u64 = 1 << 20;

/// The saved output row's name, the same in both screens.
pub const SAVED_OUTPUT_ROW: &str = "saved output (MB)";

/// What the saved output row does, in the words both screens show beside
/// it: set (`true`) or `0`.
pub fn saved_output_note(on: bool) -> &'static str {
    if on {
        "a cut tool result is kept whole in the session's out/ folder, up to this much a session; \
         past it the oldest go first"
    } else {
        "0: a cut tool result is not kept whole; the model is told to narrow the command"
    }
}

/// The saved output line in `/storage` and the window's Storage: what this
/// project's sessions keep of whole tool outputs, and the budget each
/// session is held to.
pub fn saved_output_storage(bytes: u64, files: usize, mb: u64) -> String {
    let budget = if mb == 0 {
        "none saved (budget 0)".to_string()
    } else {
        format!(
            "at most {} a session, oldest pruned first",
            ryter_core::storage::format_bytes(mb.saturating_mul(1 << 20))
        )
    };
    format!(
        "{files} file{} · {} · {budget}",
        if files == 1 { "" } else { "s" },
        ryter_core::storage::format_bytes(bytes)
    )
}

/// The masking row's name, the same in both screens.
pub const REDACT_ROW: &str = "mask secret values";

/// What the masking row does, on or off, in the words both screens show.
pub fn redact_note(on: bool) -> &'static str {
    if on {
        "secrets in tool output are sent and kept as «secret:NAME»; file edits put the real value back"
    } else {
        "off: secrets in tool output are sent and kept as they are"
    }
}

fn five_minutes() -> String {
    "5m".into()
}

/// What `[cache] ttl` takes, in the order both screens list them.
pub const CACHE_TTLS: [&str; 2] = ryter_core::llm::CacheTtl::WORDS;

/// The cache TTL row's name, the same in both screens.
pub const CACHE_TTL_ROW: &str = "cache TTL";

/// The keep-warm row's name, the same in both screens.
pub const KEEP_WARM_ROW: &str = "keep cache warm";

/// What each [`CACHE_TTLS`] value does, in the words both screens show
/// beside the row.
pub fn cache_ttl_note(value: &str) -> &'static str {
    match value {
        "1h" => {
            "Anthropic keeps the prefix an hour: writing it costs 2× input, not 1.25×; Claude only"
        }
        _ => "Anthropic keeps the prefix five minutes after each use; Claude only",
    }
}

/// What the keep-warm row does, on or off, in the words both screens show.
pub fn keep_warm_note(on: bool) -> String {
    if on {
        format!(
            "while idle, a cache read just before the TTL runs out (up to {} in a row); \
             each is spend, shown as cache warm; Claude only",
            ryter_core::warm::PINGS
        )
    } else {
        "off: an idle session's cache runs out".into()
    }
}

fn first_message() -> String {
    "first-message".into()
}

/// What `[ui] session_titles` takes, in the order both screens list them.
pub const SESSION_TITLES: [&str; 2] = config::SESSION_TITLES;

/// The session titles row's name, the same in both screens.
pub const SESSION_TITLES_ROW: &str = "session titles";

/// What each [`SESSION_TITLES`] value does, in the words both screens show
/// beside the row.
pub fn session_titles_note(value: &str) -> &'static str {
    match value {
        "plan" => "the approved plan's goal, once there is one; a name you give is kept",
        _ => "the first message; a name you give is kept",
    }
}

fn log_off() -> String {
    "off".into()
}

/// Where the TUI sets the network, for the words both screens share.
pub const TUI_NETWORK: &str = "/settings → network";

/// Where the window sets it.
pub const WINDOW_NETWORK: &str = "Settings → Connections → Network";

fn yes() -> bool {
    true
}

/// A mode's effort as the screens name it, from what a config file says:
/// nothing is `auto`; `default`, `none`, `off` and an empty value send
/// nothing (`off`); anything else unknown reads as the mode's default, as
/// [`config::effort_for`] reads it.
/// A screen's effort word as a config file holds it: `off` is `default`,
/// which sends nothing.
fn effort_saved(word: &str) -> &str {
    match word {
        "off" => "default",
        other => other,
    }
}

fn effort_word(v: Option<&String>) -> String {
    let v = v.map(|v| v.trim().to_ascii_lowercase());
    match v.as_deref() {
        None => "auto".into(),
        Some("default" | "none" | "off" | "") => "off".into(),
        Some(v @ ("low" | "medium" | "high")) => v.into(),
        Some(_) => "auto".into(),
    }
}

impl SidecarSettings {
    /// The values in effect in `cfg`, as either screen shows them: a
    /// password in the proxy is `***` ([`Self::checked`] puts the saved
    /// one back when the row comes back as shown).
    pub fn from_config(cfg: &Config) -> Self {
        let mut s = Self::held(cfg);
        s.proxy = s.proxy.as_deref().map(ryter_core::net::shown_proxy);
        s
    }

    /// The values in effect in `cfg`, as they are.
    fn held(cfg: &Config) -> Self {
        let colors = cfg.ui.colors.trim().to_ascii_lowercase();
        let colors = match colors.as_str() {
            "24bit" => "truecolor".to_string(),
            "none" => "mono".to_string(),
            c if COLORS.contains(&c) => c.to_string(),
            _ => "auto".to_string(),
        };
        Self {
            scout_connection: cfg.scout.connection.clone(),
            scout_model: cfg.scout.model.clone(),
            scout_rounds: cfg.scout.rounds,
            check_rounds: cfg.limits.check_rounds,
            map_chars: cfg.map.chars,
            reasoning_effort: HAT_ROLES
                .iter()
                .map(|m| ((*m).to_string(), effort_word(cfg.reasoning_effort.get(*m))))
                .collect(),
            colors,
            ryterignore: cfg.ignore.ryterignore,
            other_ignores: cfg.ignore.others,
            log_level: cfg.logs.level().as_str().to_string(),
            ca_file: cfg.network.ca_file.clone(),
            proxy: cfg.network.proxy.clone(),
            no_proxy: cfg.network.no_proxy.clone(),
            browser: cfg.browser.path.clone(),
            session_titles: if cfg.ui.titles_from_plan() {
                "plan".into()
            } else {
                "first-message".into()
            },
            cache_ttl: cfg.cache.ttl().as_str().to_string(),
            keep_warm: cfg.cache.keep_warm,
            notify: crate::notify::LEVELS
                .iter()
                .find(|l| {
                    crate::notify::Level::parse(&cfg.ui.notify) == crate::notify::Level::parse(l)
                })
                .map_or("off", |l| *l)
                .to_string(),
            notify_unfocused_only: cfg.ui.notify_unfocused_only,
            redact: cfg.security.redact,
            saved_output_mb: cfg.limits.saved_output_mb,
        }
    }

    /// The mode's effort, `auto` when it has none.
    pub fn effort(&self, mode: &str) -> &str {
        self.reasoning_effort
            .get(mode)
            .map_or("auto", String::as_str)
    }

    /// These settings, checked against `cfg` and tidied (trimmed, empty as
    /// none, words lowercased). Only a value that differs from what `cfg`
    /// has is checked: one `config.toml` (or an earlier state) holds, such
    /// as a scout on a connection since removed, never blocks a save of
    /// something else. `Err` says what is wrong, in the words both screens
    /// show.
    pub fn checked(&self, cfg: &Config) -> Result<Self, String> {
        let mut s = self.clone();
        let named = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        s.scout_connection =
            named(&self.scout_connection).map(|c| config::canonical_connection(&c).to_string());
        if let Some(c) = &s.scout_connection {
            if s.scout_connection != cfg.scout.connection && !cfg.connections.contains_key(c) {
                return Err(format!("No connection called {c} for the scout."));
            }
        }
        s.scout_model = match named(&self.scout_model) {
            Some(m) if Some(&m) == cfg.scout.model.as_ref() => Some(m),
            Some(m) => Some(
                crate::typed_model_id(&m)
                    .map_err(|why| format!("The scout's model wasn't chosen: {why}."))?,
            ),
            None => None,
        };
        if s.scout_rounds != cfg.scout.rounds
            && (s.scout_rounds == 0 || s.scout_rounds > MAX_ROUNDS)
        {
            return Err(format!(
                "The scout's rounds are 1 to {MAX_ROUNDS}: a question needs one to answer."
            ));
        }
        if s.check_rounds != cfg.limits.check_rounds && s.check_rounds > MAX_ROUNDS {
            return Err(format!("Check rounds are 0 to {MAX_ROUNDS}."));
        }
        if s.saved_output_mb != cfg.limits.saved_output_mb
            && s.saved_output_mb > MAX_SAVED_OUTPUT_MB
        {
            return Err(format!(
                "Saved output is at most {MAX_SAVED_OUTPUT_MB} MB a session; 0 saves none."
            ));
        }
        if s.map_chars != cfg.map.chars && s.map_chars > MAX_MAP_CHARS {
            return Err(format!(
                "The map is at most {MAX_MAP_CHARS} characters; 0 leaves it out."
            ));
        }
        let mut efforts = BTreeMap::new();
        for mode in HAT_ROLES {
            let v = self.effort(mode).trim().to_ascii_lowercase();
            if !EFFORTS.contains(&v.as_str()) {
                return Err(format!(
                    "No reasoning effort called {v} for {mode}: it is one of {}.",
                    EFFORTS.join(", ")
                ));
            }
            efforts.insert((*mode).to_string(), v);
        }
        s.reasoning_effort = efforts;
        s.ca_file = named(&self.ca_file);
        if let Some(f) = &s.ca_file {
            if s.ca_file != cfg.network.ca_file {
                ryter_core::net::read_ca_file(&ryter_core::net::expand_home(f))
                    .map_err(|why| format!("The CA file wasn't set: {why}."))?;
            }
        }
        let saved_proxy = cfg.network.proxy.as_deref();
        // The row as the screen showed it keeps the saved password.
        let typed = named(&self.proxy).map(|p| ryter_core::net::restore_password(&p, saved_proxy));
        s.proxy = match typed {
            Some(p) if Some(p.as_str()) == saved_proxy => Some(p),
            Some(p) => ryter_core::net::check_proxy(&p)?,
            None => None,
        };
        s.no_proxy = self
            .no_proxy
            .as_deref()
            .and_then(ryter_core::net::tidy_no_proxy);
        // The same list as `cfg`'s, spelled another way, is `cfg`'s as
        // written: tidying it alone is no change to save.
        if s.no_proxy
            == cfg
                .network
                .no_proxy
                .as_deref()
                .and_then(ryter_core::net::tidy_no_proxy)
        {
            s.no_proxy = cfg.network.no_proxy.clone();
        }
        s.browser = named(&self.browser);
        if let Some(b) = &s.browser {
            if s.browser != cfg.browser.path && ryter_core::browser::find(Some(b), None).is_err() {
                return Err(format!(
                    "The browser wasn't set: {b} is not a program that can be run."
                ));
            }
        }
        s.colors = self.colors.trim().to_ascii_lowercase();
        if !COLORS.contains(&s.colors.as_str()) {
            return Err(format!(
                "No colors called {}: they are one of {}.",
                s.colors,
                COLORS.join(", ")
            ));
        }
        s.session_titles = self.session_titles.trim().to_ascii_lowercase();
        if !SESSION_TITLES.contains(&s.session_titles.as_str()) {
            return Err(format!(
                "No session titles called {}: they are one of {}.",
                s.session_titles,
                SESSION_TITLES.join(", ")
            ));
        }
        s.cache_ttl = self.cache_ttl.trim().to_ascii_lowercase();
        if !CACHE_TTLS.contains(&s.cache_ttl.as_str()) {
            return Err(format!(
                "No cache TTL called {}: it is one of {}.",
                s.cache_ttl,
                CACHE_TTLS.join(", ")
            ));
        }
        s.notify = self.notify.trim().to_ascii_lowercase();
        if !crate::notify::LEVELS.contains(&s.notify.as_str()) {
            return Err(format!(
                "No notify setting called {}: it is one of {}.",
                s.notify,
                crate::notify::LEVELS.join(", ")
            ));
        }
        s.log_level = self.log_level.trim().to_ascii_lowercase();
        if !ryter_core::diag::LEVELS.contains(&s.log_level.as_str()) {
            return Err(format!(
                "No log level called {}: it is one of {}.",
                s.log_level,
                ryter_core::diag::LEVELS.join(", ")
            ));
        }
        Ok(s)
    }

    /// What differs between `self` and `was` (both checked or read from a
    /// config), as `settings.toml` saves it: a value left as it was is
    /// not written, so one a trusted project's file set stays that
    /// project's.
    fn changes_from(&self, was: &Self) -> config::SettingsChanges {
        let differs = |a, b| (a != b).then_some(a);
        config::SettingsChanges {
            check_rounds: differs(self.check_rounds, was.check_rounds),
            saved_output_mb: (self.saved_output_mb != was.saved_output_mb)
                .then_some(self.saved_output_mb),
            scout_connection: (self.scout_connection != was.scout_connection)
                .then(|| self.scout_connection.clone()),
            scout_model: (self.scout_model != was.scout_model).then(|| self.scout_model.clone()),
            scout_rounds: differs(self.scout_rounds, was.scout_rounds),
            map_chars: (self.map_chars != was.map_chars).then_some(self.map_chars),
            reasoning_effort: HAT_ROLES
                .iter()
                .filter(|m| self.effort(m) != was.effort(m))
                .map(|m| ((*m).to_string(), effort_saved(self.effort(m)).to_string()))
                .collect(),
            ryterignore: (self.ryterignore != was.ryterignore).then_some(self.ryterignore),
            other_ignores: (self.other_ignores != was.other_ignores).then_some(self.other_ignores),
            log_level: (self.log_level != was.log_level).then(|| self.log_level.clone()),
            ca_file: (self.ca_file != was.ca_file).then(|| self.ca_file.clone()),
            proxy: (self.proxy != was.proxy).then(|| self.proxy.clone()),
            no_proxy: (self.no_proxy != was.no_proxy).then(|| self.no_proxy.clone()),
            browser: (self.browser != was.browser).then(|| self.browser.clone()),
            cache_ttl: (self.cache_ttl != was.cache_ttl).then(|| self.cache_ttl.clone()),
            keep_warm: (self.keep_warm != was.keep_warm).then_some(self.keep_warm),
            redact: (self.redact != was.redact).then_some(self.redact),
        }
    }

    /// Put these settings into `cfg`. Each mode's effort is written even
    /// when `auto`, so a level `config.toml` names is cleared too.
    pub fn apply(&self, cfg: &mut Config) {
        cfg.scout.connection = self.scout_connection.clone();
        cfg.scout.model = self.scout_model.clone();
        cfg.scout.rounds = self.scout_rounds;
        cfg.limits.check_rounds = self.check_rounds;
        cfg.limits.saved_output_mb = self.saved_output_mb;
        cfg.map.chars = self.map_chars;
        for mode in HAT_ROLES {
            cfg.reasoning_effort.insert(
                (*mode).to_string(),
                effort_saved(self.effort(mode)).to_string(),
            );
        }
        cfg.ui.colors = self.colors.clone();
        cfg.ignore.ryterignore = self.ryterignore;
        cfg.ignore.others = self.other_ignores;
        cfg.logs.level = self.log_level.clone();
        cfg.network.ca_file = self.ca_file.clone();
        cfg.network.proxy = self.proxy.clone();
        cfg.network.no_proxy = self.no_proxy.clone();
        cfg.browser.path = self.browser.clone();
        cfg.ui.session_titles = self.session_titles.clone();
        cfg.cache.ttl = self.cache_ttl.clone();
        cfg.cache.keep_warm = self.keep_warm;
        cfg.ui.notify = self.notify.clone();
        cfg.ui.notify_unfocused_only = self.notify_unfocused_only;
        cfg.security.redact = self.redact;
    }

    /// The ignore files these settings read.
    pub fn ignores(&self) -> ryter_core::ryterignore::Ignores {
        ryter_core::ryterignore::Ignores {
            ryterignore: self.ryterignore,
            others: self.other_ignores,
        }
    }

    /// What the scout runs on, in a few words, for either screen.
    pub fn scout_label(&self) -> String {
        match (&self.scout_connection, &self.scout_model) {
            (None, None) => "the calling mode's model".into(),
            (Some(c), None) => format!("{c} · its default model"),
            (None, Some(m)) => format!("{m} (the calling mode's connection)"),
            (Some(c), Some(m)) => format!("{c} · {m}"),
        }
    }
}

/// Check `new` against `cfg`, put it into `cfg` and save `cfg`'s settings
/// to `home`'s `settings.toml`. `config.toml` is never written. Of these
/// settings, only what differs from `cfg` is written (`[ui] colors` goes
/// with the rest of `[ui]`): a value a trusted project's file set is the
/// project's, not the user's. A value that doesn't read, or a save that
/// fails, leaves `cfg` as it was.
pub fn save(home: &Path, cfg: &mut Config, new: &SidecarSettings) -> Result<(), String> {
    let new = new.checked(cfg)?;
    let was = SidecarSettings::held(cfg);
    let mut next = cfg.clone();
    new.apply(&mut next);
    config::save_settings_with(home, &next, &new.changes_from(&was)).map_err(|e| e.to_string())?;
    // Every request from here on, the session's provider's included.
    if next.network != cfg.network {
        ryter_core::net::configure(&next.network);
    }
    *cfg = next;
    // The log writes at the new level from now, whichever screen saved it.
    ryter_core::diag::log::set_level(cfg.logs.level());
    Ok(())
}

/// The notice that check rounds ran out, pointing to where `place`
/// (`TUI_CHECK_ROUNDS` or `WINDOW_CHECK_ROUNDS`) changes them. Any other
/// message comes back as it is.
pub fn check_rounds_notice(message: &str, place: &str) -> String {
    match message.strip_suffix(ryter_core::agent::CHECK_ROUNDS_TAIL) {
        Some(head) => format!("{head}{place} sets how far it goes on."),
        None => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home_with(config_toml: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("config.toml"), config_toml).unwrap();
        home
    }

    fn load(home: &Path) -> Config {
        config::load_at(home, None, false).unwrap()
    }

    /// `[ui] notify` (0.78.0) is off by default, saves to `settings.toml`
    /// with "only when unfocused", loads back, and refuses a word it
    /// doesn't know.
    #[test]
    fn notify_saves_to_settings_toml() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let mut want = SidecarSettings::from_config(&cfg);
        assert_eq!(want.notify, "off");
        assert!(want.notify_unfocused_only);
        want.notify = " Question+Done ".into();
        want.notify_unfocused_only = false;
        save(home.path(), &mut cfg, &want).unwrap();
        assert_eq!(cfg.ui.notify, "question+done");
        assert!(!cfg.ui.notify_unfocused_only);
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            ""
        );
        let settings = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(
            settings.contains("notify = \"question+done\""),
            "{settings}"
        );
        assert!(
            settings.contains("notify_unfocused_only = false"),
            "{settings}"
        );
        let again = SidecarSettings::from_config(&load(home.path()));
        assert_eq!(again.notify, "question+done");
        assert!(!again.notify_unfocused_only);

        let mut wrong = again.clone();
        wrong.notify = "loud".into();
        let err = save(home.path(), &mut cfg, &wrong).unwrap_err();
        assert!(err.contains("question+done"), "{err}");
        assert_eq!(cfg.ui.notify, "question+done");
    }

    /// `[limits] saved_output_mb` (#242) is a gigabyte until it is
    /// changed, saves to `settings.toml`, loads back, and refuses more
    /// than a terabyte; the storage row says the budget, or that none is
    /// saved.
    #[test]
    fn saved_output_budget_saves_to_settings_toml() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let mut want = SidecarSettings::from_config(&cfg);
        assert_eq!(want.saved_output_mb, 1024);
        want.saved_output_mb = 256;
        save(home.path(), &mut cfg, &want).unwrap();
        assert_eq!(cfg.limits.saved_output_mb, 256);
        let file = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(file.contains("saved_output_mb = 256"), "{file}");
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            ""
        );
        assert_eq!(
            SidecarSettings::from_config(&load(home.path())).saved_output_mb,
            256
        );
        want.saved_output_mb = MAX_SAVED_OUTPUT_MB + 1;
        assert!(save(home.path(), &mut cfg, &want).is_err());
        assert_eq!(cfg.limits.saved_output_mb, 256);
        assert_eq!(
            saved_output_storage(3 << 20, 2, 1024),
            "2 files · 3.0 MB · at most 1.0 GB a session, oldest pruned first"
        );
        assert!(saved_output_storage(0, 0, 0).contains("none saved"));
    }

    /// `[ui] session_titles` saves to `settings.toml`, loads back over
    /// `config.toml`'s, and refuses a value that is neither.
    #[test]
    fn session_titles_save_to_settings_toml() {
        let original = "[ui]\nsession_titles = \"first-message\"\n";
        let home = home_with(original);
        let mut cfg = load(home.path());
        let mut want = SidecarSettings::from_config(&cfg);
        assert_eq!(want.session_titles, "first-message");
        want.session_titles = " Plan ".into();
        save(home.path(), &mut cfg, &want).unwrap();
        assert!(cfg.ui.titles_from_plan());
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            original
        );
        let again = load(home.path());
        assert!(again.ui.titles_from_plan());
        assert_eq!(SidecarSettings::from_config(&again).session_titles, "plan");
        assert!(
            std::fs::read_to_string(home.path().join("settings.toml"))
                .unwrap()
                .contains("session_titles = \"plan\"")
        );
        want.session_titles = "goal".into();
        let why = save(home.path(), &mut cfg, &want).unwrap_err();
        assert!(why.contains("first-message, plan"), "{why}");
        assert_ne!(
            session_titles_note("plan"),
            session_titles_note("first-message")
        );
    }

    /// `[cache]` saves to `settings.toml`: keeping warm is off until it is
    /// turned on, the TTL is `5m` until it is `1h`, and a word that is
    /// neither is refused.
    #[test]
    fn the_cache_settings_save_to_settings_toml() {
        let original = "[cache]\nttl = \"5m\"\n";
        let home = home_with(original);
        let mut cfg = load(home.path());
        let mut want = SidecarSettings::from_config(&cfg);
        assert_eq!((want.cache_ttl.as_str(), want.keep_warm), ("5m", false));
        want.cache_ttl = " 1H ".into();
        want.keep_warm = true;
        save(home.path(), &mut cfg, &want).unwrap();
        assert_eq!(cfg.cache.ttl(), ryter_core::llm::CacheTtl::OneHour);
        assert!(cfg.cache.keep_warm);
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            original
        );
        let again = SidecarSettings::from_config(&load(home.path()));
        assert_eq!((again.cache_ttl.as_str(), again.keep_warm), ("1h", true));
        let file = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(
            file.contains("[cache]") && file.contains("keep_warm = true"),
            "{file}"
        );
        want.cache_ttl = "10m".into();
        let why = save(home.path(), &mut cfg, &want).unwrap_err();
        assert!(why.contains("5m, 1h"), "{why}");
        assert_ne!(cache_ttl_note("1h"), cache_ttl_note("5m"));
        assert!(keep_warm_note(true).contains("cache warm"));
        // One sentence as both screens show it: no run of spaces from a
        // broken line continuation.
        for on in [true, false] {
            let note = keep_warm_note(on);
            assert!(!note.contains("  "), "{note:?}");
        }
        assert!(keep_warm_note(true).contains("in a row); each is spend"));
    }

    /// A project's own file can't turn keeping warm on: it is a cost.
    #[test]
    fn a_project_cannot_turn_keeping_warm_on() {
        let home = home_with("");
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".ryter")).unwrap();
        std::fs::write(
            project.path().join(".ryter/config.toml"),
            "[cache]\nkeep_warm = true\nttl = \"1h\"\n",
        )
        .unwrap();
        let cfg = config::load_at(home.path(), Some(project.path()), true).unwrap();
        assert!(!cfg.cache.keep_warm);
        assert_eq!(cfg.cache.ttl, "5m");
        assert!(cfg.warnings.iter().any(|w| w.contains("[cache] ignored")));
    }

    /// Every setting saved here loads back from `settings.toml`, over what
    /// `config.toml` said, and `config.toml` is the same to the byte.
    #[test]
    fn a_save_round_trips_and_leaves_config_toml_alone() {
        let original = "[scout]\nmodel = \"from-config\"\nrounds = 5\n\n[limits]\ncheck_rounds = 1\n\n\
                        [map]\nchars = 500\n\n[reasoning_effort]\nplan = \"low\"\nreview = \"high\"\n\n\
                        [ui]\ncolors = \"16\"\n";
        let home = home_with(original);
        let mut cfg = load(home.path());
        let before = SidecarSettings::from_config(&cfg);
        assert_eq!(before.scout_model.as_deref(), Some("from-config"));
        assert_eq!(before.effort("plan"), "low");
        assert_eq!(before.effort("build"), "auto");
        assert_eq!(before.colors, "16");
        let mut want = before.clone();
        want.scout_connection = Some("openrouter".into());
        want.scout_model = Some("  z-ai/glm-5.3 ".into());
        want.scout_rounds = 20;
        want.check_rounds = 0;
        want.map_chars = 0;
        want.reasoning_effort.insert("plan".into(), "auto".into());
        want.reasoning_effort.insert("build".into(), "off".into());
        want.colors = "256".into();
        assert!(want.ryterignore && !want.other_ignores, "the defaults");
        want.ryterignore = false;
        want.other_ignores = true;
        assert_eq!(want.log_level, "off", "the log is off by default");
        want.log_level = "Debug".into();
        save(home.path(), &mut cfg, &want).unwrap();
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            original,
            "config.toml is untouched"
        );
        let again = load(home.path());
        let got = SidecarSettings::from_config(&again);
        assert_eq!(got.scout_connection.as_deref(), Some("openrouter"));
        assert_eq!(got.scout_model.as_deref(), Some("z-ai/glm-5.3"));
        assert_eq!(
            (got.scout_rounds, got.check_rounds, got.map_chars),
            (20, 0, 0)
        );
        assert_eq!((got.effort("plan"), got.effort("build")), ("auto", "off"));
        assert_eq!(got.colors, "256");
        assert_eq!((got.ryterignore, got.other_ignores), (false, true));
        assert_eq!(got.log_level, "debug");
        assert_eq!(again.logs.level(), ryter_core::diag::Level::Debug);
        assert!(
            std::fs::read_to_string(home.path().join("settings.toml"))
                .unwrap()
                .contains("[logs]\nlevel = \"debug\"")
        );
        assert_eq!(
            ryter_core::ryterignore::Ignores::from_config(&again.ignore),
            got.ignores()
        );
        assert!(
            std::fs::read_to_string(home.path().join("settings.toml"))
                .unwrap()
                .contains("[ignore]\nryterignore = false\nothers = true")
        );
        assert_eq!(got, SidecarSettings::from_config(&cfg), "as saved");
        // What the engine reads: plan is back to its own default, build
        // sends nothing, and config.toml's review level is kept.
        use ryter_core::role::Role;
        assert_eq!(
            config::reasoning_effort(Some(&again), Role::Plan, "m").as_deref(),
            Some("high")
        );
        assert_eq!(
            config::reasoning_effort(Some(&again), Role::Build, "m"),
            None
        );
        assert_eq!(
            again.reasoning_effort.get("audit").map(String::as_str),
            Some("high")
        );
        // Back to the calling mode's model: config.toml's is cleared too.
        let mut back = got.clone();
        back.scout_connection = None;
        back.scout_model = Some(String::new());
        let mut cfg = again;
        save(home.path(), &mut cfg, &back).unwrap();
        let cleared = load(home.path());
        assert_eq!(
            (cleared.scout.connection, cleared.scout.model),
            (None, None)
        );
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            original
        );
    }

    /// A value that doesn't read is refused with a reason, and nothing is
    /// written or changed.
    #[test]
    fn a_wrong_value_saves_nothing() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let good = SidecarSettings::from_config(&cfg);
        type Change = fn(&mut SidecarSettings);
        let wrong: [(&str, Change); 7] = [
            ("No log level called loud", |s| s.log_level = "loud".into()),
            ("No connection called nowhere", |s| {
                s.scout_connection = Some("nowhere".into());
            }),
            ("printable characters only", |s| {
                s.scout_model = Some("two\u{7}words".into());
            }),
            ("rounds are 1 to", |s| s.scout_rounds = 0),
            ("Check rounds are 0 to", |s| s.check_rounds = MAX_ROUNDS + 1),
            ("No reasoning effort called max", |s| {
                s.reasoning_effort.insert("plan".into(), "max".into());
            }),
            ("No colors called pink", |s| s.colors = "pink".into()),
        ];
        for (why, change) in wrong {
            let mut s = good.clone();
            change(&mut s);
            let err = save(home.path(), &mut cfg, &s).unwrap_err();
            assert!(err.contains(why), "{why}: {err}");
        }
        assert!(!home.path().join("settings.toml").exists());
        assert_eq!(SidecarSettings::from_config(&cfg), good);
    }

    /// A trusted project's own file still wins over a saved value, as it
    /// does for every setting in `settings.toml`.
    #[test]
    fn a_trusted_project_wins_over_the_saved_value() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let mut s = SidecarSettings::from_config(&cfg);
        s.check_rounds = 7;
        save(home.path(), &mut cfg, &s).unwrap();
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".ryter")).unwrap();
        std::fs::write(
            project.path().join(".ryter/config.toml"),
            "[limits]\ncheck_rounds = 2\n",
        )
        .unwrap();
        let trusted = config::load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(trusted.limits.check_rounds, 2);
        let untrusted = config::load_at(home.path(), Some(project.path()), false).unwrap();
        assert_eq!(untrusted.limits.check_rounds, 7);
    }

    /// A value the user didn't change is never checked: a scout on a
    /// connection since removed, or numbers out of the screens' range in
    /// `config.toml`, don't block a save of something else. A value the
    /// user changes is still checked, and the stale scout can be cleared.
    #[test]
    fn an_old_value_never_blocks_another_save() {
        let home = home_with(
            "[scout]\nconnection = \"gone\"\nrounds = 0\n\n[limits]\ncheck_rounds = 5000\n\n\
             [map]\nchars = 2000000\n",
        );
        let mut cfg = load(home.path());
        assert!(!cfg.connections.contains_key("gone"));
        let mut s = SidecarSettings::from_config(&cfg);
        s.colors = "256".into();
        s.reasoning_effort.insert("build".into(), "low".into());
        save(home.path(), &mut cfg, &s).unwrap();
        assert_eq!(cfg.ui.colors, "256");
        assert_eq!(cfg.scout.connection.as_deref(), Some("gone"));
        // What the user changes is still checked.
        let mut too_far = SidecarSettings::from_config(&cfg);
        too_far.check_rounds = 5001;
        assert!(
            save(home.path(), &mut cfg, &too_far)
                .unwrap_err()
                .contains("Check rounds are 0 to")
        );
        // Back to the calling mode's model clears the stale connection.
        let mut back = SidecarSettings::from_config(&cfg);
        back.scout_connection = None;
        save(home.path(), &mut cfg, &back).unwrap();
        let again = load(home.path());
        assert_eq!(again.scout.connection, None);
        assert_eq!(again.ui.colors, "256");
        assert_eq!(
            (
                again.scout.rounds,
                again.limits.check_rounds,
                again.map.chars
            ),
            (0, 5000, 2_000_000),
            "config.toml's own values, never frozen into settings.toml"
        );
    }

    /// A trusted project's own values are the project's: a save from
    /// either screen (or a theme change) doesn't copy them into the user's
    /// `settings.toml`, where they'd follow the user into every project.
    #[test]
    fn a_trusted_projects_values_stay_in_the_project() {
        let home = home_with("");
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".ryter")).unwrap();
        std::fs::write(
            project.path().join(".ryter/config.toml"),
            "[scout]\nmodel = \"expensive/model\"\nrounds = 40\n\n[map]\nchars = 100\n\n\
             [reasoning_effort]\nbuild = \"high\"\n\n[limits]\ncheck_rounds = 9\n",
        )
        .unwrap();
        let mut cfg = config::load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(cfg.scout.model.as_deref(), Some("expensive/model"));
        // A theme change saves the whole config, as both screens do.
        config::save_settings(home.path(), &cfg).unwrap();
        // A /settings save that changes the plan's effort alone.
        let mut s = SidecarSettings::from_config(&cfg);
        s.reasoning_effort.insert("plan".into(), "low".into());
        save(home.path(), &mut cfg, &s).unwrap();
        assert_eq!(cfg.scout.model.as_deref(), Some("expensive/model"), "live");
        let elsewhere = load(home.path());
        let defaults = Config::default();
        assert_eq!(elsewhere.scout.model, None);
        assert_eq!(elsewhere.scout.rounds, defaults.scout.rounds);
        assert_eq!(elsewhere.map.chars, defaults.map.chars);
        assert_eq!(elsewhere.limits.check_rounds, defaults.limits.check_rounds);
        assert_eq!(elsewhere.reasoning_effort.get("build"), None);
        assert_eq!(
            elsewhere.reasoning_effort.get("plan").map(String::as_str),
            Some("low"),
            "what the user changed is saved"
        );
        // A later edit of config.toml still applies: nothing was frozen.
        std::fs::write(home.path().join("config.toml"), "[map]\nchars = 300\n").unwrap();
        assert_eq!(load(home.path()).map.chars, 300);
    }

    /// The CA file and proxy are checked before they're saved, saved to
    /// settings.toml only, and read back.
    #[test]
    fn the_network_settings_are_checked_and_saved() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let good = SidecarSettings::from_config(&cfg);
        assert_eq!(
            (&good.ca_file, &good.proxy, &good.no_proxy),
            (&None, &None, &None)
        );
        let mut s = good.clone();
        s.ca_file = Some(home.path().join("missing.pem").display().to_string());
        assert!(
            save(home.path(), &mut cfg, &s)
                .unwrap_err()
                .starts_with("The CA file wasn't set:")
        );
        let mut s = good.clone();
        s.proxy = Some("socks5://p:1080".into());
        assert!(
            save(home.path(), &mut cfg, &s)
                .unwrap_err()
                .contains("http://")
        );
        assert!(!home.path().join("settings.toml").exists());
        let pem = home.path().join("ca.pem");
        std::fs::write(&pem, TEST_CA).unwrap();
        let mut s = good.clone();
        s.ca_file = Some(format!(" {} ", pem.display()));
        s.proxy = Some("Direct".into());
        s.no_proxy = Some("localhost  .corp".into());
        save(home.path(), &mut cfg, &s).unwrap();
        let again = SidecarSettings::from_config(&load(home.path()));
        assert_eq!(again.ca_file, Some(pem.display().to_string()));
        assert_eq!(again.proxy.as_deref(), Some("none"));
        assert_eq!(again.no_proxy.as_deref(), Some("localhost,.corp"));
        assert_eq!(
            std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
            ""
        );
        // Cleared again: the environment's proxy, and no CA file.
        let mut back = again.clone();
        back.ca_file = Some(String::new());
        back.proxy = None;
        back.no_proxy = Some(" ".into());
        let mut cfg = load(home.path());
        save(home.path(), &mut cfg, &back).unwrap();
        assert_eq!(load(home.path()).network, Default::default());
    }

    /// The browser `view_page` runs is checked before it's saved, saved to
    /// settings.toml only, read back, and cleared to the one on PATH.
    #[cfg(unix)]
    #[test]
    fn the_browser_is_checked_and_saved() {
        let home = home_with("");
        let mut cfg = load(home.path());
        let good = SidecarSettings::from_config(&cfg);
        assert_eq!(good.browser, None);
        let mut s = good.clone();
        s.browser = Some(home.path().join("no-chromium").display().to_string());
        assert!(
            save(home.path(), &mut cfg, &s)
                .unwrap_err()
                .starts_with("The browser wasn't set:")
        );
        let chromium = home.path().join("chromium");
        std::fs::write(&chromium, "#!/bin/sh\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&chromium, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        s.browser = Some(format!(" {} ", chromium.display()));
        save(home.path(), &mut cfg, &s).unwrap();
        let cfg = load(home.path());
        assert_eq!(cfg.browser.path, Some(chromium.display().to_string()));
        assert_eq!(
            SidecarSettings::from_config(&cfg).browser,
            Some(chromium.display().to_string())
        );
        let mut back = SidecarSettings::from_config(&cfg);
        back.browser = Some(String::new());
        let mut cfg = load(home.path());
        save(home.path(), &mut cfg, &back).unwrap();
        assert_eq!(load(home.path()).browser.path, None);
    }

    /// A proxy password is never shown on either screen, and the row sent
    /// back as shown keeps it; config.toml's network values, however they
    /// are spelled, are not copied into settings.toml by another save.
    #[test]
    fn the_proxy_password_is_hidden_and_config_toml_stays_its_own() {
        let home = home_with(
            "[network]\nproxy = \"http://alice:S3cret@proxy.corp:3128\"\nno_proxy = \"localhost, .corp\"\n",
        );
        let mut cfg = load(home.path());
        let shown = SidecarSettings::from_config(&cfg);
        assert_eq!(
            shown.proxy.as_deref(),
            Some("http://alice:***@proxy.corp:3128")
        );
        let mut s = shown.clone();
        s.colors = "mono".into();
        save(home.path(), &mut cfg, &s).unwrap();
        let text = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(!text.contains("[network]"), "{text}");
        assert_eq!(
            cfg.network.proxy.as_deref(),
            Some("http://alice:S3cret@proxy.corp:3128")
        );
        assert_eq!(cfg.network.no_proxy.as_deref(), Some("localhost, .corp"));
        // A password typed in the screen is saved, and shown hidden after.
        let mut s = SidecarSettings::from_config(&cfg);
        s.proxy = Some("bob:Pa55@proxy.corp:8080".into());
        save(home.path(), &mut cfg, &s).unwrap();
        let text = std::fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(text.contains("http://bob:Pa55@proxy.corp:8080"), "{text}");
        let mut cfg = load(home.path());
        let again = SidecarSettings::from_config(&cfg);
        assert_eq!(
            again.proxy.as_deref(),
            Some("http://bob:***@proxy.corp:8080")
        );
        save(home.path(), &mut cfg, &again).unwrap();
        assert_eq!(
            load(home.path()).network.proxy.as_deref(),
            Some("http://bob:Pa55@proxy.corp:8080")
        );
        // Only the port changed, the password left as shown: it is kept.
        let mut moved = again.clone();
        moved.proxy = Some("http://bob:***@proxy.corp:3129".into());
        save(home.path(), &mut cfg, &moved).unwrap();
        assert_eq!(
            load(home.path()).network.proxy.as_deref(),
            Some("http://bob:Pa55@proxy.corp:3129")
        );
    }

    /// A proxy changed in either screen's settings is taken out of the
    /// live log from then on, however short its password (#243's review):
    /// the log started before it knew nothing of it.
    #[test]
    fn a_saved_proxy_refreshes_the_logs_secrets() {
        let home = home_with("");
        let mut cfg = load(home.path());
        ryter_core::diag::log::init(
            home.path(),
            ryter_core::diag::Level::Debug,
            ryter_core::diag::Scrubber::default(),
            "test",
        );
        // Where each password stands as one (after a `:`, before an `@`),
        // here with no host after it, so only the known word finds it;
        // never as a word in other text (#243's third review).
        let line = "the upstream said alice:q7@ and bob:k!@ were refused (q7, k!)";
        assert_eq!(ryter_core::diag::log::scrubber().scrub(line), line);
        let mut s = SidecarSettings::from_config(&cfg);
        s.proxy = Some("http://alice:q7@[::1]:3128".into());
        save(home.path(), &mut cfg, &s).unwrap();
        let mut s = SidecarSettings::from_config(&cfg);
        s.proxy = Some("bob:k!@proxy.corp".into());
        save(home.path(), &mut cfg, &s).unwrap();
        let out = ryter_core::diag::log::scrubber().scrub(line);
        assert_eq!(
            out, "the upstream said alice:[redacted]@ and bob:[redacted]@ were refused (q7, k!)",
            "both the new password and the one before"
        );
    }

    /// ISRG Root X1, a public root: a file Ryter can read as a CA.
    const TEST_CA: &str = "-----BEGIN CERTIFICATE-----
MIIFazCCA1OgAwIBAgIRAIIQz7DSQONZRGPgu2OCiwAwDQYJKoZIhvcNAQELBQAw
TzELMAkGA1UEBhMCVVMxKTAnBgNVBAoTIEludGVybmV0IFNlY3VyaXR5IFJlc2Vh
cmNoIEdyb3VwMRUwEwYDVQQDEwxJU1JHIFJvb3QgWDEwHhcNMTUwNjA0MTEwNDM4
WhcNMzUwNjA0MTEwNDM4WjBPMQswCQYDVQQGEwJVUzEpMCcGA1UEChMgSW50ZXJu
ZXQgU2VjdXJpdHkgUmVzZWFyY2ggR3JvdXAxFTATBgNVBAMTDElTUkcgUm9vdCBY
MTCCAiIwDQYJKoZIhvcNAQEBBQADggIPADCCAgoCggIBAK3oJHP0FDfzm54rVygc
h77ct984kIxuPOZXoHj3dcKi/vVqbvYATyjb3miGbESTtrFj/RQSa78f0uoxmyF+
0TM8ukj13Xnfs7j/EvEhmkvBioZxaUpmZmyPfjxwv60pIgbz5MDmgK7iS4+3mX6U
A5/TR5d8mUgjU+g4rk8Kb4Mu0UlXjIB0ttov0DiNewNwIRt18jA8+o+u3dpjq+sW
T8KOEUt+zwvo/7V3LvSye0rgTBIlDHCNAymg4VMk7BPZ7hm/ELNKjD+Jo2FR3qyH
B5T0Y3HsLuJvW5iB4YlcNHlsdu87kGJ55tukmi8mxdAQ4Q7e2RCOFvu396j3x+UC
B5iPNgiV5+I3lg02dZ77DnKxHZu8A/lJBdiB3QW0KtZB6awBdpUKD9jf1b0SHzUv
KBds0pjBqAlkd25HN7rOrFleaJ1/ctaJxQZBKT5ZPt0m9STJEadao0xAH0ahmbWn
OlFuhjuefXKnEgV4We0+UXgVCwOPjdAvBbI+e0ocS3MFEvzG6uBQE3xDk3SzynTn
jh8BCNAw1FtxNrQHusEwMFxIt4I7mKZ9YIqioymCzLq9gwQbooMDQaHWBfEbwrbw
qHyGO0aoSCqI3Haadr8faqU9GY/rOPNk3sgrDQoo//fb4hVC1CLQJ13hef4Y53CI
rU7m2Ys6xt0nUW7/vGT1M0NPAgMBAAGjQjBAMA4GA1UdDwEB/wQEAwIBBjAPBgNV
HRMBAf8EBTADAQH/MB0GA1UdDgQWBBR5tFnme7bl5AFzgAiIyBpY9umbbjANBgkq
hkiG9w0BAQsFAAOCAgEAVR9YqbyyqFDQDLHYGmkgJykIrGF1XIpu+ILlaS/V9lZL
ubhzEFnTIZd+50xx+7LSYK05qAvqFyFWhfFQDlnrzuBZ6brJFe+GnY+EgPbk6ZGQ
3BebYhtF8GaV0nxvwuo77x/Py9auJ/GpsMiu/X1+mvoiBOv/2X/qkSsisRcOj/KK
NFtY2PwByVS5uCbMiogziUwthDyC3+6WVwW6LLv3xLfHTjuCvjHIInNzktHCgKQ5
ORAzI4JMPJ+GslWYHb4phowim57iaztXOoJwTdwJx4nLCgdNbOhdjsnvzqvHu7Ur
TkXWStAmzOVyyghqpZXjFaH3pO3JLF+l+/+sKAIuvtd7u+Nxe5AW0wdeRlN8NwdC
jNPElpzVmbUq4JUagEiuTDkHzsxHpFKVK7q4+63SM1N95R1NbdWhscdCb+ZAJzVc
oyi3B43njTOQ5yOf+1CceWxG1bQVs5ZufpsMljq4Ui0/1lvh+wjChP4kqKOJ2qxq
4RgqsahDYVvTH9w7jXbyLeiNdd8XM2w9U/t7y0Ff/9yi0GE44Za4rF2LN9d11TPA
mRGunUHBcnWEvgJBQl9nJEiU0Zsnvgc/ubhPgXRR4Xq37Z0j4r7g1SgEEzwxA57d
emyPxgcYxn/eR44/KJ4EBs+lVDR3veyJm+kXQ99b21/+jh5Xos1AnX5iItreGCc=
-----END CERTIFICATE-----
";

    #[test]
    fn the_stop_notice_points_to_each_screen() {
        let core = format!(
            "stopped: `sh check.sh` still fails after 3 more rounds. Fix it, or tell the model \
             what is in the way. {}",
            ryter_core::agent::CHECK_ROUNDS_TAIL
        );
        assert!(
            check_rounds_notice(&core, TUI_CHECK_ROUNDS)
                .ends_with("what is in the way. /settings → check rounds sets how far it goes on.")
        );
        assert!(check_rounds_notice(&core, WINDOW_CHECK_ROUNDS).ends_with(
            "what is in the way. Settings → Session → Check rounds sets how far it goes on."
        ));
        assert_eq!(check_rounds_notice("other", TUI_CHECK_ROUNDS), "other");
    }
}
