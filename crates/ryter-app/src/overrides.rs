//! Saving what was `config.toml`-only until 0.64.0, the same in both
//! screens: a model's context window and price, the price catalog, and an
//! MCP server's env, timeout and every other field when it is edited.
//!
//! Windows, prices and the catalog go to `~/.ryter/models.toml`
//! ([`ryter_core::config::ModelsFile`]); MCP servers to `~/.ryter/mcp.toml`
//! (the caller's `save_mcp`). `config.toml` is never written.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use ryter_core::config::{
    self, Config, McpServerConfig, PriceOverride, load_models_file, save_models_file,
};

/// The windows, prices and catalog choice in effect: `config.toml`, then
/// `models.toml`, then a trusted project's file. What the worker prices
/// and measures with, and what both screens show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelOverrides {
    /// A model's context window in tokens.
    pub context_windows: BTreeMap<String, u64>,
    /// A model's price, USD per million tokens.
    pub pricing: BTreeMap<String, PriceOverride>,
    /// Pull the public price catalog.
    pub catalog: bool,
}

impl ModelOverrides {
    /// What `cfg` holds.
    pub fn of(cfg: &Config) -> Self {
        Self {
            context_windows: cfg.context_windows.clone(),
            pricing: cfg.pricing.clone(),
            catalog: cfg.spend.catalog,
        }
    }

    /// Put these in `cfg`.
    pub fn apply(&self, cfg: &mut Config) {
        cfg.context_windows = self.context_windows.clone();
        cfg.pricing = self.pricing.clone();
        cfg.spend.catalog = self.catalog;
    }
}

/// Where a save leaves things: what is in effect now, and a line to say
/// when a trusted project's own value still wins over the one just saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    /// In effect now.
    pub now: ModelOverrides,
    /// Said when what was saved is not what is in effect.
    pub note: Option<String>,
}

/// The project's file wins over a saved value: say so, in the words both
/// screens show.
const PROJECT_WINS: &str =
    "saved, but this project's .ryter/config.toml sets its own, and it wins here";

/// A context window typed into either screen: `128000`, `128k`, `1m`
/// (`1.5m` too). Empty is no override.
pub fn parse_window(text: &str) -> Result<Option<u64>, String> {
    let t = text.trim().to_ascii_lowercase().replace(['_', ','], "");
    if t.is_empty() {
        return Ok(None);
    }
    let (num, scale) = match t.strip_suffix('k') {
        Some(n) => (n, 1_000.0),
        None => match t.strip_suffix('m') {
            Some(n) => (n, 1_000_000.0),
            None => (t.as_str(), 1.0),
        },
    };
    let n: f64 = num
        .trim()
        .parse()
        .map_err(|_| "a window is a number of tokens, like 128000 or 128k".to_string())?;
    let tokens = (n * scale).round();
    if !tokens.is_finite() || tokens < 1.0 {
        return Err("a window is at least one token".into());
    }
    if tokens > 100_000_000.0 {
        return Err("a window is at most 100m tokens".into());
    }
    Ok(Some(tokens as u64))
}

/// One rate typed into either screen, USD per million tokens: `3`, `$0.30`.
/// Empty is none.
pub fn parse_rate(text: &str) -> Result<Option<f64>, String> {
    let t = text.trim().trim_start_matches('$').trim();
    if t.is_empty() {
        return Ok(None);
    }
    let v: f64 = t
        .parse()
        .map_err(|_| format!("{t:?} is not a price: type dollars per million tokens"))?;
    if !v.is_finite() || v < 0.0 {
        return Err("a price is zero or more".into());
    }
    Ok(Some(v))
}

/// A price from its four fields as typed. All empty is no override; an
/// override needs input and output both (an unpriced direction would be
/// free), and cached and cache-write are optional.
pub fn price_from(
    input: &str,
    output: &str,
    cached: &str,
    cache_write: &str,
) -> Result<Option<PriceOverride>, String> {
    let p = PriceOverride {
        input_per_million: parse_rate(input)?,
        output_per_million: parse_rate(output)?,
        cached_per_million: parse_rate(cached)?,
        cache_write_per_million: parse_rate(cache_write)?,
    };
    if p == PriceOverride::default() {
        return Ok(None);
    }
    if p.input_per_million.is_none() || p.output_per_million.is_none() {
        return Err("a price needs input and output both".into());
    }
    Ok(Some(p))
}

/// A price typed on one line, as the TUI takes it: input and output, then
/// cached and cache-write if wanted, apart by spaces, commas or `/`:
/// `3 15`, `$3 / $15 / $0.3`. Empty is no override.
pub fn parse_price_line(text: &str) -> Result<Option<PriceOverride>, String> {
    let parts: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == '/')
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() > 4 {
        return Err("at most four prices: input, output, cached, cache write".into());
    }
    let at = |i: usize| parts.get(i).copied().unwrap_or("");
    price_from(at(0), at(1), at(2), at(3))
}

/// A price as one line, the way [`parse_price_line`] reads it back.
pub fn price_line(p: &PriceOverride) -> String {
    let mut parts = vec![
        rate_text(p.input_per_million),
        rate_text(p.output_per_million),
    ];
    if p.cached_per_million.is_some() || p.cache_write_per_million.is_some() {
        // With a cache-write rate and no cached one, cached reads cost
        // input's rate (as the price book takes it): said, so the line
        // keeps its places.
        parts.push(rate_text(p.cached_per_million.or(p.input_per_million)));
    }
    if p.cache_write_per_million.is_some() {
        parts.push(rate_text(p.cache_write_per_million));
    }
    parts.join(" ")
}

/// `$3`, `$0.3`: a rate as both screens prefill it. Empty for none.
pub fn rate_text(v: Option<f64>) -> String {
    match v {
        None => String::new(),
        Some(v) => {
            let s = format!("{v:.4}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    }
}

/// What is in effect after a save, read again as a session start reads
/// it: a cleared override shows `config.toml`'s own value, if it has one.
fn effective(home: &Path, project: Option<&Path>, trusted: bool) -> Result<ModelOverrides, String> {
    config::load_at(home, project, trusted)
        .map(|c| ModelOverrides::of(&c))
        .map_err(|e| e.to_string())
}

fn save(
    home: &Path,
    project: Option<&Path>,
    trusted: bool,
    change: impl FnOnce(&mut config::ModelsFile),
    holds: impl Fn(&ModelOverrides) -> bool,
) -> Result<Saved, String> {
    let mut file = load_models_file(home);
    change(&mut file);
    save_models_file(home, &file).map_err(|e| e.to_string())?;
    let now = effective(home, project, trusted)?;
    let note = (!holds(&now)).then(|| PROJECT_WINS.to_string());
    Ok(Saved { now, note })
}

/// Save `model`'s context window, or clear it (`None`), in `models.toml`.
pub fn save_window(
    home: &Path,
    project: Option<&Path>,
    trusted: bool,
    model: &str,
    window: Option<u64>,
) -> Result<Saved, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("no model chosen".into());
    }
    if window == Some(0) {
        return Err("a window is at least one token".into());
    }
    save(
        home,
        project,
        trusted,
        |f| match window {
            Some(w) => {
                f.context_windows.insert(model.to_string(), w);
            }
            None => {
                f.context_windows.remove(model);
            }
        },
        // A cleared one may fall back to config.toml's: that holds.
        |now| window.is_none() || now.context_windows.get(model) == window.as_ref(),
    )
}

/// Save `model`'s price, or clear it (`None`), in `models.toml`.
pub fn save_price(
    home: &Path,
    project: Option<&Path>,
    trusted: bool,
    model: &str,
    price: Option<PriceOverride>,
) -> Result<Saved, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("no model chosen".into());
    }
    if let Some(p) = &price {
        if p.input_per_million.is_none() || p.output_per_million.is_none() {
            return Err("a price needs input and output both".into());
        }
    }
    save(
        home,
        project,
        trusted,
        |f| match &price {
            Some(p) => {
                f.pricing.insert(model.to_string(), p.clone());
            }
            None => {
                f.pricing.remove(model);
            }
        },
        |now| price.is_none() || now.pricing.get(model) == price.as_ref(),
    )
}

/// Save whether the price catalog is pulled.
pub fn save_catalog(
    home: &Path,
    project: Option<&Path>,
    trusted: bool,
    on: bool,
) -> Result<Saved, String> {
    save(
        home,
        project,
        trusted,
        |f| f.catalog = Some(on),
        |now| now.catalog == on,
    )
}

/// The catalog was turned on: pull it now if it is due (at most once a
/// day, as at launch), on a thread of its own, and have the worker price
/// with it once it is in.
pub fn pull_catalog(home: std::path::PathBuf, work: std::sync::mpsc::Sender<crate::Work>) {
    std::thread::spawn(move || {
        if ryter_core::prices::on_launch(&home, true).is_some() {
            let _ = work.send(crate::Work::ReloadPrices);
        }
    });
}

/// An MCP server as either screen sends it, added or edited. An env value
/// of `None` keeps the one already saved under that name: the screens
/// never get a value back once it is entered. Its `Debug` leaves the
/// values out.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerEdit {
    /// The server's name.
    pub name: String,
    /// The program to start.
    pub command: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Started with the session.
    pub enabled: Option<bool>,
    /// Its environment: a new value, or `None` to keep the saved one.
    pub env: BTreeMap<String, Option<String>>,
    /// Seconds a tool call may run; `None` is the default (120).
    pub timeout_secs: Option<u64>,
    /// A trusted project's server, sent to a screen to tag it. What a
    /// screen sends back here is not read: the loaded server decides.
    pub project: bool,
}

impl std::fmt::Debug for ServerEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerEdit")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("enabled", &self.enabled)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .field("timeout_secs", &self.timeout_secs)
            .field("project", &self.project)
            .finish()
    }
}

/// The longest timeout either screen takes: a day.
pub const MAX_TIMEOUT_SECS: u64 = 86_400;

/// A server's name as both screens make it: letters, digits, `-` and `_`.
pub fn server_name(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// A server's arguments as one line for either screen to edit: an
/// argument with a space, a quote or a backslash in it, or an empty one,
/// goes in double quotes, with `"` and `\` escaped. `parse_args` reads it
/// back to the same list.
pub fn args_text(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if !a.is_empty()
                && !a
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
            {
                a.clone()
            } else {
                let mut q = String::from('"');
                for c in a.chars() {
                    if matches!(c, '"' | '\\') {
                        q.push('\\');
                    }
                    q.push(c);
                }
                q.push('"');
                q
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Arguments typed into either screen: split at spaces, except inside
/// `"…"` (where `\"` and `\\` are escapes) or `'…'` (taken as written).
pub fn parse_args(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        None => return Err("a \" is never closed".into()),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(e) if matches!(e, '"' | '\\') => cur.push(e),
                            Some(e) => {
                                cur.push('\\');
                                cur.push(e);
                            }
                            None => return Err("a \" is never closed".into()),
                        },
                        Some(c) => cur.push(c),
                    }
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        None => return Err("a ' is never closed".into()),
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                    }
                }
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

/// An environment variable's name: a letter or `_`, then letters, digits
/// and `_`.
pub fn env_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A timeout typed into either screen, in seconds. Empty is the default.
pub fn parse_timeout(text: &str) -> Result<Option<u64>, String> {
    let t = text.trim().trim_end_matches('s').trim();
    if t.is_empty() {
        return Ok(None);
    }
    let n: u64 = t
        .parse()
        .map_err(|_| "a timeout is a whole number of seconds".to_string())?;
    check_timeout(Some(n))?;
    Ok(Some(n))
}

fn check_timeout(t: Option<u64>) -> Result<(), String> {
    match t {
        Some(0) => Err("a timeout is at least 1 second".into()),
        Some(n) if n > MAX_TIMEOUT_SECS => {
            Err(format!("a timeout is at most {MAX_TIMEOUT_SECS} seconds"))
        }
        _ => Ok(()),
    }
}

/// The server `edit` makes, with each kept env value taken from `old`.
fn build(edit: &ServerEdit, old: Option<&McpServerConfig>) -> Result<McpServerConfig, String> {
    let command = edit.command.trim();
    if command.is_empty() {
        return Err("a server needs a command".into());
    }
    check_timeout(edit.timeout_secs)?;
    let mut env = BTreeMap::new();
    for (key, value) in &edit.env {
        let key = key.trim();
        if !env_name_ok(key) {
            return Err(format!(
                "{key:?} is not a variable name: letters, digits and _, not starting with a digit"
            ));
        }
        let value = match value {
            Some(v) => v.clone(),
            None => old
                .and_then(|o| o.env.get(key))
                .cloned()
                .ok_or_else(|| format!("{key} has no value yet"))?,
        };
        env.insert(key.to_string(), value);
    }
    Ok(McpServerConfig {
        command: command.to_string(),
        // As given: an argument may hold spaces, or be empty on purpose.
        args: edit.args.clone(),
        enabled: edit
            .enabled
            .unwrap_or_else(|| old.is_none_or(|o| o.enabled)),
        env,
        timeout_secs: edit.timeout_secs,
        project: false,
    })
}

/// Add a server (`was` is `None`) or change the one called `was`, which
/// may be renamed. Returns the name it is saved under. The caller saves
/// `servers` (`save_mcp`) and has the worker reconnect.
pub fn edit_server(
    servers: &mut BTreeMap<String, McpServerConfig>,
    was: Option<&str>,
    edit: &ServerEdit,
) -> Result<String, String> {
    // A trusted project's server is its `.ryter/config.toml`'s: changed
    // here it would be saved as the user's, to start in every project.
    if was.is_some_and(|w| servers.get(w).is_some_and(|o| o.project)) {
        return Err(crate::wording::PROJECT_SERVER_KEPT.into());
    }
    // A name kept as it was stays as written, even one config.toml gave
    // characters a new name can't have; a new or changed name is made safe.
    let name = match was {
        Some(w) if edit.name.trim() == w => w.to_string(),
        _ => server_name(&edit.name),
    };
    if name.is_empty() {
        return Err("a server needs a name".into());
    }
    let old = match was {
        Some(w) => Some(
            servers
                .get(w)
                .ok_or_else(|| format!("there is no server called {w}"))?,
        ),
        None => None,
    };
    if was != Some(name.as_str()) && servers.contains_key(&name) {
        return Err(format!("{name} already exists"));
    }
    let server = build(edit, old)?;
    if let Some(w) = was {
        servers.remove(w);
    }
    servers.insert(name.clone(), server);
    Ok(name)
}

/// A server as a screen is sent it: the env's names, no values.
pub fn masked(server: &McpServerConfig) -> ServerEdit {
    ServerEdit {
        name: String::new(),
        command: server.command.clone(),
        args: server.args.clone(),
        enabled: Some(server.enabled),
        env: server.env.keys().map(|k| (k.clone(), None)).collect(),
        timeout_secs: server.timeout_secs,
        project: server.project,
    }
}

/// Every server masked, by name.
pub fn masked_all(servers: &BTreeMap<String, McpServerConfig>) -> BTreeMap<String, ServerEdit> {
    servers
        .iter()
        .map(|(n, s)| {
            let mut m = masked(s);
            m.name = n.clone();
            (n.clone(), m)
        })
        .collect()
}

/// The servers a screen sent back whole (a toggle, a removal), each
/// kept env value taken from the one saved under the same name. A server
/// not in `edits` is gone, but for a trusted project's: those stay as
/// they were loaded, whatever the screen sent for them.
pub fn merge_servers(
    old: &BTreeMap<String, McpServerConfig>,
    edits: &BTreeMap<String, ServerEdit>,
) -> Result<BTreeMap<String, McpServerConfig>, String> {
    let mut out = BTreeMap::new();
    for (name, edit) in edits {
        if old.get(name).is_some_and(|o| o.project) {
            continue;
        }
        // A saved server keeps its name as written (config.toml's names are
        // not checked); only one the session doesn't know is made safe.
        let name = if old.contains_key(name) {
            name.clone()
        } else {
            server_name(name)
        };
        if name.is_empty() {
            return Err("a server needs a name".into());
        }
        let server = build(edit, old.get(&name)).map_err(|e| format!("{name}: {e}"))?;
        out.insert(name, server);
    }
    Ok(ryter_core::config::with_project_servers(old, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CONFIG: &str = "[context_windows]\n\"local/small\" = 8192\n\n[pricing.\"grok-4.6\"]\ninput_per_million = 9.0\noutput_per_million = 1.0\n\n[spend]\ncatalog = true\n";

    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join("config.toml"), CONFIG).unwrap();
        home
    }

    #[test]
    fn windows_and_prices_parse_as_typed() {
        assert_eq!(parse_window(""), Ok(None));
        assert_eq!(parse_window("128000"), Ok(Some(128_000)));
        assert_eq!(parse_window("128k"), Ok(Some(128_000)));
        assert_eq!(parse_window(" 1M "), Ok(Some(1_000_000)));
        assert_eq!(parse_window("1.5m"), Ok(Some(1_500_000)));
        assert_eq!(parse_window("200_000"), Ok(Some(200_000)));
        assert!(parse_window("0").is_err());
        assert!(parse_window("lots").is_err());
        assert!(parse_window("1000m").is_err());
        assert_eq!(parse_rate("$0.30"), Ok(Some(0.3)));
        assert_eq!(parse_rate(""), Ok(None));
        assert_eq!(parse_rate("0"), Ok(Some(0.0)), "a local model is free");
        assert!(parse_rate("-1").is_err());
        assert!(parse_rate("cheap").is_err());
        assert_eq!(price_from("", "", "", ""), Ok(None));
        assert!(price_from("3", "", "", "").is_err(), "output is needed too");
        let p = price_from("3", "15", "0.3", "").unwrap().unwrap();
        assert_eq!(p.cached_per_million, Some(0.3));
        assert_eq!(p.cache_write_per_million, None);
        assert_eq!(rate_text(Some(0.3)), "0.3");
        assert_eq!(rate_text(Some(15.0)), "15");
        assert_eq!(rate_text(None), "");
        let p = parse_price_line("$3 / $15 / 0.3").unwrap().unwrap();
        assert_eq!(p.output_per_million, Some(15.0));
        assert_eq!(price_line(&p), "3 15 0.3");
        assert_eq!(parse_price_line(&price_line(&p)), Ok(Some(p)));
        assert_eq!(parse_price_line("  "), Ok(None));
        assert!(parse_price_line("3").is_err());
        assert!(parse_price_line("1 2 3 4 5").is_err());
    }

    /// A save round-trips through `config::load`, lands in models.toml,
    /// and leaves config.toml byte for byte as it was.
    #[test]
    fn a_save_round_trips_and_config_toml_is_untouched() {
        let home = home();
        let before = fs::read(home.path().join("config.toml")).unwrap();
        let s = save_window(home.path(), None, false, "x/model", Some(32_000)).unwrap();
        assert_eq!(s.note, None);
        assert_eq!(s.now.context_windows["x/model"], 32_000);
        // config.toml's own row stands.
        assert_eq!(s.now.context_windows["local/small"], 8192);
        let price = price_from("2", "6", "0.5", "2.5").unwrap();
        save_price(home.path(), None, false, "x/model", price.clone()).unwrap();
        // A screen's choice wins over the same key in config.toml.
        save_window(home.path(), None, false, "local/small", Some(16_384)).unwrap();
        let s = save_catalog(home.path(), None, false, false).unwrap();
        assert!(!s.now.catalog);

        let cfg = config::load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.context_windows["x/model"], 32_000);
        assert_eq!(cfg.context_windows["local/small"], 16_384);
        assert_eq!(Some(&cfg.pricing["x/model"]), price.as_ref());
        assert_eq!(cfg.pricing["grok-4.6"].input_per_million, Some(9.0));
        assert!(!cfg.spend.catalog);
        assert_eq!(fs::read(home.path().join("config.toml")).unwrap(), before);
        let file = fs::read_to_string(home.path().join("models.toml")).unwrap();
        assert!(file.contains("schema = 1"), "{file}");
        assert!(
            !file.contains("grok-4.6"),
            "config.toml's rows are not copied: {file}"
        );

        // Cleared: config.toml's own value is back.
        let s = save_window(home.path(), None, false, "local/small", None).unwrap();
        assert_eq!(s.now.context_windows["local/small"], 8192);
        let s = save_price(home.path(), None, false, "x/model", None).unwrap();
        assert!(!s.now.pricing.contains_key("x/model"));
        assert_eq!(fs::read(home.path().join("config.toml")).unwrap(), before);
    }

    /// A trusted project's own value wins over a saved one, and the save
    /// says so rather than seeming to have done nothing.
    #[test]
    fn a_trusted_projects_value_wins_and_is_said() {
        let home = home();
        let project = tempfile::tempdir().unwrap();
        fs::create_dir_all(project.path().join(".ryter")).unwrap();
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[context_windows]\n\"x/model\" = 64000\n",
        )
        .unwrap();
        let s = save_window(
            home.path(),
            Some(project.path()),
            true,
            "x/model",
            Some(1000),
        )
        .unwrap();
        assert_eq!(s.now.context_windows["x/model"], 64_000);
        assert!(s.note.is_some());
        let s = save_window(
            home.path(),
            Some(project.path()),
            false,
            "x/model",
            Some(1000),
        )
        .unwrap();
        assert_eq!(
            s.now.context_windows["x/model"], 1000,
            "untrusted: not read"
        );
        assert!(s.note.is_none());
    }

    #[test]
    fn bad_saves_are_refused_before_anything_is_written() {
        let home = home();
        assert!(save_window(home.path(), None, false, "", Some(1)).is_err());
        assert!(save_window(home.path(), None, false, "m", Some(0)).is_err());
        let half = PriceOverride {
            input_per_million: Some(1.0),
            ..Default::default()
        };
        assert!(save_price(home.path(), None, false, "m", Some(half)).is_err());
        assert!(!home.path().join("models.toml").exists());
    }

    fn server(env: &[(&str, &str)]) -> McpServerConfig {
        McpServerConfig {
            command: "npx".into(),
            args: vec!["-y".into(), "srv".into()],
            enabled: false,
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            timeout_secs: None,
            project: false,
        }
    }

    /// Editing keeps an env value the screen never saw, takes a new one,
    /// drops one left out, and can rename.
    #[test]
    fn an_edit_keeps_unchanged_env_values_it_never_showed() {
        let mut servers = BTreeMap::new();
        servers.insert(
            "gh".to_string(),
            server(&[("TOKEN", "s3cret"), ("OLD", "x")]),
        );
        let mut edit = masked(&servers["gh"]);
        assert_eq!(edit.env["TOKEN"], None, "no value is sent to a screen");
        edit.name = "github".into();
        edit.env.remove("OLD");
        edit.env.insert("NEW".into(), Some("v".into()));
        edit.timeout_secs = Some(300);
        let name = edit_server(&mut servers, Some("gh"), &edit).unwrap();
        assert_eq!(name, "github");
        assert!(!servers.contains_key("gh"));
        let s = &servers["github"];
        assert_eq!(s.env["TOKEN"], "s3cret");
        assert_eq!(s.env["NEW"], "v");
        assert!(!s.env.contains_key("OLD"));
        assert_eq!(s.timeout_secs, Some(300));
        assert!(!s.enabled, "an edit leaves it off when it was off");
        // Its Debug never prints a value, nor does the edit's.
        let shown = format!("{s:?}");
        assert!(
            !shown.contains("s3cret") && shown.contains("TOKEN"),
            "{shown}"
        );
        edit.env.insert("TOKEN".into(), Some("n3w".into()));
        let shown = format!("{edit:?}");
        assert!(!shown.contains("n3w") && shown.contains("TOKEN"), "{shown}");
    }

    #[test]
    fn adds_and_edits_are_checked() {
        let mut servers = BTreeMap::new();
        servers.insert("a".to_string(), server(&[]));
        let add = |name: &str, command: &str| ServerEdit {
            name: name.into(),
            command: command.into(),
            ..Default::default()
        };
        assert!(
            edit_server(&mut servers, None, &add("a", "x")).is_err(),
            "exists"
        );
        assert!(edit_server(&mut servers, None, &add("  ", "x")).is_err());
        assert!(edit_server(&mut servers, None, &add("b", " ")).is_err());
        assert!(edit_server(&mut servers, Some("zz"), &add("b", "x")).is_err());
        let mut e = add("b", "x");
        e.env.insert("1BAD".into(), Some("v".into()));
        assert!(edit_server(&mut servers, None, &e).is_err());
        let mut e = add("b", "x");
        e.env.insert("KEY".into(), None);
        assert!(
            edit_server(&mut servers, None, &e).is_err(),
            "no value to keep"
        );
        let mut e = add("b", "x");
        e.timeout_secs = Some(0);
        assert!(edit_server(&mut servers, None, &e).is_err());
        assert_eq!(
            edit_server(&mut servers, None, &add("my server", "x")),
            Ok("my-server".into())
        );
        assert!(servers["my-server"].enabled, "a new server starts on");
        assert_eq!(parse_timeout("90s"), Ok(Some(90)));
        assert_eq!(parse_timeout(""), Ok(None));
        assert!(parse_timeout("0").is_err());
        assert!(parse_timeout("soon").is_err());
    }

    /// The window sends its whole list back (a toggle, a removal) with
    /// the env masked: the saved values stay.
    #[test]
    fn a_masked_list_sent_back_keeps_the_values() {
        let mut old = BTreeMap::new();
        old.insert("gh".to_string(), server(&[("TOKEN", "s3cret")]));
        old.insert("gone".to_string(), server(&[]));
        let mut sent = masked_all(&old);
        sent.remove("gone");
        sent.get_mut("gh").unwrap().enabled = Some(true);
        let json = serde_json::to_string(&sent).unwrap();
        assert!(!json.contains("s3cret"), "{json}");
        let back: BTreeMap<String, ServerEdit> = serde_json::from_str(&json).unwrap();
        let merged = merge_servers(&old, &back).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged["gh"].env["TOKEN"], "s3cret");
        assert!(merged["gh"].enabled);
    }

    /// An argument with a space, a quote or nothing in it survives the
    /// round trip through either screen's one-line field.
    #[test]
    fn arguments_with_spaces_survive_an_edit() {
        let args: Vec<String> = [
            "--root",
            "/home/u/My Projects",
            "--header",
            "Authorization: Bearer x",
            "say \"hi\"",
            "back\\slash",
            "it's",
            "",
            "-y",
        ]
        .map(String::from)
        .to_vec();
        let text = args_text(&args);
        assert_eq!(parse_args(&text), Ok(args.clone()), "{text}");
        assert_eq!(args_text(&["-y".into(), "srv".into()]), "-y srv");
        assert_eq!(
            parse_args("  -y  'a b' \"c d\"e  "),
            Ok(vec!["-y".to_string(), "a b".into(), "c de".into()])
        );
        assert!(parse_args("\"open").is_err());
        assert!(parse_args("'open").is_err());
        // Saving an edit keeps them as they were, and so does a toggle.
        let mut servers = BTreeMap::new();
        let mut s = server(&[]);
        s.args = args.clone();
        servers.insert("fs".to_string(), s);
        let mut edit = masked(&servers["fs"]);
        edit.name = "fs".into();
        edit.args = parse_args(&args_text(&edit.args)).unwrap();
        edit_server(&mut servers, Some("fs"), &edit).unwrap();
        assert_eq!(servers["fs"].args, args);
        let merged = merge_servers(&servers, &masked_all(&servers)).unwrap();
        assert_eq!(merged["fs"].args, args);
    }

    /// A name config.toml gave (a dot in it, say) is kept by a toggle and
    /// by an edit that leaves the name alone; its env values stay found.
    #[test]
    fn a_saved_name_is_kept_as_written() {
        let mut old = BTreeMap::new();
        old.insert("brave.search".to_string(), server(&[("KEY", "s3cret")]));
        old.insert("plain".to_string(), server(&[]));
        let merged = merge_servers(&old, &masked_all(&old)).unwrap();
        assert_eq!(merged["brave.search"].env["KEY"], "s3cret");
        assert!(!merged.contains_key("brave-search"));
        let mut edit = masked(&old["brave.search"]);
        edit.name = "brave.search".into();
        edit.timeout_secs = Some(30);
        assert_eq!(
            edit_server(&mut old, Some("brave.search"), &edit),
            Ok("brave.search".into())
        );
        assert_eq!(old["brave.search"].env["KEY"], "s3cret");
        assert_eq!(old["brave.search"].timeout_secs, Some(30));
        // A changed name is still made safe.
        edit.name = "brave search".into();
        assert_eq!(
            edit_server(&mut old, Some("brave.search"), &edit),
            Ok("brave-search".into())
        );
        assert_eq!(old["brave-search"].env["KEY"], "s3cret");
    }
}
