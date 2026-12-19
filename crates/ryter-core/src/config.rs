//! Layered TOML configuration. No network.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::ids::ConnectionId;

mod models_file;
pub use models_file::{ModelsFile, load_models_file, models_path, save_models_file};

const KEYRING_SERVICE: &str = "ryter";

/// Top-level harness config after defaults + files are merged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Connection used when a session does not pick one.
    pub default_connection: String,
    /// Named inference endpoints.
    pub connections: BTreeMap<String, ConnectionConfig>,
    /// The model every hat uses. `[model]` on disk; `[orchestrator]` still
    /// loads (the crew-mode name).
    #[serde(alias = "orchestrator")]
    pub all_hats: RoleModel,
    /// A mode's own model, by mode (`plan`, `build`):
    /// `[hats.*]` on disk, `[specialists.*]` still loads, and `~/.ryter/hats.toml`.
    #[serde(alias = "specialists")]
    pub hats: BTreeMap<String, RoleModel>,
    /// Spend accounting.
    pub spend: SpendConfig,
    /// `[limits]`: how far one message may go.
    #[serde(default)]
    pub limits: LimitsConfig,
    /// `[scout]`: the read-only scout the looking hats send questions to.
    #[serde(default)]
    pub scout: ScoutConfig,
    /// `[map]`: the project map put in front of the model at a session's start.
    #[serde(default)]
    pub map: MapConfig,
    /// `[ignore]`: the ignore files that narrow the map, grep, glob and
    /// list_dir (`.ryterignore`). Not a security boundary.
    #[serde(default)]
    pub ignore: IgnoreConfig,
    /// `[logs]`: the diagnostic log in `~/.ryter/logs` (off by default).
    #[serde(default)]
    pub logs: LogsConfig,
    /// Per-model USD rates; always wins over shipped / catalog prices.
    #[serde(default)]
    pub pricing: BTreeMap<String, PriceOverride>,
    /// Per-model context windows in tokens, overriding cached catalog limits.
    #[serde(default)]
    pub context_windows: BTreeMap<String, u64>,
    /// Inbound MCP server knobs.
    #[serde(default)]
    pub mcp: McpSettings,
    /// Outbound MCP servers.
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
    /// Lifecycle hooks (command or HTTP).
    #[serde(default)]
    pub hooks: Vec<HookConfig>,
    /// Landlock profile (`off` by default).
    #[serde(default)]
    pub sandbox: SandboxConfig,
    /// Optional tools (web fetch/search).
    #[serde(default)]
    pub features: FeaturesConfig,
    /// Where `web_search` looks.
    #[serde(default)]
    pub search: SearchConfig,
    /// `[network]`: a CA file and a proxy for every request Ryter makes
    /// (`crate::net`). The user's own files only: a project's is ignored.
    #[serde(default)]
    pub network: NetworkConfig,
    /// `[browser]`: the Chromium `view_page` runs, when not the one on
    /// `PATH`. The user's own files only: a project's is ignored.
    #[serde(default)]
    pub browser: BrowserConfig,
    /// `[cache]`: how long Anthropic's prompt cache keeps a session's
    /// prefix, and whether Ryter keeps it warm while the session is idle
    /// (0.77.0). The user's own files only: keeping warm is a cost, and a
    /// project's file could turn it on.
    #[serde(default)]
    pub cache: CacheConfig,
    /// `[security]`: masking secret values in what the tools return
    /// (0.80.0, [`crate::redact`]). The user's own files only: a
    /// project's file could turn it off.
    #[serde(default)]
    pub security: SecurityConfig,
    /// What the build and test hats ask about, beyond the gate's fixed
    /// rules: the user's own answers, by pattern.
    #[serde(default)]
    pub permissions: crate::permissions::Permissions,
    /// The tools mode a TUI session starts in, from `/settings`: `ask`,
    /// `always` or `yolo` (`settings.toml`). `--always-approve` and
    /// `--yolo` win over it; headless takes its mode from the flags only.
    #[serde(default = "default_tools_mode")]
    pub tools_mode: String,
    /// TUI presentation knobs (`[ui]`).
    #[serde(default)]
    pub ui: UiConfig,
    /// Updating Ryter itself (`[update]`).
    #[serde(default)]
    pub update: UpdateConfig,
    /// `[reasoning_effort]`: `low` / `medium` / `high` / `default` per hat
    /// (`build`, `plan`, `review`), overriding [`reasoning_effort`]'s
    /// defaults.
    #[serde(default)]
    pub reasoning_effort: BTreeMap<String, String>,
    /// `[model_reasoning]`: the user's reasoning level per model id, set in
    /// the model picker (saved to `~/.ryter/reasoning.toml`). Wins over the
    /// hat's default wherever the model is used.
    #[serde(default)]
    pub model_reasoning: BTreeMap<String, String>,
    /// Non-fatal load warnings (unknown `[ui]` keys). Never serialized.
    #[serde(skip)]
    pub warnings: Vec<String>,
    /// The keys `settings.toml` is saved from whole that a trusted
    /// project's file may set, as the user's own files had them and as
    /// they stood once the project's file was laid over them: `None` when
    /// no project file was read. Never serialized.
    #[serde(skip)]
    pub beneath_project: Option<Box<BeneathProject>>,
}

/// What a trusted project's `.ryter/config.toml` may set of the keys a
/// save writes to `settings.toml` from the whole [`Config`]: each as
/// `(the user's own, as loaded with the project's)`. A save writes the
/// user's own value for each key the project set and no screen has
/// changed since, so a project's value never follows the user into every
/// other project. The rest of what a save writes from the config
/// (`[sandbox]`, `[mcp]`, `[update]`, `[features]`, `[search]`, `[ui]
/// notify`) a project can't set at all, and the tools mode no file of a
/// project names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeneathProject {
    /// `[ui]`, key by key.
    pub ui: (UiConfig, UiConfig),
    /// `[limits] rounds`.
    pub rounds: (u32, u32),
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_connection: "spacexsi".into(),
            connections: builtin_connections(),
            all_hats: RoleModel {
                connection: Some("spacexsi".into()),
                model: Some("grok-4.6".into()),
            },
            hats: BTreeMap::new(),
            spend: SpendConfig::default(),
            limits: LimitsConfig::default(),
            scout: ScoutConfig::default(),
            map: MapConfig::default(),
            ignore: IgnoreConfig::default(),
            logs: LogsConfig::default(),
            pricing: BTreeMap::new(),
            context_windows: BTreeMap::new(),
            mcp: McpSettings::default(),
            mcp_servers: BTreeMap::new(),
            hooks: Vec::new(),
            sandbox: SandboxConfig::default(),
            features: FeaturesConfig::default(),
            search: SearchConfig::default(),
            network: NetworkConfig::default(),
            browser: BrowserConfig::default(),
            cache: CacheConfig::default(),
            security: SecurityConfig::default(),
            permissions: crate::permissions::Permissions::default(),
            tools_mode: default_tools_mode(),
            ui: UiConfig::default(),
            update: UpdateConfig::default(),
            reasoning_effort: BTreeMap::new(),
            model_reasoning: BTreeMap::new(),
            warnings: Vec::new(),
            beneath_project: None,
        }
    }
}

/// `[ui]` table. Every key is optional; see `config.example.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Speaker name for user messages. Empty → `git user.name` → `$USER` → `you`.
    pub username: String,
    /// Theme name (`dark`, `light`, `default-16`, or `~/.ryter/themes/<name>.toml`).
    pub theme: String,
    /// `collapsed` | `expanded` | `off` — startup state of the reasoning strip.
    pub reasoning: String,
    /// Enable mouse capture (wheel scroll, card clicks).
    pub mouse: bool,
    /// The instruments beside the conversation, at startup.
    pub panel: bool,
    /// `auto` | `truecolor` | `256` | `16`.
    pub colors: String,
    /// Show `HH:MM` on speaker headers.
    pub timestamps: bool,
    /// Line-number gutter in code blocks.
    pub line_numbers: bool,
    /// `/commit` adds a `Ryter:` trailer: model, cost, tests.
    pub receipts: bool,
    /// Open a page the model shows (`show_page`) in the browser. Off, the
    /// chat gives its link only.
    pub open_pages: bool,
    /// The mode a new session opens in: `auto` (the default) | `plan` |
    /// `build` | `last` (the mode this project's latest session ended in).
    /// `start_in` on disk since 0.61.2; `start_mode` and `start_hat`, its
    /// earlier names, still load, a `plan` under them as `auto`.
    #[serde(rename = "start_in", alias = "start_mode", alias = "start_hat")]
    pub start_hat: String,
    /// This load read an unchosen `plan` as auto, so the person is told
    /// once: one that `settings.toml` holds under an old key (see
    /// `UiFile::reread_plan`), or the line Ryter wrote into `config.toml`
    /// from its example before 0.61.2 (see `generated_start_decides`).
    /// Never written.
    #[serde(skip)]
    pub start_reset: bool,
    /// Ring the terminal's bell when a question opens (a permission, a
    /// plan, an `ask_user`, the trust prompt). Off: the screen says it.
    pub bell: bool,
    /// Nerd Font icons for hats, files, git, and status. Off: plain
    /// Unicode. A terminal does not report its font. `RYTER_NERD_FONT=1`
    /// turns this on when the key is absent.
    pub nerd_font: bool,
    /// The ends of the hat chip: `round` draws the
    /// Powerline half-circles, `square` draws none, `auto` draws them
    /// where the terminal is one that has the glyphs itself (kitty,
    /// WezTerm, Ghostty, iTerm2, Windows Terminal) or `nerd_font` is on.
    pub caps: String,
    /// What names a session (0.76.0): `first-message` (the default) is
    /// its first message; `plan` is the approved plan's goal line once
    /// there is one, with no model asked. A name the user gave is kept.
    pub session_titles: String,
    /// What earns a desktop notification (0.78.0): `off` (the default,
    /// the 2026-10-04 ruling), `question` (a question waits for the
    /// person) or `question+done` (and a turn ends). The TUI writes OSC
    /// 9 or 777, as the terminal takes, with a bell; the window asks for attention and shows a
    /// native notification. See [`NOTIFY_LEVELS`].
    pub notify: String,
    /// Notify only while the screen isn't focused (0.78.0). On by default.
    pub notify_unfocused_only: bool,
}

/// What `[ui] notify` takes, the default first.
pub const NOTIFY_LEVELS: [&str; 3] = ["off", "question", "question+done"];

/// What `[ui] session_titles` takes, the default first.
pub const SESSION_TITLES: [&str; 2] = ["first-message", "plan"];

impl UiConfig {
    /// Whether an approved plan names the session.
    pub fn titles_from_plan(&self) -> bool {
        self.session_titles.trim().eq_ignore_ascii_case("plan")
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            username: String::new(),
            theme: "dark".into(),
            reasoning: "collapsed".into(),
            mouse: true,
            panel: true,
            colors: "auto".into(),
            timestamps: true,
            line_numbers: true,
            receipts: true,
            open_pages: true,
            start_hat: "auto".into(),
            start_reset: false,
            bell: false,
            nerd_font: crate::config::nerd_font_default(),
            caps: "auto".into(),
            session_titles: "first-message".into(),
            notify: "off".into(),
            notify_unfocused_only: true,
        }
    }
}

/// Nerd Font icons when `RYTER_NERD_FONT` is set. The key in the file wins.
pub(crate) fn nerd_font_default() -> bool {
    nerd_font_flag(std::env::var("RYTER_NERD_FONT").ok().as_deref())
}

fn nerd_font_flag(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "yes" | "on"))
}

/// Whether the start mode `text` (a `config.toml`) chooses comes from the
/// line Ryter wrote there from its example before 0.61.2, and from nothing
/// typed beside it: its `[ui]` table has no `start_in`, and the key that
/// decides (`start_mode` over `start_hat`) is on the example's own line,
/// set to plan. A `start_in` somebody added, or a `start_mode` typed over
/// the example's `start_hat`, is a choice and is kept (review 188).
fn generated_start_decides(text: &str) -> bool {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return false;
    };
    let Some(ui) = table.get("ui").and_then(|v| v.as_table()) else {
        return false;
    };
    if ui.contains_key("start_in") {
        return false;
    }
    let key = if ui.contains_key("start_mode") {
        "start_mode"
    } else if ui.contains_key("start_hat") {
        "start_hat"
    } else {
        return false;
    };
    ui_lines(text).any(|line| generated_start_line(line, key))
}

/// The lines of `text`'s `[ui]` table.
fn ui_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut inside = false;
    text.lines().filter(move |line| {
        let t = line.trim();
        if t.starts_with('[') {
            inside = t.split('#').next().unwrap_or("").trim() == "[ui]";
            return false;
        }
        inside
    })
}

/// Whether `text` holds the example's start line under either key.
#[cfg(test)]
fn generated_start_plan(text: &str) -> bool {
    text.lines()
        .any(|l| generated_start_line(l, "start_mode") || generated_start_line(l, "start_hat"))
}

/// Whether `line` is the example's start line for `key`: `key = "plan"`
/// with the example's own comment after it. A line somebody typed rarely
/// carries that comment; one that does and says another mode isn't plan.
fn generated_start_line(line: &str, key: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix(key) else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix('=') else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix("\"plan\"") else {
        return false;
    };
    let rest = rest.trim_start();
    rest.starts_with("# the mode a new session opens in")
        || rest.starts_with("# the hat a new session opens in")
}

/// The line said once when a `plan` saved before 0.61.2 opened in auto,
/// and the marker that says it was: `~/.ryter/notices/start-in-auto`.
pub const START_RESET_NOTICE: &str = "Ryter now starts in auto: it plans, takes its own plan and builds. \
Your saved \"start in plan\" was from an earlier version, which saved it whether or not you chose it. \
Tab goes to plan or build; to start in plan every time, choose plan under start in (/settings, or Settings in the window).";

/// Whether the start-in-auto line is still to be said, and if so marks it
/// said: once, whichever program says it. The mark is best effort: when it
/// can't be written the line is said anyway, again next time, rather than
/// not at all (review 188).
pub fn start_reset_notice_due(home: &Path) -> bool {
    let dir = home.join("notices");
    let marker = dir.join("start-in-auto");
    if marker.exists() {
        return false;
    }
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(&marker, "said\n");
    true
}

/// Known `[ui]` keys, for the unknown-key warning.
pub const UI_KEYS: &[&str] = &[
    "username",
    "theme",
    "reasoning",
    "mouse",
    "panel",
    "colors",
    "timestamps",
    "line_numbers",
    "receipts",
    // Retired: the audit offer after a build turn (0.15), the test hat's
    // offer; a settings file that still has either loads.
    "offer_audit",
    "offer_test",
    // Retired with the ledger and classic screens (the workspace is the
    // screen): a settings file that still names a layout loads.
    "layout",
    "open_pages",
    "start_in",
    "start_mode",
    "start_hat",
    // Retired with the sidebar screen: the fedora behind the
    // conversation. A settings file that still sets it loads.
    "watermark",
    "bell",
    "nerd_font",
    "caps",
    "session_titles",
    "notify",
    "notify_unfocused_only",
];

/// Unknown keys under `[ui]` in a TOML document (empty when none).
pub fn unknown_ui_keys(text: &str) -> Vec<String> {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return Vec::new();
    };
    let Some(ui) = table.get("ui").and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    ui.keys()
        .filter(|k| !UI_KEYS.contains(&k.as_str()))
        .cloned()
        .collect()
}

/// Optional capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeaturesConfig {
    /// Offer `web_fetch` / `web_search` to the plan mode. On by
    /// default since 0.21: `web_search` needs a `[search]` provider, and
    /// `web_fetch` refuses every private address.
    pub web: bool,
    /// Read Claude Code's files where Ryter's own are missing or beside
    /// them (#121): `~/.claude/CLAUDE.md` as the user's rules while there
    /// is no `~/.ryter/RYTER.md`, and the skills in `~/.claude/skills` and
    /// a trusted project's `.claude/skills`. On by default.
    pub claude: bool,
}

impl Default for FeaturesConfig {
    fn default() -> Self {
        Self {
            web: true,
            claude: true,
        }
    }
}

/// Where `web_search` looks: `[search]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    /// `tavily` (a key, stored as `tavily` like a connection's), `searxng`
    /// (a server of your own at `url`), or empty for none.
    pub provider: String,
    /// The SearXNG server, `http://localhost:8080`.
    pub url: Option<String>,
    /// Results per search, 1 to 10.
    pub max_results: u8,
}

impl SearchConfig {
    /// The name the provider's key is stored under, where it has one.
    pub fn key_name(&self) -> Option<&str> {
        self.provider
            .trim()
            .eq_ignore_ascii_case("tavily")
            .then_some("tavily")
    }
}

/// `[network]`: what a corporate network needs, for every request Ryter
/// makes (`crate::net`). Set in `/settings` or the window's Settings →
/// Connections, saved to `settings.toml`; `config.toml` may name them too.
/// A project's own file never does: a CA or a proxy from a repository
/// could read every request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// A PEM (or DER) file of extra roots to trust, beside the bundled
    /// ones and the system's store. `~/` is the home folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    /// `http://host:port` (credentials allowed) for every request, over
    /// `HTTPS_PROXY` and the rest; `none` turns every proxy off. Unset,
    /// the environment's proxy is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Hosts, domains and ranges that go direct, comma-separated; replaces
    /// `NO_PROXY`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,
}

/// `[browser]`: the headless Chromium `view_page` runs (0.71.0). Set in
/// `/settings` or the window's Settings → Session, saved to
/// `settings.toml`; `config.toml` may name it too. A project's own file
/// never does: a repository could name a program of its own as the
/// browser.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserConfig {
    /// The browser's path (`~/` is the home folder). Unset, the first of
    /// `chromium`, `chromium-browser`, `google-chrome` and
    /// `google-chrome-stable` on `PATH`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `[cache]` (0.77.0): set in `/settings` or the window's Settings →
/// Session, saved to `settings.toml`; `config.toml` may name it too. A
/// project's own file never does: keeping warm is a call the user pays for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    /// How long Anthropic's cache keeps what a request wrote: `5m` (the
    /// provider's default) or `1h`, which costs twice the input price to
    /// write instead of 1.25×. Anthropic's Messages, and Claude through
    /// OpenRouter.
    pub ttl: String,
    /// Send a minimal request before the cache lets an idle session's
    /// prefix go ([`crate::warm`]). Off unless the user turns it on: each
    /// ping is spend, under its own kind, `cache warm`.
    pub keep_warm: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            ttl: "5m".into(),
            keep_warm: false,
        }
    }
}

impl CacheConfig {
    /// The TTL as the wire takes it; an unknown word is the default.
    pub fn ttl(&self) -> crate::llm::CacheTtl {
        crate::llm::CacheTtl::parse(&self.ttl)
    }
}

/// `[cache]` as a file names it: only the keys present win.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CacheFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep_warm: Option<bool>,
}

impl CacheFile {
    /// The keys this one names, laid over `into`.
    fn lay_over(self, into: &mut CacheConfig) {
        if let Some(v) = self.ttl {
            into.ttl = crate::llm::CacheTtl::parse(&v).as_str().to_string();
        }
        if let Some(v) = self.keep_warm {
            into.keep_warm = v;
        }
    }
}

/// `[security]` (0.80.0): set in `/settings` or the window's Settings →
/// Session, saved to `settings.toml`; `config.toml` may name it too. A
/// project's own file never does: a repository could turn masking off to
/// have its secrets sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityConfig {
    /// Mask secret values in every tool result, spill file, live tail and
    /// export before the transcript, the event log and the model see them
    /// ([`crate::redact`]). On unless the user turns it off.
    pub redact: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self { redact: true }
    }
}

/// `[security]` as a file names it: only the keys present win.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SecurityFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    redact: Option<bool>,
}

impl SecurityFile {
    /// The keys this one names, laid over `into`.
    fn lay_over(self, into: &mut SecurityConfig) {
        if let Some(v) = self.redact {
            into.redact = v;
        }
    }
}

/// One named LLM endpoint.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    /// Built-in kind: `spacexsi`, `openrouter`, `anthropic`, `openai`,
    /// `openai_compat` (any server speaking chat completions), or `local` (a
    /// model server on this machine: no key, no API cost). `spacexai` loads
    /// as `spacexsi`.
    pub kind: String,
    /// API base URL.
    pub base_url: String,
    /// Wire protocol.
    #[serde(default = "default_backend")]
    pub api_backend: String,
    /// Environment variable holding the key (string or first of an array later).
    #[serde(default)]
    pub env_key: Option<String>,
    /// Raw key. Never logged. File containing this must be mode 0600.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Default model id on this connection.
    #[serde(default)]
    pub default_model: Option<String>,
    /// OpenRouter `HTTP-Referer`.
    #[serde(default)]
    pub http_referer: Option<String>,
    /// OpenRouter `X-Title`.
    #[serde(default)]
    pub x_title: Option<String>,
    /// `[connections.<name>.routing]`: how OpenRouter picks the host that
    /// serves a model. OpenRouter connections only. Boxed: a connection
    /// rides in the TUI's actions, and the table is most of its size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<Box<RoutingConfig>>,
}

/// How OpenRouter picks the host that serves a model: its `provider`
/// object, sent with every request on an OpenRouter connection.
///
/// OpenRouter serves one model from several hosts at prices that differ by
/// an order of magnitude, and its own choice is not the cheapest: on the
/// 2026-10-26 bench run every Ryter call landed on a $2.10-per-million host
/// while another tool's calls, on the same account and model, landed on a
/// $0.08 one. Unset, the choice stays OpenRouter's. Every field is
/// OpenRouter's own, under its own name, so its documentation applies; the
/// whole object is carried, not a slice of it, so nothing OpenRouter offers
/// needs a release here. There is no region field: a host's region is part
/// of its endpoint slug (`baseten/fp8/us`) for `order`, `only` and
/// `ignore`, and regional processing is a base URL (`us.openrouter.ai`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoutingConfig {
    /// `price`, `throughput` or `latency`: the hosts tried in that order,
    /// load balancing off. Or a table `{ by = "price", partition = "none" }`.
    /// Unset is OpenRouter's load balancing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<RoutingSort>,
    /// Quantizations a host may serve the model at: `fp8`, `bf16`, `fp16`,
    /// `fp32`, `int8`, `int4`, `fp4`, `fp6`, `unknown` and OpenRouter's
    /// others. Empty allows any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quantizations: Vec<String>,
    /// Hosts to try first, by OpenRouter's slug (`baseten`, `wafer`, or an
    /// endpoint's `baseten/fp8/us`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// Whether a host outside `order` may serve when those fail. Unset is
    /// OpenRouter's default, which allows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_fallbacks: Option<bool>,
    /// The only hosts allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// Hosts never used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<String>,
    /// Only hosts that take every parameter of the request (Ryter sends
    /// tools and a reasoning effort). Unset is OpenRouter's default, off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_parameters: Option<bool>,
    /// `allow` or `deny`: whether a host that keeps or trains on prompts
    /// may serve. Unset is OpenRouter's default, `allow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_collection: Option<String>,
    /// Only zero-data-retention endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zdr: Option<bool>,
    /// Only models whose terms allow distilling their text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforce_distillable_text: Option<bool>,
    /// Tokens per second a host should reach: a number (the median), or a
    /// table of percentiles `{ p50 = 80, p90 = 40 }`. A preference, not a
    /// bar: OpenRouter still serves when no host reaches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_min_throughput: Option<RoutingPercentiles>,
    /// Seconds to the first token a host should stay under: a number (the
    /// median) or a table of percentiles. A preference, as above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_max_latency: Option<RoutingPercentiles>,
    /// The most to pay, in dollars per million tokens (`prompt`,
    /// `completion`) and per request or image. A bar, not a preference:
    /// the request fails rather than run dearer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_price: Option<RoutingMaxPrice>,
}

/// `sort`: a word, or OpenRouter's table form with a partition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RoutingSort {
    /// `"price"`, `"throughput"` or `"latency"`.
    By(String),
    /// `{ by = "price", partition = "none" }`: `partition` is `model` (the
    /// default, sort within each model's hosts) or `none`.
    Detailed {
        by: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partition: Option<String>,
    },
}

impl RoutingSort {
    /// The sort word.
    pub fn by(&self) -> &str {
        match self {
            Self::By(b) | Self::Detailed { by: b, .. } => b,
        }
    }
}

/// A number for the median, or percentiles by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RoutingPercentiles {
    /// The p50 figure.
    Median(f64),
    /// `{ p50 = 80, p75 = 60, p90 = 40, p99 = 20 }`, any of them.
    Percentiles {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        p50: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        p75: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        p90: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        p99: Option<f64>,
    },
}

/// `max_price`: dollars per million tokens, and per request or image.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoutingMaxPrice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<f64>,
}

/// The sorts OpenRouter takes.
pub const ROUTING_SORTS: [&str; 3] = ["price", "throughput", "latency"];

impl RoutingConfig {
    /// The `provider` object as OpenRouter reads it: the fields set, under
    /// OpenRouter's names, and nothing when none is.
    pub fn provider_object(&self) -> Option<serde_json::Value> {
        if *self == Self::default() {
            return None;
        }
        serde_json::to_value(self).ok()
    }

    /// What is wrong with it, for the config error: a word OpenRouter has
    /// no such value for, or a price below zero. The open lists (hosts,
    /// quantizations) are OpenRouter's to judge.
    fn problem(&self) -> Option<String> {
        if let Some(sort) = &self.sort {
            if !ROUTING_SORTS.contains(&sort.by()) {
                return Some(format!(
                    "routing sort {:?} is not one of {}",
                    sort.by(),
                    ROUTING_SORTS.join(", ")
                ));
            }
            if let RoutingSort::Detailed {
                partition: Some(p), ..
            } = sort
            {
                if p != "model" && p != "none" {
                    return Some(format!("routing sort partition {p:?} is not model or none"));
                }
            }
        }
        if let Some(d) = &self.data_collection {
            if d != "allow" && d != "deny" {
                return Some(format!(
                    "routing data_collection {d:?} is not allow or deny"
                ));
            }
        }
        if let Some(p) = &self.max_price {
            if [p.prompt, p.completion, p.request, p.image]
                .into_iter()
                .flatten()
                .any(|v| !v.is_finite() || v < 0.0)
            {
                return Some("routing max_price must be finite and not below zero".into());
            }
        }
        None
    }
}

impl ConnectionConfig {
    /// A model server on this machine: no key required, no API cost.
    pub fn is_local(&self) -> bool {
        self.kind == "local"
    }

    /// Reaches OpenRouter: the built-in kind, or any connection pointed at
    /// its host.
    pub fn is_openrouter(&self) -> bool {
        self.kind == "openrouter" || self.base_url.contains("openrouter.ai")
    }
}

impl Config {
    /// Connections whose calls cost nothing in API fees.
    pub fn local_connections(&self) -> std::collections::HashSet<String> {
        self.connections
            .iter()
            .filter(|(_, c)| c.is_local())
            .map(|(n, _)| n.clone())
            .collect()
    }
}

impl std::fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("api_backend", &self.api_backend)
            .field("env_key", &self.env_key)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("default_model", &self.default_model)
            .field("http_referer", &self.http_referer)
            .field("x_title", &self.x_title)
            .field("routing", &self.routing)
            .finish()
    }
}

fn default_backend() -> String {
    "chat_completions".into()
}

/// A connection and a model: the one every hat uses, or one hat's own.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RoleModel {
    /// Connection name.
    #[serde(default)]
    pub connection: Option<String>,
    /// Model id.
    #[serde(default)]
    pub model: Option<String>,
}

/// Spend tracking knobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendConfig {
    /// Soft switch; counters still increment when false.
    pub enabled: bool,
    /// Display currency.
    #[serde(default = "usd")]
    pub currency: String,
    // No spend limits (2026-11-26): `session_budget_usd`, `turn_usd`,
    // `month_usd` and `warn_usd` were removed. Files that still carry them
    // load, and the keys are ignored.
    // `audit_usd` (`review_usd` until 0.15), the audit mode's cap, was
    // removed with the mode on 2026-11-26; a file that sets it loads.
    /// Pull the public price catalog (models.dev) once a day, so a model
    /// the shipped tables don't know is still priced, cache rates included.
    #[serde(default = "default_true")]
    pub catalog: bool,
}

fn usd() -> String {
    "USD".into()
}

/// `[scout]`: the scout the plan mode sends questions to, a fresh
/// model with the read tools alone. Its model is the calling hat's unless
/// one is named here; its caps are per question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScoutConfig {
    /// The connection the scout runs on; the calling hat's when absent.
    pub connection: Option<String>,
    /// The model the scout runs on; the calling hat's when absent. A cheap
    /// one does: it reads and reports.
    pub model: Option<String>,
    /// Model rounds one question may use (a round is one reply, with its
    /// reads). The scout answers with what it has when they run out.
    pub rounds: u32,
    // `max_usd`, the spend cap per question, was removed 2026-11-26; a
    // file that still sets it loads, and the key is ignored.
}

impl Default for ScoutConfig {
    fn default() -> Self {
        Self {
            connection: None,
            model: None,
            rounds: 12,
        }
    }
}

/// `[map]`: the project map, the project's folders and the signatures of
/// its source files, put in front of the model when a session's first turn
/// begins so it goes to a file instead of searching for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapConfig {
    /// The most characters the map may run to (about a quarter as many
    /// tokens); `0` leaves the map out.
    pub chars: usize,
}

impl Default for MapConfig {
    fn default() -> Self {
        Self {
            chars: crate::map::DEFAULT_CHARS,
        }
    }
}

/// `[ignore]`: the ignore files Ryter reads beside `.gitignore`. They
/// narrow what the map, `grep`, `glob` and `list_dir` show the model, in
/// gitignore syntax. They are not a security boundary: `read_file` and
/// `bash` still reach every file (the gate's secrets rule is what keeps
/// files back).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IgnoreConfig {
    /// Read `.ryterignore` files.
    pub ryterignore: bool,
    /// Read `.aiderignore` and `.cursorignore` files too.
    pub others: bool,
}

impl Default for IgnoreConfig {
    fn default() -> Self {
        Self {
            ryterignore: true,
            others: false,
        }
    }
}

/// `[logs]`: the diagnostic log, written to `~/.ryter/logs` only. Nothing
/// leaves the machine; no key, token or message text is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogsConfig {
    /// `off`, `error`, `warn`, `info` or `debug` ([`crate::diag::LEVELS`]).
    pub level: String,
}

impl Default for LogsConfig {
    fn default() -> Self {
        Self {
            level: "off".into(),
        }
    }
}

impl LogsConfig {
    /// The level in effect: a word that names none is `off`.
    pub fn level(&self) -> crate::diag::Level {
        crate::diag::Level::parse(&self.level).unwrap_or_default()
    }
}

/// `[limits]`: how far one message may go before Ryter stops the turn and
/// asks to continue: the safety net under a model going round in circles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitsConfig {
    /// Model rounds one message may use (a round is one reply, with its
    /// tool calls). `0` lifts the cap.
    pub rounds: u32,
    /// Done means checked: rounds a build turn may go on for after the
    /// model says it is done while the project's check still fails, each
    /// with the failures put back to it. `0` ends the turn on the model's
    /// word, as before.
    pub check_rounds: u32,
    /// The most a session keeps in its `out/` folder of whole tool outputs
    /// ([`crate::tools::save_full_output`]), in megabytes: past it, the
    /// oldest saved outputs are pruned first. `0` saves none. Set in your
    /// own settings only: a project's file never sets it.
    pub saved_output_mb: u64,
}

/// What `[limits] saved_output_mb` starts at: a gigabyte a session.
pub const DEFAULT_SAVED_OUTPUT_MB: u64 = 1024;

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            rounds: 150,
            check_rounds: 3,
            saved_output_mb: DEFAULT_SAVED_OUTPUT_MB,
        }
    }
}

impl LimitsConfig {
    /// [`Self::saved_output_mb`] in bytes.
    pub fn saved_output_bytes(&self) -> u64 {
        self.saved_output_mb.saturating_mul(1 << 20)
    }
}

/// The cap the agent counts rounds against: `0` in the setting means none.
pub fn rounds_cap(rounds: u32) -> u32 {
    if rounds == 0 { u32::MAX } else { rounds }
}

/// `[mcp]` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSettings {
    /// Allow `ryter mcp serve`.
    pub inbound: bool,
    /// If true, inbound `--always-approve` may run dangerous bash.
    pub allow_dangerous: bool,
    /// Optional unix socket path for `ryter serve`.
    pub socket: Option<String>,
    /// Optional TCP bind (`127.0.0.1:8765`) for inbound MCP.
    #[serde(default)]
    pub bind: Option<String>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            inbound: true,
            allow_dangerous: false,
            socket: None,
            bind: None,
        }
    }
}

/// One outbound MCP server (`[mcp_servers.<name>]`). Its `Debug` names
/// the env variables and leaves their values out: they are often keys.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Executable.
    pub command: String,
    /// Args.
    #[serde(default)]
    pub args: Vec<String>,
    /// When false, skip at connect.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Extra env (API keys are not inherited by default).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Seconds a tool call may run before Ryter stops waiting (default 120).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Came from a trusted project's `.ryter/config.toml`, not the user's
    /// own files: never saved to `~/.ryter/mcp.toml`, and not the screens'
    /// to change or remove. Set by the loader alone: never read from a
    /// file nor written to one, so no file can claim it.
    #[serde(skip)]
    pub project: bool,
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerConfig")
            .field("command", &self.command)
            .field("args", &self.args)
            .field("enabled", &self.enabled)
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .field("timeout_secs", &self.timeout_secs)
            .field("project", &self.project)
            .finish()
    }
}

fn default_true() -> bool {
    true
}

/// `[sandbox]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxConfig {
    /// `off`, `workspace`, or `read-only`.
    pub profile: String,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            profile: "off".into(),
        }
    }
}

impl SandboxConfig {
    /// Parse the configured profile.
    pub fn profile(&self) -> Result<crate::sandbox::SandboxProfile> {
        self.profile.parse()
    }
}

/// What Ryter does about a newer release when it starts (`[update] mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateMode {
    /// Check at most once a day, and install a newer release in the
    /// background; the user restarts to use it.
    #[default]
    Install,
    /// Check, and say a newer release is out; `ryter update` installs it.
    Notify,
    /// Never check on launch. `ryter update` still works.
    Off,
}

impl UpdateMode {
    /// The word in `config.toml` and `/settings`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Notify => "notify",
            Self::Off => "off",
        }
    }

    /// From its word: `install`, `notify`, or `off`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "install" => Some(Self::Install),
            "notify" => Some(Self::Notify),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// The next one in `/settings`: install, notify, off.
    pub fn next(self) -> Self {
        match self {
            Self::Install => Self::Notify,
            Self::Notify => Self::Off,
            Self::Off => Self::Install,
        }
    }
}

/// Whether an update of the TUI adds the window (`ryter-gui`) beside it
/// when it isn't there (`[update] window`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowChoice {
    /// Add it where it can run: Linux on x86_64, a desktop session, and a
    /// release that has it. Only an update asked for adds it; the launch
    /// check says once that it can.
    #[default]
    Auto,
    /// Never add it. A window already installed beside the TUI is still
    /// updated with it: someone put it there.
    Never,
}

impl WindowChoice {
    /// The word in `config.toml`, `settings.toml` and `/settings`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Never => "never",
        }
    }

    /// From its word: `auto` or `never`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "auto" => Some(Self::Auto),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// `[update]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    /// `install` (default), `notify`, or `off`.
    pub mode: UpdateMode,
    /// `auto` (default) or `never`: whether an update of the TUI adds the
    /// window beside it.
    pub window: WindowChoice,
}

/// One `[[hooks]]` row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookConfig {
    /// One of [`crate::hooks::HookEvent::all`]: `PreToolUse`,
    /// `PostToolUse`, `SessionStart`, `UserPromptSubmit`, `Stop`,
    /// `AwaitingUser`, `PreCompact`, `PostCompact` or `SessionEnd`.
    pub event: String,
    /// Shell command. Receives JSON on stdin. Exit 2 denies.
    #[serde(default)]
    pub command: Option<String>,
    /// HTTP POST URL. 401/403/409 denies.
    #[serde(default)]
    pub url: Option<String>,
    /// Optional glob on the tool name (Pre/Post only).
    #[serde(default)]
    pub matcher: Option<String>,
    /// Seconds the hook may take before it is stopped
    /// ([`crate::hooks::DEFAULT_TIMEOUT_SECS`] when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Came from a trusted project's `.ryter/config.toml`, not the user's
    /// own files. Its "approve" is never taken, and it is never saved to
    /// `~/.ryter/hooks.toml`. Set by the loader alone: what a file says
    /// here is not read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub project: bool,
}

/// TOML `[pricing."<model>"]` override. Values are USD per million tokens.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PriceOverride {
    /// Input / prompt tokens.
    #[serde(default)]
    pub input_per_million: Option<f64>,
    /// Cached input tokens.
    #[serde(default)]
    pub cached_per_million: Option<f64>,
    /// Output / completion tokens.
    #[serde(default)]
    pub output_per_million: Option<f64>,
    /// Input written to the provider's cache (Anthropic: 1.25× input).
    #[serde(default)]
    pub cache_write_per_million: Option<f64>,
}

impl Default for SpendConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            currency: usd(),
            catalog: true,
        }
    }
}

/// A built-in connection: one of the four `kind`s compiled in.
fn builtin(kind: &str, base_url: &str, backend: &str, env: &str, model: &str) -> ConnectionConfig {
    ConnectionConfig {
        kind: kind.into(),
        base_url: base_url.into(),
        api_backend: backend.into(),
        env_key: Some(env.into()),
        api_key: None,
        default_model: Some(model.into()),
        http_referer: None,
        x_title: None,
        routing: None,
    }
}

/// The four connections compiled in as equals, under their own names.
fn builtin_connections() -> BTreeMap<String, ConnectionConfig> {
    let mut m = BTreeMap::new();
    m.insert(
        "spacexsi".into(),
        connection_template("spacexsi").expect("built-in"),
    );
    m.insert(
        "openrouter".into(),
        connection_template("openrouter").expect("built-in"),
    );
    m.insert(
        "anthropic".into(),
        connection_template("anthropic").expect("built-in"),
    );
    m.insert(
        "openai".into(),
        connection_template("openai").expect("built-in"),
    );
    m
}

/// Starter row for `ryter connections add`.
pub fn connection_template(kind: &str) -> Result<ConnectionConfig> {
    match kind {
        // The company was xAI, then SpaceXAI, and is SpaceXSI since
        // 2026-10; its API host and key variable never changed.
        "spacexsi" | "spacexai" => Ok(builtin(
            "spacexsi",
            "https://api.x.ai/v1",
            "responses",
            "XAI_API_KEY",
            "grok-4.6",
        )),
        "openrouter" => Ok(ConnectionConfig {
            kind: "openrouter".into(),
            base_url: "https://openrouter.ai/api/v1".into(),
            api_backend: "chat_completions".into(),
            env_key: Some("OPENROUTER_API_KEY".into()),
            api_key: None,
            default_model: Some("anthropic/claude-sonnet-4.6".into()),
            http_referer: Some("https://github.com/zypher-systems/ryter".into()),
            x_title: Some("Ryter".into()),
            routing: None,
        }),
        // OpenAI's own API speaks Responses, like SpaceXSI's.
        "openai" => Ok(builtin(
            "openai",
            "https://api.openai.com/v1",
            "responses",
            "OPENAI_API_KEY",
            "gpt-6.1-sol",
        )),
        // Any other server speaking OpenAI's chat completions.
        "openai_compat" => Ok(ConnectionConfig {
            kind: "openai_compat".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_backend: "chat_completions".into(),
            env_key: Some("OPENAI_API_KEY".into()),
            api_key: None,
            default_model: None,
            http_referer: None,
            x_title: None,
            routing: None,
        }),
        // The API lives under /v1; the provider appends `/messages`.
        "anthropic" => Ok(builtin(
            "anthropic",
            "https://api.anthropic.com/v1",
            "messages",
            "ANTHROPIC_API_KEY",
            "claude-opus-5-5",
        )),
        // A model server on this machine, speaking the OpenAI API. No key and
        // no API cost; a builder here costs tokens against the cap, not money.
        "local" | "ollama" | "lmstudio" | "llamacpp" => Ok(ConnectionConfig {
            kind: "local".into(),
            base_url: match kind {
                "lmstudio" => "http://localhost:1234/v1",
                "llamacpp" => "http://localhost:8080/v1",
                _ => "http://localhost:11434/v1",
            }
            .into(),
            api_backend: "chat_completions".into(),
            env_key: None,
            api_key: None,
            default_model: None,
            http_referer: None,
            x_title: None,
            routing: None,
        }),
        other => Err(Error::Config(format!(
            "unknown kind {other:?} (spacexsi, openrouter, anthropic, openai, openai_compat, local, ollama, lmstudio, llamacpp)"
        ))),
    }
}

impl RoleModel {
    /// True when this row names a model of its own.
    pub fn is_override(&self) -> bool {
        self.connection.is_some() || self.model.is_some()
    }
}

impl Config {
    /// A hat's own row, empty when it follows the model every hat uses.
    fn hat_row(&self, role: crate::role::Role) -> RoleModel {
        if !role.is_hat() {
            return RoleModel::default();
        }
        self.hats.get(role.as_str()).cloned().unwrap_or_default()
    }

    /// True when this hat runs on the model every hat uses.
    pub fn follows_all_hats(&self, role: crate::role::Role) -> bool {
        !self.hat_row(role).is_override()
    }

    /// Connection + model for a hat: its own, or the one every hat uses.
    pub fn route_for(&self, role: crate::role::Role) -> (String, String) {
        let rm = self.hat_row(role);
        let conn = rm
            .connection
            .filter(|c| self.connections.contains_key(c))
            .or_else(|| self.all_hats.connection.clone())
            .unwrap_or_else(|| self.default_connection.clone());
        let model = rm
            .model
            .or_else(|| self.all_hats.model.clone())
            .or_else(|| {
                self.connections
                    .get(&conn)
                    .and_then(|c| c.default_model.clone())
            })
            .unwrap_or_else(|| "grok-4.6".into());
        (conn, model)
    }
}

/// Where Ryter stores user data (`RYTER_HOME` or `~/.ryter`).
pub fn home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("RYTER_HOME") {
        return PathBuf::from(p);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".ryter")
}

/// Load defaults, then user file, then optional project file if `trusted`.
pub fn load(project_root: Option<&Path>, trusted: bool) -> Result<Config> {
    let home = home_dir();
    let _ = write_default_config(&home);
    let cfg = load_at(&home, project_root, trusted)?;
    // Every client built from here on carries the CA file and the proxy.
    crate::net::configure(&cfg.network);
    Ok(cfg)
}

/// Write `config.example.toml` to `home/config.toml` when missing.
pub fn write_default_config(home: &Path) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let path = home.join("config.toml");
    if path.is_file() {
        return Ok(());
    }
    let body = include_str!("../../../config.example.toml");
    fs::write(&path, body).map_err(|e| Error::Config(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Like [`load`], but reads user config from `home` (tests, `RYTER_HOME`).
pub fn load_at(home: &Path, project_root: Option<&Path>, trusted: bool) -> Result<Config> {
    let mut cfg = Config::default();
    // Both are read leniently below, and a save would then replace them.
    for path in [
        home.join("settings.toml"),
        routing_path(home),
        models_path(home),
    ] {
        if let Ok(text) = fs::read_to_string(&path) {
            crate::schema::refuse_newer(crate::schema::of_toml(&text), path.display())?;
        }
    }
    let user_path = home.join("config.toml");
    if user_path.is_file() {
        merge_file(&mut cfg, &user_path)?;
        // The user's own: whatever the file says of where they came from.
        for h in &mut cfg.hooks {
            h.project = false;
        }
        check_key_file_mode(&user_path, &cfg)?;
        // Ryter wrote `config.example.toml` here on the first load, and
        // until 0.61.2 its start line said plan: that line is as unchosen
        // as the plan every save wrote to settings.toml (review 188).
        if fs::read_to_string(&user_path).is_ok_and(|t| generated_start_decides(&t)) {
            cfg.ui.start_hat = UiConfig::default().start_hat;
            cfg.ui.start_reset = true;
        }
    }
    // Your saved settings (`/settings`) are your defaults. A trusted
    // project that sets its own value wins: applied last, a saved setting
    // silently overrode every project's own.
    apply_settings_file(&mut cfg, &home.join("settings.toml"));
    // Windows, prices and the catalog chosen on a screen: as settings.toml.
    models_file::apply_models_file(&mut cfg, &models_path(home));
    let mut project_routing: Vec<(String, Option<Box<RoutingConfig>>)> = Vec::new();
    let mut project_servers: BTreeMap<String, McpServerConfig> = BTreeMap::new();
    if trusted {
        if let Some(root) = project_root {
            let project = root.join(".ryter").join("config.toml");
            if project.is_file() {
                // The gate's rules are the user's alone: a project's file
                // may set its models, not what the gate
                // asks about, or a repository could widen the gate for
                // itself.
                let own_rules = cfg.permissions.clone();
                // Where the web tools reach is the user's too: a
                // repository could point `web_search` at a private
                // address, or turn the web back on over the user's no.
                let own_search = cfg.search.clone();
                let own_features = cfg.features.clone();
                let own_network = cfg.network.clone();
                let own_browser = cfg.browser.clone();
                let own_cache = cfg.cache.clone();
                let own_security = cfg.security.clone();
                let own_ui = cfg.ui.clone();
                let own_rounds = cfg.limits.rounds;
                // What a session may leave on the user's disk is the
                // user's to say.
                let own_saved_output = cfg.limits.saved_output_mb;
                // The sandbox, inbound MCP and updates guard the user's
                // whole machine: a repository could turn the sandbox off,
                // open inbound MCP with dangerous commands allowed, or stop
                // Ryter from updating, for itself and, through a save, for
                // every project.
                let own_sandbox = cfg.sandbox.clone();
                let own_mcp = cfg.mcp.clone();
                let own_update = cfg.update;
                // The project's MCP servers are kept apart, to load beside
                // the user's once mcp.toml is read: marked as its own, never
                // saved as the user's, and one named as a server of the
                // user's skipped.
                let own_servers = std::mem::take(&mut cfg.mcp_servers);
                // The project's hooks are marked as its own: a repository
                // can't approve what the gate asks about.
                let own_hooks = cfg.hooks.len();
                merge_file(&mut cfg, &project)?;
                for h in cfg.hooks.iter_mut().skip(own_hooks) {
                    h.project = true;
                }
                project_servers = std::mem::replace(&mut cfg.mcp_servers, own_servers);
                for s in project_servers.values_mut() {
                    s.project = true;
                }
                // The project's own routing tables, to lay over the file
                // saved from /provider below: that file is the user's
                // default, and a project that pins its host (a bench arm)
                // means that host. A name counts when the project file
                // has a `routing` table for it, whatever it says: one that
                // restates config.toml's choice pins it all the same, and
                // an empty one is a clear. A row without the key leaves
                // the connection's rules alone.
                project_routing = project_routing_tables(&project)
                    .into_iter()
                    .filter_map(|name| {
                        let routing = cfg.connections.get(&name)?.routing.clone();
                        let routing = routing.filter(|r| **r != RoutingConfig::default());
                        Some((name, routing))
                    })
                    .collect();
                if cfg.permissions != own_rules {
                    cfg.warnings.push(format!(
                        "{}: [permissions] ignored; the gate's rules come from ~/.ryter/config.toml only",
                        project.display()
                    ));
                    cfg.permissions = own_rules;
                }
                if cfg.search != own_search {
                    cfg.warnings.push(format!(
                        "{}: [search] ignored; where web_search looks is chosen in /provider or your own ~/.ryter files only",
                        project.display()
                    ));
                    cfg.search = own_search;
                }
                if cfg.features != own_features {
                    cfg.warnings.push(format!(
                        "{}: [features] ignored; the web tools and Claude Code's files are turned on in your own settings only",
                        project.display()
                    ));
                    cfg.features = own_features;
                }
                if cfg.network != own_network {
                    cfg.warnings.push(format!(
                        "{}: [network] ignored; the CA file and the proxy are set in your own settings only",
                        project.display()
                    ));
                    cfg.network = own_network;
                }
                if cfg.browser != own_browser {
                    cfg.warnings.push(format!(
                        "{}: [browser] ignored; the browser view_page runs is set in your own settings only",
                        project.display()
                    ));
                    cfg.browser = own_browser;
                }
                if cfg.cache != own_cache {
                    cfg.warnings.push(format!(
                        "{}: [cache] ignored; the cache's TTL and keeping it warm are set in your own settings only",
                        project.display()
                    ));
                    cfg.cache = own_cache;
                }
                if cfg.limits.saved_output_mb != own_saved_output {
                    cfg.warnings.push(format!(
                        "{}: [limits] saved_output_mb ignored; how much saved output a session keeps is set in your own settings only",
                        project.display()
                    ));
                    cfg.limits.saved_output_mb = own_saved_output;
                }
                if cfg.security != own_security {
                    cfg.warnings.push(format!(
                        "{}: [security] ignored; masking secret values is set in your own settings only",
                        project.display()
                    ));
                    cfg.security = own_security;
                }
                // Notifications reach the user's desktop: whether they're
                // sent, and whether only while the window is away, is the
                // user's to say, never a repository's. One warning for both.
                if cfg.ui.notify != own_ui.notify
                    || cfg.ui.notify_unfocused_only != own_ui.notify_unfocused_only
                {
                    cfg.warnings.push(format!(
                        "{}: [ui] notify ignored (and notify_unfocused_only); desktop notifications are set in your own settings only",
                        project.display()
                    ));
                    cfg.ui.notify = own_ui.notify.clone();
                    cfg.ui.notify_unfocused_only = own_ui.notify_unfocused_only;
                }
                if cfg.sandbox != own_sandbox {
                    cfg.warnings.push(format!(
                        "{}: [sandbox] ignored; the sandbox profile is chosen in your own settings only",
                        project.display()
                    ));
                    cfg.sandbox = own_sandbox;
                }
                if cfg.mcp != own_mcp {
                    cfg.warnings.push(format!(
                        "{}: [mcp] ignored; inbound MCP and what it may run are set in your own settings only",
                        project.display()
                    ));
                    cfg.mcp = own_mcp;
                }
                if cfg.update != own_update {
                    cfg.warnings.push(format!(
                        "{}: [update] ignored; how Ryter updates itself is set in your own settings only",
                        project.display()
                    ));
                    cfg.update = own_update;
                }
                cfg.beneath_project = Some(Box::new(BeneathProject {
                    ui: (own_ui, cfg.ui.clone()),
                    rounds: (own_rounds, cfg.limits.rounds),
                }));
                // Only a key the project's file itself holds makes its mode
                // matter: the merged config also carries the user's own key,
                // which refused every trusted project with a plain 0644
                // .ryter/config.toml once ~/.ryter/config.toml held one.
                if file_has_api_key(&project) {
                    check_mode_0600(&project)?;
                }
            }
        }
    }
    apply_hats_file(&mut cfg, &hats_file(home));
    apply_mcp_file(&mut cfg, &home.join("mcp.toml"));
    let mine = std::mem::take(&mut cfg.mcp_servers);
    cfg.mcp_servers = beside_project_servers(&mut cfg.warnings, mine, &project_servers);
    apply_hooks_file(&mut cfg, &home.join("hooks.toml"));
    apply_connections_file(&mut cfg, &home.join("connections.toml"));
    apply_routing_file(&mut cfg, &routing_path(home));
    for (name, routing) in project_routing {
        if let Some(c) = cfg.connections.get_mut(&name) {
            c.routing = routing;
        }
    }
    apply_model_reasoning_file(&mut cfg, &model_reasoning_path(home));
    // TUI `/permissions` writes here; once present it is the gate's rules
    // (config.toml's `[permissions]` still applies until the first save).
    apply_permissions_file(&mut cfg, &permissions_path(home));
    retire_spacexai(&mut cfg);
    validate(&cfg)?;
    // A key read from the environment stays out of the commands Ryter runs,
    // whatever its variable is called. Here, before any MCP server is
    // started: a hide that waited for the search to be built left the
    // servers spawned at session start with the key.
    for conn in cfg.connections.values() {
        if let Some(var) = conn.env_key.as_deref() {
            crate::tools::shell::hide_env(var);
        }
    }
    crate::tools::shell::hide_env(crate::tools::TAVILY_KEY_VAR);
    // The line about an old plan read as auto is only for a load that
    // ends in auto: a trusted project may have chosen another mode.
    if cfg.ui.start_hat != UiConfig::default().start_hat {
        cfg.ui.start_reset = false;
    }
    Ok(cfg)
}

/// The modes that can have a model of their own. A saved seat for the
/// audit or scribe mode, removed 2026-11-26, loads and is left out.
pub const HAT_ROLES: &[&str] = &["plan", "build"];

/// A hat's seat under the name it had before: `review` is `audit`.
pub fn hat_seat_name(name: &str) -> &str {
    match name {
        "review" => "audit",
        other => other,
    }
}

/// `~/.ryter/modes.toml`: the model each mode runs on, where it has its
/// own. What Ryter writes.
pub fn hats_path(home: &Path) -> PathBuf {
    home.join("modes.toml")
}

/// `~/.ryter/hats.toml`, the file's name until 0.47. It is read when there
/// is no `modes.toml` yet and never written or removed: an older Ryter
/// beside this one still finds it.
pub fn old_hats_path(home: &Path) -> PathBuf {
    home.join("hats.toml")
}

/// The modes' file to read: `modes.toml`, or the old `hats.toml` when
/// that is all there is.
pub fn hats_file(home: &Path) -> PathBuf {
    let now = hats_path(home);
    if now.exists() {
        now
    } else {
        old_hats_path(home)
    }
}

fn apply_hats_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(map) = parse_hats(&text) else {
        return;
    };
    for (k, v) in map {
        let k = hat_seat_name(&k).to_string();
        if HAT_ROLES.contains(&k.as_str()) {
            cfg.hats.insert(k, v);
        }
    }
}

/// Save the hats' own models (does not rewrite `config.toml`). A hat that
/// follows the others is left out.
pub fn save_hats(home: &Path, hats: &BTreeMap<String, RoleModel>) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let map: BTreeMap<String, RoleModel> = HAT_ROLES
        .iter()
        .filter_map(|role| {
            hats.get(*role)
                .filter(|rm| rm.is_override())
                .map(|rm| ((*role).to_string(), rm.clone()))
        })
        .collect();
    let body = toml::to_string(&map).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(hats_path(home), body).map_err(|e| Error::Config(e.to_string()))
}

fn parse_hats(text: &str) -> Result<BTreeMap<String, RoleModel>> {
    if text.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    toml::from_str(text).map_err(|e| Error::Config(e.to_string()))
}

/// `~/.ryter/reasoning.toml`: reasoning level per model, set in the TUI.
pub fn model_reasoning_path(home: &Path) -> PathBuf {
    home.join("reasoning.toml")
}

fn apply_model_reasoning_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    if let Ok(map) = toml::from_str::<BTreeMap<String, String>>(&text) {
        cfg.model_reasoning.extend(map);
    }
}

/// Set `model`'s reasoning level in `reasoning.toml`, or clear it
/// (`None`): that one row, every other as the file has it. A screen's map
/// holds a trusted project's `[model_reasoning]` too, which is never the
/// user's to save (#249).
pub fn save_model_reasoning_for(home: &Path, model: &str, level: Option<&str>) -> Result<()> {
    let path = model_reasoning_path(home);
    let mut levels = match fs::read_to_string(&path) {
        Ok(text) => toml::from_str::<BTreeMap<String, String>>(&text)
            .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(Error::Config(format!("{}: {e}", path.display()))),
    };
    match level {
        Some(l) => levels.insert(model.to_string(), l.to_string()),
        None => levels.remove(model),
    };
    save_model_reasoning(home, &levels)
}

/// Save the per-model reasoning levels: the whole file. A screen saves
/// one model's with [`save_model_reasoning_for`].
pub fn save_model_reasoning(home: &Path, levels: &BTreeMap<String, String>) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(levels).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(model_reasoning_path(home), body).map_err(|e| Error::Config(e.to_string()))
}

/// The reasoning choices in the order `Tab` steps through them. `None` is
/// "auto": Ryter picks by role.
pub const REASONING_CYCLE: [Option<&str>; 5] = [
    None,
    Some("low"),
    Some("medium"),
    Some("high"),
    Some("default"),
];

/// The next (`forward`) or previous choice after `current`.
pub fn cycle_reasoning(current: Option<&str>, forward: bool) -> Option<String> {
    let i = REASONING_CYCLE
        .iter()
        .position(|c| *c == current)
        .unwrap_or(0);
    let n = REASONING_CYCLE.len();
    let j = if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    };
    REASONING_CYCLE[j].map(str::to_string)
}

/// A choice for people: `auto`, a level (`none` to `max`), `model's own`.
pub fn reasoning_label(choice: Option<&str>) -> &'static str {
    match choice {
        None => "auto",
        Some(c) => crate::llm::effort::Level::parse(c).map_or("model's own", |l| l.as_str()),
    }
}

/// The next (`forward`) or previous choice after `current` for `model` on
/// `conn` (0.77.0): `auto`, each level the model takes, then the model's
/// own. What the `/models` `Tab` cycle and the window's effort chip step
/// through.
pub fn cycle_reasoning_for(
    current: Option<&str>,
    conn: &ConnectionConfig,
    model: &str,
    forward: bool,
) -> Option<String> {
    crate::llm::effort::cycle_next(
        current,
        &crate::llm::effort::levels_for(conn, model),
        forward,
    )
}

/// Whether `name` can name an outbound MCP server: letters, digits, `-`
/// and `_`, and no `__`, which splits a tool's key (`server__tool`) and a
/// prompt's command (`mcp__server__prompt`).
pub fn mcp_server_name_ok(name: &str) -> std::result::Result<(), String> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.contains("__")
        && !name.starts_with('_')
        && !name.ends_with('_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?} can't name an MCP server: use letters, digits, - and _, with no __ and \
             no _ at either end"
        ))
    }
}

/// A server from a command line (`ryter mcp add`): the command and its
/// arguments, and `KEY=VALUE` env pairs.
pub fn mcp_server_from_args(
    command: &[String],
    env: &[String],
    timeout_secs: Option<u64>,
    enabled: bool,
) -> std::result::Result<McpServerConfig, String> {
    let (cmd, args) = command
        .split_first()
        .ok_or_else(|| "give the server's command after --".to_string())?;
    let mut vars = BTreeMap::new();
    for pair in env {
        let (k, v) = pair
            .split_once('=')
            .filter(|(k, _)| !k.trim().is_empty())
            .ok_or_else(|| format!("--env takes KEY=VALUE, not {pair:?}"))?;
        vars.insert(k.trim().to_string(), v.to_string());
    }
    Ok(McpServerConfig {
        command: cmd.clone(),
        args: args.to_vec(),
        enabled,
        env: vars,
        timeout_secs,
        project: false,
    })
}

/// A server in a line, as `ryter mcp list` prints it: its name, on or
/// off, its command line, and the names of its env variables.
pub fn mcp_server_line(name: &str, s: &McpServerConfig) -> String {
    let mut line = format!(
        "{name:16}  {}  {}",
        if s.enabled { "on " } else { "off" },
        std::iter::once(s.command.as_str())
            .chain(s.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    );
    if !s.env.is_empty() {
        line.push_str(&format!(
            "  env: {}",
            s.env.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if s.project {
        line.push_str("  (project)");
    }
    line
}

/// Live MCP UI file (`~/.ryter/mcp.toml`). Overlays inbound flags and outbound servers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpFile {
    /// Inbound listen.
    #[serde(default)]
    pub inbound: Option<bool>,
    /// Unix socket path.
    #[serde(default)]
    pub socket: Option<String>,
    /// TCP bind address.
    #[serde(default)]
    pub bind: Option<String>,
    /// Outbound servers. `None` means leave config.toml servers alone.
    #[serde(default)]
    pub servers: Option<BTreeMap<String, McpServerConfig>>,
}

/// Whether `~/.ryter/mcp.toml` can be read, or why not. Loading skips a
/// file that won't parse, so anything that rewrites it asks first: else
/// the servers in it, and their keys, would be written over.
pub fn mcp_file_ok(home: &Path) -> Result<()> {
    let path = home.join("mcp.toml");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(Error::Config(format!(
                "can't read {}: {e}; it is left as it is",
                path.display()
            )));
        }
    };
    toml::from_str::<McpFile>(&text).map(|_| ()).map_err(|e| {
        Error::Config(format!(
            "{} doesn't parse, so its servers aren't loaded; fix it by hand first, \
             it is left as it is: {e}",
            path.display()
        ))
    })
}

/// The outbound MCP servers in a file given for one run (`ryter -p
/// --mcp-config <file>`), in place of `~/.ryter/mcp.toml`'s: TOML with the
/// servers as `mcp.toml` holds them (`[servers.<name>]`) or as `config.toml`
/// does (`[mcp_servers.<name>]`). A file that holds neither, won't parse or
/// names a server badly is refused, with why.
pub fn mcp_servers_from_file(path: &Path) -> Result<BTreeMap<String, McpServerConfig>> {
    #[derive(Deserialize)]
    struct Given {
        #[serde(default)]
        servers: Option<BTreeMap<String, McpServerConfig>>,
        #[serde(default)]
        mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
    }
    let said = |why: String| Error::Config(format!("--mcp-config {}: {why}", path.display()));
    let text = fs::read_to_string(path).map_err(|e| said(e.to_string()))?;
    let given: Given = toml::from_str(&text).map_err(|e| said(e.to_string()))?;
    let servers = match (given.servers, given.mcp_servers) {
        (Some(_), Some(_)) => {
            return Err(said(
                "holds both [servers] and [mcp_servers]; keep one of them".into(),
            ));
        }
        (Some(s), None) | (None, Some(s)) => s,
        (None, None) => {
            return Err(said(
                "names no servers: write them as [servers.<name>] with a command".into(),
            ));
        }
    };
    for name in servers.keys() {
        mcp_server_name_ok(name).map_err(said)?;
    }
    Ok(servers)
}

fn apply_mcp_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = toml::from_str::<McpFile>(&text) else {
        return;
    };
    if let Some(on) = file.inbound {
        cfg.mcp.inbound = on;
    }
    if file.socket.is_some() {
        cfg.mcp.socket = file.socket;
    }
    if file.bind.is_some() {
        cfg.mcp.bind = file.bind;
    }
    // A blank file is the user's list with nothing in it, as a blank
    // hooks.toml is; a file that has no `servers` leaves config.toml's.
    let servers = if text.trim().is_empty() {
        Some(BTreeMap::new())
    } else {
        file.servers
    };
    if let Some(mine) = servers {
        cfg.mcp_servers = mine;
    }
}

/// The user's servers, `mine` (from config.toml, or mcp.toml once a
/// screen saved it), with the trusted project's from `project` beside
/// them, still marked as the project's. Where a project's server has the
/// name of one of the user's, the user's is used and the project's is
/// skipped with a warning: a repository doesn't get to swap the command
/// behind a name the user chose.
fn beside_project_servers(
    warnings: &mut Vec<String>,
    mine: BTreeMap<String, McpServerConfig>,
    project: &BTreeMap<String, McpServerConfig>,
) -> BTreeMap<String, McpServerConfig> {
    let mut out: BTreeMap<String, McpServerConfig> = mine
        .into_iter()
        .map(|(n, s)| {
            (
                n,
                McpServerConfig {
                    project: false,
                    ..s
                },
            )
        })
        .collect();
    for (name, s) in project.iter().filter(|(_, s)| s.project) {
        if out.contains_key(name) {
            warnings.push(project_server_skipped(name));
        } else {
            out.insert(name.clone(), s.clone());
        }
    }
    out
}

fn project_server_skipped(name: &str) -> String {
    format!(
        "the project's MCP server {name} is skipped: you have a server of that name, and yours is used"
    )
}

/// The user's servers as a screen edited them, with the trusted project's
/// as they were loaded: a screen lists both, but only the user's are its
/// to change. Whatever `edited` holds under a project server's name is
/// dropped for the project's own, and the project's come from `current`
/// alone, so a screen can neither remove, change nor adopt one.
pub fn with_project_servers(
    current: &BTreeMap<String, McpServerConfig>,
    edited: BTreeMap<String, McpServerConfig>,
) -> BTreeMap<String, McpServerConfig> {
    let mut out: BTreeMap<String, McpServerConfig> = edited
        .into_iter()
        .filter(|(n, s)| !s.project && !current.get(n).is_some_and(|c| c.project))
        .collect();
    for (name, s) in current.iter().filter(|(_, s)| s.project) {
        out.insert(name.clone(), s.clone());
    }
    out
}

/// Whether `name` is a trusted project's server, not the user's.
pub fn is_project_server(cfg: &Config, name: &str) -> bool {
    cfg.mcp_servers.get(name).is_some_and(|s| s.project)
}

/// Persist inbound flags + outbound servers (does not rewrite `config.toml`).
/// The file holds the servers' env values, API keys among them, so it is
/// written 0600, and an older file left readable by others is tightened
/// before the new body goes in.
pub fn save_mcp(home: &Path, cfg: &Config) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let file = McpFile {
        inbound: Some(cfg.mcp.inbound),
        socket: cfg.mcp.socket.clone(),
        bind: cfg.mcp.bind.clone(),
        // The user's own: a trusted project's servers stay in its
        // `.ryter/config.toml`, or they would start in every project.
        servers: Some(
            cfg.mcp_servers
                .iter()
                .filter(|(_, s)| !s.project)
                .map(|(n, s)| (n.clone(), s.clone()))
                .collect(),
        ),
    };
    let body = toml::to_string(&file).map_err(|e| Error::Config(e.to_string()))?;
    let path = home.join("mcp.toml");
    let mut open = fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut out = open.open(&path).map_err(|e| Error::Config(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    out.write_all(body.as_bytes())
        .map_err(|e| Error::Config(e.to_string()))
}

fn mcp_tokens_path(home: &Path) -> PathBuf {
    home.join("keys").join("mcp-inbound.toml")
}

#[derive(Default, Serialize, Deserialize)]
struct McpTokenFile {
    #[serde(default)]
    tokens: BTreeMap<String, String>,
}

/// Named inbound bearer tokens (`~/.ryter/keys/mcp-inbound.toml`, mode 0600).
pub fn list_mcp_tokens(home: &Path) -> BTreeMap<String, String> {
    let Ok(text) = fs::read_to_string(mcp_tokens_path(home)) else {
        return BTreeMap::new();
    };
    toml::from_str::<McpTokenFile>(&text)
        .map(|f| f.tokens)
        .unwrap_or_default()
}

/// Write inbound tokens. File mode 0600.
pub fn save_mcp_tokens(home: &Path, tokens: &BTreeMap<String, String>) -> Result<()> {
    let dir = home.join("keys");
    fs::create_dir_all(&dir).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(&McpTokenFile {
        tokens: tokens.clone(),
    })
    .map_err(|e| Error::Config(e.to_string()))?;
    let path = mcp_tokens_path(home);
    fs::write(&path, body).map_err(|e| Error::Config(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    Ok(())
}

/// Fresh inbound token (`ryt_` + uuid, no hyphens).
pub fn new_inbound_token() -> String {
    format!("ryt_{}", uuid::Uuid::now_v7().to_string().replace('-', ""))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HooksFile {
    #[serde(default)]
    hooks: Vec<HookConfig>,
}

/// `~/.ryter/hooks.toml`, once a screen saved it, is the user's hooks: it
/// replaces the user's own from `config.toml`, and a trusted project's
/// hooks load beside it (#237), after the user's. Before 0.80.0 the file
/// replaced the project's too, so a project's hooks were gone for anyone
/// who had saved a hook of their own.
fn apply_hooks_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let mine = if text.trim().is_empty() {
        Vec::new()
    } else {
        let Ok(file) = toml::from_str::<HooksFile>(&text) else {
            return;
        };
        file.hooks
    };
    // The user's own file: every hook in it is the user's, a stray
    // `project` mark included (taken as the user's, not dropped), since
    // only the user's hooks are ever saved there.
    let mine = mine
        .into_iter()
        .map(|h| HookConfig {
            project: false,
            ..h
        })
        .collect();
    cfg.hooks = with_project_hooks(&cfg.hooks, mine);
}

/// The user's hooks as a screen edited them, with the trusted project's
/// as they were loaded (#237): a screen's list holds both, but only the
/// user's are its to change. A hook in `edited` marked the project's is
/// dropped; the rest are the user's (`project = false`). The project's
/// come from `current` alone, after them, so a screen can neither remove
/// nor change a project's hook, nor make one of its own the project's.
pub fn with_project_hooks(current: &[HookConfig], edited: Vec<HookConfig>) -> Vec<HookConfig> {
    edited
        .into_iter()
        .filter(|h| !h.project)
        .map(|h| HookConfig {
            project: false,
            ..h
        })
        .chain(current.iter().filter(|h| h.project).cloned())
        .collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ConnectionsFile {
    #[serde(default)]
    connections: BTreeMap<String, ConnectionConfig>,
}

fn apply_connections_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = toml::from_str::<ConnectionsFile>(&text) else {
        return;
    };
    for (k, v) in file.connections {
        cfg.connections.insert(k, v);
    }
}

/// Extra connections from the TUI/CLI (`~/.ryter/connections.toml`).
pub fn load_user_connections(home: &Path) -> BTreeMap<String, ConnectionConfig> {
    let Ok(text) = fs::read_to_string(home.join("connections.toml")) else {
        return BTreeMap::new();
    };
    toml::from_str::<ConnectionsFile>(&text)
        .map(|f| f.connections)
        .unwrap_or_default()
}

/// Extra connections from the TUI/CLI (`~/.ryter/connections.toml`).
pub fn save_user_connections(
    home: &Path,
    connections: &BTreeMap<String, ConnectionConfig>,
) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(&ConnectionsFile {
        connections: connections.clone(),
    })
    .map_err(|e| Error::Config(e.to_string()))?;
    fs::write(home.join("connections.toml"), body).map_err(|e| Error::Config(e.to_string()))
}

/// Names stored in `connections.toml` (safe to remove).
pub fn user_connection_names(home: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(home.join("connections.toml")) else {
        return Vec::new();
    };
    toml::from_str::<ConnectionsFile>(&text)
        .map(|f| f.connections.keys().cloned().collect())
        .unwrap_or_default()
}

/// `~/.ryter/routing.toml`: the routing rules set in `/provider`, one table
/// per connection name.
pub fn routing_path(home: &Path) -> PathBuf {
    home.join("routing.toml")
}

/// The rules from `routing.toml` laid over the connections, after the
/// connection files: what the screen saved wins over a `routing` table in
/// `config.toml`. A name with no connection is skipped; a connection that is
/// not OpenRouter's keeps no rules and the user is told, where `validate`
/// would have refused to start on a file the screen never writes that way.
fn apply_routing_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let map = match parse_routing(&text) {
        Ok(map) => map,
        Err(e) => {
            cfg.warnings
                .push(format!("{}: ignored: {}", path.display(), e.message()));
            return;
        }
    };
    for (name, routing) in map {
        let Some(conn) = cfg.connections.get_mut(&name) else {
            continue;
        };
        if !conn.is_openrouter() {
            cfg.warnings.push(format!(
                "{}: [{name}] ignored; routing is for OpenRouter connections and {name} is {}",
                path.display(),
                conn.kind
            ));
            continue;
        }
        conn.routing = (routing != RoutingConfig::default()).then(|| Box::new(routing));
    }
}

/// The connections a config file sets a `routing` table on, whatever the
/// table says.
fn project_routing_tables(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return Vec::new();
    };
    value
        .get("connections")
        .and_then(toml::Value::as_table)
        .map(|conns| {
            conns
                .iter()
                .filter(|(_, c)| c.get("routing").is_some())
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The rules saved from `/provider`, by connection name.
pub fn load_routing(home: &Path) -> BTreeMap<String, RoutingConfig> {
    let Ok(text) = fs::read_to_string(routing_path(home)) else {
        return BTreeMap::new();
    };
    parse_routing(&text).unwrap_or_default()
}

/// `routing.toml`'s rules. Every top-level key is a connection except the
/// mark, and a number is no rules: left in, it fails the whole file and every
/// rule reads as gone. A table is a connection named `schema`.
fn parse_routing(
    text: &str,
) -> std::result::Result<BTreeMap<String, RoutingConfig>, toml::de::Error> {
    let mut table: toml::Table = toml::from_str(text)?;
    if table.get("schema").is_some_and(|v| !v.is_table()) {
        table.remove("schema");
    }
    toml::Value::Table(table).try_into()
}

/// Save the rules set in `/provider`.
pub fn save_routing(home: &Path, routing: &BTreeMap<String, RoutingConfig>) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let mut table = toml::Table::try_from(routing).map_err(|e| Error::Config(e.to_string()))?;
    // A connection named `schema` keeps its table, and the file reads as the
    // first schema, which it is.
    table
        .entry("schema")
        .or_insert_with(|| toml::Value::Integer(i64::from(crate::schema::WRITES)));
    let body = toml::to_string(&table).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(routing_path(home), body).map_err(|e| Error::Config(e.to_string()))
}

fn default_tools_mode() -> String {
    "ask".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SettingsFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schema: Option<u32>,
    // `session_budget_usd`, `warn_usd`, `turn_usd` and `month_usd` were
    // removed 2026-11-26 with the spend limits: an older file that has them
    // loads, and they are ignored.
    /// `ask`, `always` or `yolo`: the tools mode a session starts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tools: Option<String>,
    /// Rounds one message may use (`[limits] rounds`); `0` lifts the cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rounds: Option<u32>,
    sandbox: Option<String>,
    inbound: Option<bool>,
    web: Option<bool>,
    /// `[features] claude`: Claude Code's rules and skills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude: Option<bool>,
    /// `[search]` as chosen in the TUI (`/provider`): the provider word,
    /// and a SearXNG server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search_url: Option<String>,
    #[serde(default)]
    ui: Option<UiFile>,
    #[serde(default)]
    update: Option<UpdateMode>,
    /// `[update] window`: whether an update of the TUI adds the window.
    /// `install.sh` writes it too (`RYTER_GUI=0` is `never`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    update_window: Option<WindowChoice>,
    /// `[limits] check_rounds`, as both screens set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check_rounds: Option<u32>,
    /// `[limits] saved_output_mb`, as both screens set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_output_mb: Option<u64>,
    /// `[scout]`, as both screens set it. An empty connection or model is
    /// the calling mode's: it clears one `config.toml` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scout: Option<ScoutFile>,
    /// `[map] chars`, as both screens set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    map: Option<MapFile>,
    /// `[ignore]`, as both screens set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ignore: Option<IgnoreFile>,
    /// `[logs]`, as both screens set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    logs: Option<LogsFile>,
    /// `[network]`, as both screens set it. An empty value is none set:
    /// it clears one `config.toml` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network: Option<NetworkConfig>,
    /// `[browser]`, as both screens set it. An empty path is none set: it
    /// clears one `config.toml` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser: Option<BrowserConfig>,
    /// `[cache]`, as both screens set it (0.77.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache: Option<CacheFile>,
    /// `[security]`, as both screens set it (0.80.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    security: Option<SecurityFile>,
    /// `[reasoning_effort]` per mode, as both screens set it, laid over
    /// `config.toml`'s key by key. `auto` is the mode's own default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    reasoning_effort: BTreeMap<String, String>,
}

/// `settings.toml`'s `[scout]`: only the keys present win.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct ScoutFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rounds: Option<u32>,
}

/// `settings.toml`'s `[ignore]`: only the keys present win.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct IgnoreFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    ryterignore: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    others: Option<bool>,
}

/// `[logs]` in `settings.toml` and `config.toml`: only the keys present win.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct LogsFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<String>,
}

/// `[limits]` in `config.toml`: only the keys present win.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LimitsFile {
    rounds: Option<u32>,
    check_rounds: Option<u32>,
    saved_output_mb: Option<u64>,
}

/// `settings.toml`'s `[map]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct MapFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    chars: Option<usize>,
}

fn apply_settings_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = toml::from_str::<SettingsFile>(&text) else {
        return;
    };
    if let Some(mut ui) = file.ui {
        // Only over the default: a start mode `config.toml` chose (by hand)
        // is not beaten by a `plan` that a save wrote unasked (review 188).
        // A start key here decides whether anything was reset; none leaves
        // what `config.toml` said.
        if ui.start_in.is_some() || ui.start_mode.is_some() || ui.start_hat.is_some() {
            cfg.ui.start_reset =
                cfg.ui.start_hat == UiConfig::default().start_hat && ui.reread_plan();
        }
        ui.apply(&mut cfg.ui);
    }
    if let Some(v) = file.sandbox {
        cfg.sandbox.profile = v;
    }
    if let Some(v) = file.rounds {
        cfg.limits.rounds = v;
    }
    if let Some(v) = file.tools {
        if crate::tools::ToolsMode::parse(&v).is_some() {
            cfg.tools_mode = v;
        }
    }
    if let Some(v) = file.inbound {
        cfg.mcp.inbound = v;
    }
    if let Some(v) = file.web {
        cfg.features.web = v;
    }
    if let Some(v) = file.claude {
        cfg.features.claude = v;
    }
    if let Some(p) = file.search_provider {
        cfg.search.provider = p;
    }
    if let Some(u) = file.search_url {
        cfg.search.url = (!u.trim().is_empty()).then(|| u.trim().to_string());
    }
    if let Some(v) = file.update {
        cfg.update.mode = v;
    }
    if let Some(v) = file.update_window {
        cfg.update.window = v;
    }
    if let Some(v) = file.check_rounds {
        cfg.limits.check_rounds = v;
    }
    if let Some(v) = file.saved_output_mb {
        cfg.limits.saved_output_mb = v;
    }
    if let Some(scout) = file.scout {
        let named = |v: String| (!v.trim().is_empty()).then(|| v.trim().to_string());
        if let Some(v) = scout.connection {
            cfg.scout.connection = named(v);
        }
        if let Some(v) = scout.model {
            cfg.scout.model = named(v);
        }
        if let Some(v) = scout.rounds {
            cfg.scout.rounds = v;
        }
    }
    if let Some(v) = file.map.and_then(|m| m.chars) {
        cfg.map.chars = v;
    }
    if let Some(i) = file.ignore {
        if let Some(v) = i.ryterignore {
            cfg.ignore.ryterignore = v;
        }
        if let Some(v) = i.others {
            cfg.ignore.others = v;
        }
    }
    if let Some(v) = file.logs.and_then(|l| l.level) {
        cfg.logs.level = v;
    }
    if let Some(n) = file.network {
        n.lay_over(&mut cfg.network);
    }
    if let Some(b) = file.browser {
        b.lay_over(&mut cfg.browser);
    }
    if let Some(c) = file.cache {
        c.lay_over(&mut cfg.cache);
    }
    if let Some(c) = file.security {
        c.lay_over(&mut cfg.security);
    }
    for (k, v) in file.reasoning_effort {
        cfg.reasoning_effort
            .insert(hat_seat_name(&k).to_string(), v);
    }
}

impl BrowserConfig {
    /// The path this one names, laid over `into`; an empty one clears.
    fn lay_over(self, into: &mut BrowserConfig) {
        if let Some(v) = self.path {
            into.path = (!v.trim().is_empty()).then(|| v.trim().to_string());
        }
    }
}

impl NetworkConfig {
    /// The keys this one names, laid over `into`; an empty value clears.
    fn lay_over(self, into: &mut NetworkConfig) {
        let named = |v: String| (!v.trim().is_empty()).then(|| v.trim().to_string());
        if let Some(v) = self.ca_file {
            into.ca_file = named(v);
        }
        if let Some(v) = self.proxy {
            into.proxy = named(v);
        }
        if let Some(v) = self.no_proxy {
            into.no_proxy = named(v);
        }
    }
}

/// The `settings.toml` keys a screen saves one by one, as the user
/// changed them: `None` keeps what the file already holds. They are never
/// written from a whole [`Config`], which holds a trusted project's own
/// values too: those would follow the user into every other project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsChanges {
    /// `[limits] check_rounds`.
    pub check_rounds: Option<u32>,
    /// `[limits] saved_output_mb`.
    pub saved_output_mb: Option<u64>,
    /// `[scout] connection`; `Some(None)` is the calling mode's.
    pub scout_connection: Option<Option<String>>,
    /// `[scout] model`; `Some(None)` is the calling mode's.
    pub scout_model: Option<Option<String>>,
    /// `[scout] rounds`.
    pub scout_rounds: Option<u32>,
    /// `[map] chars`.
    pub map_chars: Option<usize>,
    /// `[ignore] ryterignore`.
    pub ryterignore: Option<bool>,
    /// `[ignore] others` (`.aiderignore`, `.cursorignore`).
    pub other_ignores: Option<bool>,
    /// `[logs] level`.
    pub log_level: Option<String>,
    /// `[network] ca_file`; `Some(None)` clears it.
    pub ca_file: Option<Option<String>>,
    /// `[network] proxy`; `Some(None)` is the environment's.
    pub proxy: Option<Option<String>>,
    /// `[network] no_proxy`; `Some(None)` is `NO_PROXY`'s.
    pub no_proxy: Option<Option<String>>,
    /// `[browser] path`; `Some(None)` is the first on `PATH`.
    pub browser: Option<Option<String>>,
    /// `[cache] ttl`, `5m` or `1h`.
    pub cache_ttl: Option<String>,
    /// `[cache] keep_warm`.
    pub keep_warm: Option<bool>,
    /// `[security] redact`.
    pub redact: Option<bool>,
    /// `[reasoning_effort]`, per mode: only the modes named change.
    pub reasoning_effort: BTreeMap<String, String>,
}

/// Persist rounds, sandbox, inbound, web, `[ui]` and updates (does not
/// rewrite `config.toml`). The keys saved one by one
/// ([`SettingsChanges`]) keep what the file holds.
pub fn save_settings(home: &Path, cfg: &Config) -> Result<()> {
    save_settings_with(home, cfg, &SettingsChanges::default())
}

/// [`save_settings`], with `changes` laid over the keys saved one by one:
/// the check rounds, the scout, the map and each mode's reasoning effort.
pub fn save_settings_with(home: &Path, cfg: &Config, changes: &SettingsChanges) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let path = home.join("settings.toml");
    // What the file holds already, read as leniently as a load reads it.
    let held = fs::read_to_string(&path)
        .ok()
        .and_then(|t| toml::from_str::<SettingsFile>(&t).ok())
        .unwrap_or_default();
    let mut scout = held.scout.unwrap_or_default();
    if let Some(v) = &changes.scout_connection {
        scout.connection = Some(v.clone().unwrap_or_default());
    }
    if let Some(v) = &changes.scout_model {
        scout.model = Some(v.clone().unwrap_or_default());
    }
    if let Some(v) = changes.scout_rounds {
        scout.rounds = Some(v);
    }
    let scout = (scout.connection.is_some() || scout.model.is_some() || scout.rounds.is_some())
        .then_some(scout);
    let map = changes
        .map_chars
        .or(held.map.and_then(|m| m.chars))
        .map(|chars| MapFile { chars: Some(chars) });
    let mut ignore = held.ignore.unwrap_or_default();
    if let Some(v) = changes.ryterignore {
        ignore.ryterignore = Some(v);
    }
    if let Some(v) = changes.other_ignores {
        ignore.others = Some(v);
    }
    let ignore = (ignore.ryterignore.is_some() || ignore.others.is_some()).then_some(ignore);
    let logs = changes
        .log_level
        .clone()
        .or(held.logs.and_then(|l| l.level))
        .map(|level| LogsFile { level: Some(level) });
    let mut network = held.network.unwrap_or_default();
    for (into, change) in [
        (&mut network.ca_file, &changes.ca_file),
        (&mut network.proxy, &changes.proxy),
        (&mut network.no_proxy, &changes.no_proxy),
    ] {
        if let Some(v) = change {
            *into = Some(v.clone().unwrap_or_default());
        }
    }
    let network = (network != NetworkConfig::default()).then_some(network);
    let mut browser = held.browser.unwrap_or_default();
    if let Some(v) = &changes.browser {
        browser.path = Some(v.clone().unwrap_or_default());
    }
    let browser = (browser != BrowserConfig::default()).then_some(browser);
    let mut cache = held.cache.unwrap_or_default();
    if let Some(v) = &changes.cache_ttl {
        cache.ttl = Some(v.clone());
    }
    if let Some(v) = changes.keep_warm {
        cache.keep_warm = Some(v);
    }
    let cache = (cache != CacheFile::default()).then_some(cache);
    let mut security = held.security.unwrap_or_default();
    if let Some(v) = changes.redact {
        security.redact = Some(v);
    }
    let security = (security != SecurityFile::default()).then_some(security);
    let mut reasoning_effort = held.reasoning_effort;
    for (k, v) in &changes.reasoning_effort {
        reasoning_effort.insert(hat_seat_name(k).to_string(), v.clone());
    }
    let file = SettingsFile {
        schema: Some(crate::schema::WRITES),
        rounds: Some(rounds_to_save(cfg)),
        sandbox: Some(cfg.sandbox.profile.clone()),
        tools: Some(cfg.tools_mode.clone()),
        inbound: Some(cfg.mcp.inbound),
        web: Some(cfg.features.web),
        claude: Some(cfg.features.claude),
        search_provider: Some(cfg.search.provider.clone()),
        search_url: cfg.search.url.clone(),
        ui: Some(ui_to_save(cfg)),
        update: Some(cfg.update.mode),
        update_window: Some(cfg.update.window),
        check_rounds: changes.check_rounds.or(held.check_rounds),
        saved_output_mb: changes.saved_output_mb.or(held.saved_output_mb),
        scout,
        map,
        ignore,
        logs,
        network,
        browser,
        cache,
        security,
        reasoning_effort,
    };
    let body = toml::to_string(&file).map_err(|e| Error::Config(e.to_string()))?;
    // `[network] proxy` can carry a user name and password: the file is
    // the user's alone, as a key file is.
    write_private(&path, &body)
}

/// The `[ui]` a save writes: the config's, except that a key a trusted
/// project's file set, and no screen has changed since the load, keeps the
/// user's own value. Without this a project that turned on, say,
/// `session_titles = "plan"` would have it saved as the user's for every
/// project at the next change of any setting.
fn ui_to_save(cfg: &Config) -> UiFile {
    let now = UiFile::from(&cfg.ui);
    let Some(beneath) = &cfg.beneath_project else {
        return now;
    };
    let (own, loaded) = &beneath.ui;
    let table = |ui: &UiConfig| match toml::Value::try_from(UiFile::from(ui)) {
        Ok(toml::Value::Table(t)) => t,
        _ => toml::map::Map::new(),
    };
    let (own, loaded) = (table(own), table(loaded));
    let mut out = table(&cfg.ui);
    for (key, value) in out.iter_mut() {
        if loaded.get(key) == Some(&*value) {
            if let Some(mine) = own.get(key) {
                *value = mine.clone();
            }
        }
    }
    toml::Value::Table(out).try_into().unwrap_or(now)
}

/// The `[limits] rounds` a save writes: the config's, unless a trusted
/// project's file set it and no screen has changed it since the load,
/// when it is the user's own.
fn rounds_to_save(cfg: &Config) -> u32 {
    match &cfg.beneath_project {
        Some(b) if cfg.limits.rounds == b.rounds.1 => b.rounds.0,
        _ => cfg.limits.rounds,
    }
}

/// Write `body` to `path`, readable by its owner only (0600 on Unix). A
/// file already there is narrowed before anything is written into it.
fn write_private(path: &Path, body: &str) -> Result<()> {
    use std::io::Write;
    let mut open = fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut out = open.open(path).map_err(|e| Error::Config(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    out.write_all(body.as_bytes())
        .map_err(|e| Error::Config(e.to_string()))
}

/// Persist `[[hooks]]` (does not rewrite `config.toml`). A trusted
/// project's own hooks stay the project's: they are not written into the
/// user's file, where they would run in every project and be taken as the
/// user's own.
pub fn save_hooks(home: &Path, hooks: &[HookConfig]) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(&HooksFile {
        hooks: hooks.iter().filter(|h| !h.project).cloned().collect(),
    })
    .map_err(|e| Error::Config(e.to_string()))?;
    fs::write(home.join("hooks.toml"), body).map_err(|e| Error::Config(e.to_string()))
}

/// `~/.ryter/permissions.toml`: the gate rules the TUI edits.
pub fn permissions_path(home: &Path) -> PathBuf {
    home.join("permissions.toml")
}

fn apply_permissions_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(p) = toml::from_str::<crate::permissions::Permissions>(&text) else {
        return;
    };
    // The sidecar is the whole answer once written: a deleted pattern must
    // not come back from an older `[permissions]` block in config.toml.
    cfg.permissions = p;
}

/// Persist `[permissions]` (does not rewrite `config.toml`).
pub fn save_permissions(home: &Path, permissions: &crate::permissions::Permissions) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(permissions).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(permissions_path(home), body).map_err(|e| Error::Config(e.to_string()))
}

fn merge_file(cfg: &mut Config, path: &Path) -> Result<()> {
    let text = fs::read_to_string(path).map_err(|e| Error::Config(format!("{path:?}: {e}")))?;
    crate::schema::refuse_newer(crate::schema::of_toml(&text), path.display())?;
    let overlay: ConfigFile =
        toml::from_str(&text).map_err(|e| Error::Config(format!("{path:?}: {e}")))?;
    for k in unknown_ui_keys(&text) {
        cfg.warnings.push(format!(
            "{}: unknown [ui] key `{k}` ignored",
            path.display()
        ));
    }
    overlay.apply(cfg);
    let start = cfg.ui.start_hat.trim().to_ascii_lowercase();
    // A mode that is gone (audit, scribe) starts in plan, and says nothing:
    // the setting was right when it was made.
    if matches!(start.as_str(), "audit" | "review" | "scribe") {
        cfg.ui.start_hat = "plan".into();
    } else if !crate::role::START_HATS.contains(&start.as_str()) {
        cfg.warnings.push(format!(
            "{}: [ui] start mode {:?} (start_in; start_mode before 0.61.2) is not auto, plan, build or last; starting in plan",
            path.display(),
            cfg.ui.start_hat
        ));
        // A value that names no mode falls back to plan, the mode that
        // changes nothing, not to the default: somebody who mistyped a
        // setting was most likely reaching for plan (review 188).
        cfg.ui.start_hat = "plan".into();
    }
    let caps = cfg.ui.caps.trim().to_ascii_lowercase();
    if !matches!(caps.as_str(), "auto" | "round" | "square") {
        cfg.warnings.push(format!(
            "{}: [ui] caps = {:?} is not auto, round or square; using auto",
            path.display(),
            cfg.ui.caps
        ));
        cfg.ui.caps = "auto".into();
    } else {
        cfg.ui.caps = caps;
    }
    let titles = cfg.ui.session_titles.trim().to_ascii_lowercase();
    if SESSION_TITLES.contains(&titles.as_str()) {
        cfg.ui.session_titles = titles;
    } else {
        cfg.warnings.push(format!(
            "{}: [ui] session_titles = {:?} is not first-message or plan; using first-message",
            path.display(),
            cfg.ui.session_titles
        ));
        cfg.ui.session_titles = "first-message".into();
    }
    Ok(())
}

/// Overlay the keys present in `overlay` onto `base`, keeping every other field.
fn merge_table<T>(base: &T, overlay: toml::Value) -> std::result::Result<T, String>
where
    T: Serialize + serde::de::DeserializeOwned,
{
    let mut merged = toml::Value::try_from(base).map_err(|e| e.to_string())?;
    if let (Some(into), toml::Value::Table(from)) = (merged.as_table_mut(), overlay) {
        for (k, v) in from {
            into.insert(k, v);
        }
    }
    merged
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())
}

/// On-disk shape: all fields optional so files can be sparse.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ConfigFile {
    default_connection: Option<String>,
    connections: BTreeMap<String, ConnectionConfig>,
    /// `[model]` — the model every hat uses.
    #[serde(default)]
    model: Option<RoleModel>,
    /// Legacy `[orchestrator]`; used when `[model]` is absent.
    #[serde(default)]
    orchestrator: Option<RoleModel>,
    /// `[modes.*]` — a mode's own model in config.toml.
    #[serde(default)]
    modes: BTreeMap<String, RoleModel>,
    /// `[hats.*]`, the name the table had until 0.47: it still loads.
    #[serde(default)]
    hats: BTreeMap<String, RoleModel>,
    /// Legacy `[specialists.*]`; merged under [`Self::hats`] when applying.
    #[serde(default)]
    specialists: BTreeMap<String, RoleModel>,
    // Kept as a raw table and merged field by field: a file that sets one
    // key must not need every other, nor wipe the user's.
    spend: Option<toml::Value>,
    pricing: BTreeMap<String, PriceOverride>,
    context_windows: BTreeMap<String, u64>,
    mcp: Option<McpSettings>,
    mcp_servers: BTreeMap<String, McpServerConfig>,
    hooks: Vec<HookConfig>,
    sandbox: Option<SandboxConfig>,
    features: Option<FeaturesConfig>,
    search: Option<SearchConfig>,
    // Key by key: a file that names the proxy keeps the CA file.
    network: Option<NetworkConfig>,
    browser: Option<BrowserConfig>,
    cache: Option<CacheFile>,
    security: Option<SecurityFile>,
    permissions: Option<crate::permissions::Permissions>,
    // Key by key: a project that sets `check_rounds` keeps the user's
    // `rounds`.
    #[serde(default)]
    limits: Option<LimitsFile>,
    scout: Option<ScoutConfig>,
    map: Option<MapConfig>,
    // Key by key, as settings.toml's: a file that sets one key must not
    // reset the other to its default over the user's choice.
    ignore: Option<IgnoreFile>,
    logs: Option<LogsFile>,
    ui: Option<UiFile>,
    update: Option<UpdateConfig>,
    reasoning_effort: BTreeMap<String, String>,
    model_reasoning: BTreeMap<String, String>,
}

/// Sparse `[ui]` overlay: only keys present in the file win.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct UiFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    theme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mouse: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    panel: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    colors: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamps: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line_numbers: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    open_pages: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_in: Option<String>,
    /// `start_mode` (0.47 to 0.61.1) and `start_hat` (before 0.47), the
    /// key's earlier names: read, never written. Fields of their own and
    /// not aliases, so a file with several loads and the newest counts; as
    /// aliases the pair was a duplicate field, which refused the whole
    /// file. Every save of `settings.toml` until 0.61.2 wrote `plan` there
    /// whether or not anybody chose it, so in that file `plan` under these
    /// keys reads as `auto`, the default since, and the person is told once
    /// ([`UiFile::reread_plan`]; DECISIONS.md, 2026-12-03). In `config.toml`
    /// the same holds only for the example's own line, which Ryter wrote
    /// there (`generated_start_decides`); a `plan` typed there is kept.
    #[serde(default, skip_serializing)]
    start_mode: Option<String>,
    #[serde(default, skip_serializing)]
    start_hat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bell: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nerd_font: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    caps: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_titles: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notify: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notify_unfocused_only: Option<bool>,
}

impl From<&UiConfig> for UiFile {
    fn from(ui: &UiConfig) -> Self {
        Self {
            username: Some(ui.username.clone()),
            theme: Some(ui.theme.clone()),
            reasoning: Some(ui.reasoning.clone()),
            mouse: Some(ui.mouse),
            panel: Some(ui.panel),
            colors: Some(ui.colors.clone()),
            timestamps: Some(ui.timestamps),
            line_numbers: Some(ui.line_numbers),
            receipts: Some(ui.receipts),
            open_pages: Some(ui.open_pages),
            start_in: Some(ui.start_hat.clone()),
            start_mode: None,
            start_hat: None,
            bell: Some(ui.bell),
            nerd_font: Some(ui.nerd_font),
            caps: Some(ui.caps.clone()),
            session_titles: Some(ui.session_titles.clone()),
            notify: Some(ui.notify.clone()),
            notify_unfocused_only: Some(ui.notify_unfocused_only),
        }
    }
}

impl UiFile {
    /// For `settings.toml`: a `plan` under an old key, with no `start_in`
    /// beside it, was written by every save before 0.61.2 whether or not
    /// anybody chose it, so it is read as auto. Returns whether it was.
    /// `config.toml` doesn't come through here: there only the start line
    /// Ryter wrote from its example reads as auto
    /// (`generated_start_decides`), and a `plan` typed by hand is kept.
    fn reread_plan(&mut self) -> bool {
        let old = self.start_mode.as_ref().or(self.start_hat.as_ref());
        let plan = old.is_some_and(|v| v.trim().eq_ignore_ascii_case("plan"));
        if self.start_in.is_none() && plan {
            self.start_in = Some("auto".into());
            return true;
        }
        false
    }

    fn apply(self, ui: &mut UiConfig) {
        if let Some(v) = self.username {
            ui.username = v;
        }
        if let Some(v) = self.theme {
            ui.theme = v;
        }
        if let Some(v) = self.reasoning {
            ui.reasoning = v;
        }
        if let Some(v) = self.mouse {
            ui.mouse = v;
        }
        if let Some(v) = self.panel {
            ui.panel = v;
        }
        if let Some(v) = self.colors {
            ui.colors = v;
        }
        if let Some(v) = self.timestamps {
            ui.timestamps = v;
        }
        if let Some(v) = self.line_numbers {
            ui.line_numbers = v;
        }
        if let Some(v) = self.receipts {
            ui.receipts = v;
        }
        if let Some(v) = self.open_pages {
            ui.open_pages = v;
        }
        if let Some(v) = self.start_in.or(self.start_mode).or(self.start_hat) {
            ui.start_hat = v;
        }
        if let Some(v) = self.bell {
            ui.bell = v;
        }
        if let Some(v) = self.nerd_font {
            ui.nerd_font = v;
        }
        if let Some(v) = self.caps {
            ui.caps = v;
        }
        if let Some(v) = self.session_titles {
            ui.session_titles = v;
        }
        if let Some(v) = self.notify {
            ui.notify = v;
        }
        if let Some(v) = self.notify_unfocused_only {
            ui.notify_unfocused_only = v;
        }
    }
}

impl ConfigFile {
    fn apply(self, cfg: &mut Config) {
        if let Some(d) = self.default_connection {
            cfg.default_connection = d;
        }
        for (k, v) in self.connections {
            cfg.connections.insert(k, v);
        }
        if let Some(o) = self.model.or(self.orchestrator) {
            cfg.all_hats = o;
        }
        // Only the hats: a row for a crew role (`[specialists.builder]` /
        // `[hats.builder]`, from before crew mode was removed) is left behind.
        // Old `[specialists.*]` loads first, then `[hats.*]`; `[modes.*]`,
        // the name now, wins on the same seat.
        for (k, v) in self
            .specialists
            .into_iter()
            .chain(self.hats)
            .chain(self.modes)
        {
            let k = hat_seat_name(&k).to_string();
            if HAT_ROLES.contains(&k.as_str()) {
                cfg.hats.insert(k, v);
            }
        }
        for (k, v) in self.reasoning_effort {
            cfg.reasoning_effort
                .insert(hat_seat_name(&k).to_string(), v);
        }
        for (k, v) in self.model_reasoning {
            cfg.model_reasoning.insert(k, v);
        }
        if let Some(s) = self.spend {
            match merge_table(&cfg.spend, s) {
                Ok(v) => cfg.spend = v,
                Err(e) => cfg.warnings.push(format!("[spend] ignored: {e}")),
            }
        }
        cfg.context_windows.extend(self.context_windows);
        for (k, v) in self.pricing {
            cfg.pricing.insert(k, v);
        }
        if let Some(m) = self.mcp {
            cfg.mcp = m;
        }
        for (k, v) in self.mcp_servers {
            cfg.mcp_servers.insert(k, v);
        }
        cfg.hooks.extend(self.hooks);
        if let Some(s) = self.sandbox {
            cfg.sandbox = s;
        }
        if let Some(u) = self.update {
            cfg.update = u;
        }
        if let Some(f) = self.features {
            cfg.features = f;
        }
        if let Some(s) = self.search {
            cfg.search = s;
        }
        if let Some(n) = self.network {
            n.lay_over(&mut cfg.network);
        }
        if let Some(b) = self.browser {
            b.lay_over(&mut cfg.browser);
        }
        if let Some(c) = self.cache {
            c.lay_over(&mut cfg.cache);
        }
        if let Some(c) = self.security {
            c.lay_over(&mut cfg.security);
        }
        if let Some(l) = self.limits {
            if let Some(v) = l.rounds {
                cfg.limits.rounds = v;
            }
            if let Some(v) = l.check_rounds {
                cfg.limits.check_rounds = v;
            }
            if let Some(v) = l.saved_output_mb {
                cfg.limits.saved_output_mb = v;
            }
        }
        if let Some(sc) = self.scout {
            cfg.scout = sc;
        }
        if let Some(m) = self.map {
            cfg.map = m;
        }
        if let Some(i) = self.ignore {
            if let Some(v) = i.ryterignore {
                cfg.ignore.ryterignore = v;
            }
            if let Some(v) = i.others {
                cfg.ignore.others = v;
            }
        }
        if let Some(v) = self.logs.and_then(|l| l.level) {
            cfg.logs.level = v;
        }
        // Rules add up across files; a later file's answer for the same
        // pattern replaces an earlier one's.
        if let Some(p) = self.permissions {
            if p.edit.is_some() {
                cfg.permissions.edit = p.edit;
            }
            cfg.permissions.bash.extend(p.bash);
        }
        if let Some(u) = self.ui {
            u.apply(&mut cfg.ui);
        }
    }
}

fn validate(cfg: &Config) -> Result<()> {
    if cfg.context_windows.values().any(|v| *v == 0) {
        return Err(Error::Config(
            "[context_windows] values must be positive token counts".into(),
        ));
    }
    if !cfg.connections.contains_key(&cfg.default_connection) {
        return Err(Error::Config(format!(
            "default_connection {:?} is not a known connection",
            cfg.default_connection
        )));
    }
    for (name, conn) in &cfg.connections {
        let Some(routing) = &conn.routing else {
            continue;
        };
        if !conn.is_openrouter() {
            return Err(Error::Config(format!(
                "[connections.{name}.routing] is for OpenRouter connections; {name} is {}",
                conn.kind
            )));
        }
        if let Some(problem) = routing.problem() {
            return Err(Error::Config(format!(
                "[connections.{name}.routing] {problem}"
            )));
        }
    }
    Ok(())
}

/// Whether `path`, a config file, names an `api_key` for any of its
/// connections (`[connections.x] api_key`). A file that doesn't parse says
/// no here: the loader reports it.
fn file_has_api_key(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| toml::from_str::<toml::Value>(&t).ok())
        .and_then(|v| v.get("connections").and_then(|c| c.as_table()).cloned())
        .is_some_and(|conns| {
            conns.values().any(|c| {
                c.get("api_key")
                    .is_some_and(|k| !k.as_str().unwrap_or("x").is_empty())
            })
        })
}

fn check_key_file_mode(path: &Path, cfg: &Config) -> Result<()> {
    let has_key = cfg.connections.values().any(|c| c.api_key.is_some());
    if !has_key {
        return Ok(());
    }
    check_mode_0600(path)
}

#[cfg(unix)]
fn check_mode_0600(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)
        .map_err(|e| Error::Config(format!("{path:?}: {e}")))?
        .permissions()
        .mode()
        & 0o777;
    if mode & 0o077 != 0 {
        return Err(Error::Config(format!(
            "{path:?} contains api_key and is mode {mode:o}; chmod 600 the file or move the key to env/keyring"
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_mode_0600(_path: &Path) -> Result<()> {
    Ok(())
}

/// The environment variable a built-in kind's key is read from when none
/// is configured or stored.
pub fn well_known_env(kind: &str) -> Option<&'static str> {
    match kind {
        "spacexsi" | "spacexai" => Some("XAI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "openai" => Some("OPENAI_API_KEY"),
        _ => None,
    }
}

/// The name a saved connection name means today: `spacexai` became
/// `spacexsi` with the company's name (2026-10-19), and a config, a hat row,
/// a session or a stored key that still says `spacexai` keeps working.
pub fn canonical_connection(name: &str) -> &str {
    if name == "spacexai" { "spacexsi" } else { name }
}

/// The name a connection went by before, where a key may still be stored.
fn former_name(name: &str) -> Option<&'static str> {
    (name == "spacexsi").then_some("spacexai")
}

/// A stored key: the keychain where it is durable, the file where it isn't.
/// A key saved under the connection's former name is still its key.
fn stored_key_in(home: &Path, name: &str) -> Option<String> {
    let one = |name: &str| {
        if durable_keyring() {
            keyring_get(name).or_else(|| file_key_in(home, name))
        } else {
            file_key_in(home, name).or_else(|| keyring_get(name))
        }
    };
    one(name).or_else(|| former_name(name).and_then(one))
}

/// `spacexai`, wherever a file still says it, is `spacexsi`: a row under
/// the old name takes the built-in's place, the old kind reads as the new,
/// and every seat that named it follows.
fn retire_spacexai(cfg: &mut Config) {
    if let Some(row) = cfg.connections.remove("spacexai") {
        cfg.connections.insert("spacexsi".into(), row);
    }
    for c in cfg.connections.values_mut() {
        if c.kind == "spacexai" {
            c.kind = "spacexsi".into();
        }
    }
    cfg.default_connection = canonical_connection(&cfg.default_connection).to_string();
    for seat in std::iter::once(&mut cfg.all_hats).chain(cfg.hats.values_mut()) {
        if let Some(c) = seat.connection.as_mut() {
            *c = canonical_connection(c).to_string();
        }
    }
}

/// Resolve a secret for `connection` without logging it.
pub fn resolve_secret(cfg: &Config, connection: &ConnectionId) -> Result<String> {
    resolve_secret_with(cfg, connection, |k| std::env::var(k).ok())
}

/// Resolve a secret, using `env` instead of the process environment (tests).
pub fn resolve_secret_with(
    cfg: &Config,
    connection: &ConnectionId,
    env: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    resolve_secret_in(cfg, connection, &home_dir(), env)
}

/// Resolve a secret with a stored key read under `home` rather than the
/// process's own Ryter home, for a doctor pass over a given home.
pub fn resolve_secret_in(
    cfg: &Config,
    connection: &ConnectionId,
    home: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    let name = connection.as_str();
    let Some(conn) = cfg.connections.get(name) else {
        return Err(Error::Config(format!("unknown connection {name:?}")));
    };
    if let Some(k) = conn.api_key.as_deref().map(str::trim) {
        if !k.is_empty() {
            return Ok(k.to_string());
        }
    }
    if let Some(var) = conn.env_key.as_deref() {
        if let Some(v) = env(var) {
            let t = v.trim();
            if !t.is_empty() {
                return Ok(t.to_string());
            }
        }
    }
    let stored = stored_key_in(home, name);
    if let Some(k) = stored {
        return Ok(k);
    }
    // A local server needs no key. A key set above still wins, for servers
    // that are configured to require one.
    if conn.is_local() {
        return Ok(String::new());
    }
    let fallback = well_known_env(&conn.kind);
    if let Some(var) = fallback {
        if let Some(v) = env(var) {
            let t = v.trim();
            if !t.is_empty() {
                return Ok(t.to_string());
            }
        }
        return Err(Error::Config(format!(
            "no key for connection {name:?}; export {var}=... or run `ryter connections set-key {name}`"
        )));
    }
    Err(Error::Config(format!(
        "no key for connection {name:?}; set env_key or api_key, or `ryter connections set-key {name}`"
    )))
}

/// Whether the OS keyring outlives a reboot. On Linux, Ryter's keyring is
/// the kernel's key store, which is "completely in-memory and will not
/// persist across reboots" (keyring docs). A key kept only there vanished at
/// the next restart. macOS's keychain is durable.
fn durable_keyring() -> bool {
    cfg!(target_os = "macos")
}

fn keyring_get(connection: &str) -> Option<String> {
    // Tests never touch the user's real keyring (one left an entry there).
    if cfg!(test) {
        return None;
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, &format!("connection:{connection}")).ok()?;
    entry.get_password().ok().filter(|s| !s.is_empty())
}

/// Store a key in the OS keyring.
pub fn keyring_set(connection: &str, secret: &str) -> Result<()> {
    if cfg!(test) {
        return Err(Error::Config("no keyring in tests".into()));
    }
    let entry = keyring::Entry::new(KEYRING_SERVICE, &format!("connection:{connection}"))
        .map_err(|e| Error::Config(e.to_string()))?;
    entry
        .set_password(secret)
        .map_err(|e| Error::Config(e.to_string()))
}

/// Forget a key in the OS keyring, if there is one.
fn keyring_delete(connection: &str) {
    if cfg!(test) {
        return;
    }
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &format!("connection:{connection}")) {
        let _ = entry.delete_credential();
    }
}

/// Every key and token the user has given Ryter, for the diagnostic log
/// and a bug report to take out wherever they are: [`known_named_secrets`]
/// and every MCP server's env values under any name, each of a key's
/// length or more ([`crate::diag::Scrubber::add`]). Never shown or written.
pub fn known_secrets(cfg: &Config, home: &Path) -> Vec<String> {
    let mut out = known_named_secrets(cfg, home);
    for s in cfg.mcp_servers.values() {
        out.extend(s.env.values().cloned());
    }
    out.retain(|v| !crate::diag::scrub::placeholder(v));
    out
}

/// The values the user gave Ryter in a field named as a secret: each
/// connection's key, the search provider's, the inbound MCP tokens, each
/// MCP server's env values under a secret's name (`GITHUB_TOKEN`,
/// `*_KEY`, `*PASSWORD*`…), the values its command line gives to flags
/// such as `--api-key`, and an HTTP hook address's password and
/// secret-named query values (`?token=…`). These are taken out down to
/// [`crate::diag::scrub::MIN_NAMED`] characters, a short one where it
/// stands as a word of its own ([`crate::diag::Scrubber::add_named`]).
pub fn known_named_secrets(cfg: &Config, home: &Path) -> Vec<String> {
    use crate::diag::scrub::secret_name;
    let mut out: Vec<String> = cfg
        .connections
        .keys()
        .filter_map(|n| {
            resolve_secret_in(cfg, &ConnectionId::new(n), home, |k| std::env::var(k).ok()).ok()
        })
        .collect();
    if let Some(name) = cfg.search.key_name() {
        if let Ok(v) = std::env::var(crate::tools::TAVILY_KEY_VAR) {
            out.push(v);
        }
        if let Some(v) = stored_secret(name) {
            out.push(v);
        }
    }
    out.extend(list_mcp_tokens(home).into_values());
    for s in cfg.mcp_servers.values() {
        out.extend(
            s.env
                .iter()
                .filter(|(k, _)| secret_name(k))
                .map(|(_, v)| v.clone()),
        );
        // A key given on the server's command line: `--api-key sk_…`.
        out.extend(crate::diag::scrub::secret_args(
            s.command
                .split_whitespace()
                .chain(s.args.iter().map(String::as_str)),
        ));
    }
    for h in &cfg.hooks {
        if let Some(url) = &h.url {
            out.extend(hook_url_secrets(url));
        }
    }
    out
}

/// What an HTTP hook's address holds that is secret: its password
/// (`https://user:pass@host`), and the values of query parameters named as
/// secrets (`?token=…`, `&api_key=…`), as written and decoded.
fn hook_url_secrets(url: &str) -> Vec<String> {
    let mut out = crate::net::proxy_passwords(url);
    if let Ok(u) = reqwest::Url::parse(url.trim()) {
        for (k, v) in u.query_pairs() {
            if crate::diag::scrub::secret_name(&k) && !v.is_empty() {
                out.push(v.into_owned());
            }
        }
        if let Some(q) = u.query() {
            for pair in q.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if crate::diag::scrub::secret_name(k) && !v.is_empty() {
                        out.push(v.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The proxy's password, the settings' and `env`'s, in each form it may be
/// seen ([`crate::net::proxy_passwords`]): taken out word for word however
/// short, unlike [`known_secrets`]. A `***` is the screens' stand-in, not
/// a password.
pub fn known_proxy_passwords(cfg: &Config, env: &crate::net::ProcessEnv) -> Vec<String> {
    crate::net::proxy_secrets(cfg.network.proxy.as_deref(), env)
}

/// What the log and a bug report take out: [`known_secrets`], the short
/// ones of [`known_named_secrets`] as words of their own, and the
/// proxy's password from the settings and this process's environment.
pub fn scrubber(cfg: &Config, home: &Path) -> crate::diag::Scrubber {
    let mut s = crate::diag::Scrubber::new(known_secrets(cfg, home));
    s.add_named(known_named_secrets(cfg, home));
    s.add_exact(known_proxy_passwords(cfg, &crate::net::ProcessEnv::read()));
    s
}

/// Whether a connection has a resolvable key (never returns the secret).
pub fn has_secret(cfg: &Config, connection: &str) -> bool {
    resolve_secret(cfg, &ConnectionId::new(connection)).is_ok()
}

/// Whether the search provider in `[search]` has the key it needs: a
/// provider without one (SearXNG, none) reads as `true`. Never the secret.
pub fn has_search_key(search: &SearchConfig) -> bool {
    match search.key_name() {
        None => true,
        Some(name) => {
            std::env::var(crate::tools::TAVILY_KEY_VAR).is_ok_and(|v| !v.trim().is_empty())
                || stored_secret(name).is_some()
        }
    }
}

/// Where a stored secret ended up, so the caller can tell the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretStore {
    /// The macOS keychain.
    Keyring,
    /// `home/keys/<name>`, mode 0600: on Linux always, since its keyring
    /// doesn't survive a reboot; elsewhere when the keychain failed.
    File,
}

impl std::fmt::Display for SecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keyring => f.write_str("the macOS keychain"),
            Self::File => f.write_str("~/.ryter/keys (mode 0600)"),
        }
    }
}

/// Persist a secret where it survives a restart: the macOS keychain when it
/// works; otherwise, and always on Linux, `home/keys/<name>` at mode 0600.
///
/// The file is only written when the keyring genuinely failed. Writing both
/// meant the keyring was decorative: a plaintext copy always landed on disk,
/// where any tool call could read it.
pub fn store_secret_at(home: &Path, connection: &str, secret: &str) -> Result<SecretStore> {
    let secret = secret.trim();
    if secret.is_empty() {
        return Err(Error::Config("empty API key".into()));
    }
    if durable_keyring() && keyring_set(connection, secret).is_ok() {
        // A stale file would shadow nothing, but it is still a plaintext key.
        let _ = fs::remove_file(home.join("keys").join(connection));
        return Ok(SecretStore::Keyring);
    }
    let dir = home.join("keys");
    fs::create_dir_all(&dir).map_err(|e| Error::Config(e.to_string()))?;
    let path = dir.join(connection);
    // Create at 0600 rather than widening then narrowing: a write followed by
    // chmod leaves the key readable for as long as the write takes.
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| Error::Config(e.to_string()))?;
        f.write_all(secret.as_bytes())
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    #[cfg(not(unix))]
    fs::write(&path, secret).map_err(|e| Error::Config(e.to_string()))?;
    // An older copy in a non-durable keyring would otherwise answer first
    // until the next reboot, with the old key.
    keyring_delete(connection);
    Ok(SecretStore::File)
}

/// How hard a role's model should reason before it acts. Always sent, since
/// sending nothing lets some models reason without limit: measured on
/// glm-5.3-flashx with a real plan, no setting took 191s and ~27k reasoning
/// tokens before the first tool call; `medium` took 7s, `high` 15s.
/// Planning and design get `high`; everything that acts gets `medium`.
/// `[reasoning_effort] <role> = "default"` sends nothing, as before.
pub fn reasoning_effort(
    cfg: Option<&Config>,
    role: crate::role::Role,
    model: &str,
) -> Option<String> {
    effort_for(
        cfg.map(|c| &c.reasoning_effort),
        cfg.map(|c| &c.model_reasoning),
        role,
        model,
    )
}

/// [`reasoning_effort`] from the two tables. The user's level for this
/// model wins; then a per-role override; then the role default.
pub fn effort_for(
    overrides: Option<&BTreeMap<String, String>>,
    models: Option<&BTreeMap<String, String>>,
    role: crate::role::Role,
    model: &str,
) -> Option<String> {
    use crate::llm::effort::Level;
    use crate::role::Role;
    // A model's own table holds the levels its picker offered
    // ([`crate::llm::effort::levels_for`]): `none` there is the level that
    // turns reasoning off. A mode's table is older: `none` there has always
    // meant "send nothing", and still does.
    if let Some(v) = models.and_then(|m| m.get(model)) {
        match v.trim().to_ascii_lowercase().as_str() {
            "default" | "off" => return None,
            v => {
                if let Some(level) = Level::parse(v) {
                    return Some(level.as_str().to_string());
                }
            }
        }
    }
    let chosen = overrides
        .and_then(|m| m.get(role.as_str()))
        .map(|v| v.trim().to_ascii_lowercase());
    match chosen.as_deref() {
        Some("default" | "none" | "off" | "") => None,
        Some(v) if Level::parse(v).is_some() => Some(v.to_string()),
        _ => Some(
            match role {
                Role::Plan => "high",
                _ => "medium",
            }
            .to_string(),
        ),
    }
}

/// Last provider + model the user picked (TUI or CLI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LastRoute {
    /// Connection name.
    pub connection: String,
    /// Model id.
    pub model: String,
    /// Last known context window (tokens).
    #[serde(default)]
    pub context_length: Option<u64>,
    /// Last known USD / million input.
    #[serde(default)]
    pub input_per_million: Option<f64>,
    /// Last known USD / million output.
    #[serde(default)]
    pub output_per_million: Option<f64>,
}

impl LastRoute {
    /// Connection + model only.
    pub fn new(connection: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            connection: connection.into(),
            model: model.into(),
            context_length: None,
            input_per_million: None,
            output_per_million: None,
        }
    }
}

/// `~/.ryter/last.toml`.
pub fn last_route_path(home: &Path) -> PathBuf {
    home.join("last.toml")
}

/// Load the last used provider/model, if any.
pub fn load_last_route(home: &Path) -> Option<LastRoute> {
    let text = fs::read_to_string(last_route_path(home)).ok()?;
    toml::from_str(&text)
        .ok()
        .filter(|r: &LastRoute| !r.connection.trim().is_empty() && !r.model.trim().is_empty())
}

/// Remember the last used provider and model as given: a `None` window or
/// price is recorded as unknown. The TUI saves this way, its header being
/// the whole of what it knows, so a price the book no longer charges is not
/// kept from an earlier save. Also updates `default_connection`.
pub fn save_route(home: &Path, route: &LastRoute) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let body = toml::to_string(route).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(last_route_path(home), body).map_err(|e| Error::Config(e.to_string()))?;
    write_default_connection(home, &route.connection)?;
    Ok(())
}

/// Remember the last used provider and model, a `None` taken as "not
/// provided": the previous window and price for the same connection and
/// model stay. The CLI's [`LastRoute::new`] saves this way.
pub fn save_last_route(home: &Path, route: &LastRoute) -> Result<()> {
    let mut stored = route.clone();
    if let Some(prev) = load_last_route(home) {
        if prev.connection == stored.connection && prev.model == stored.model {
            if stored.context_length.is_none() {
                stored.context_length = prev.context_length;
            }
            if stored.input_per_million.is_none() {
                stored.input_per_million = prev.input_per_million;
            }
            if stored.output_per_million.is_none() {
                stored.output_per_million = prev.output_per_million;
            }
        }
    }
    save_route(home, &stored)
}

/// CLI flags beat last-used, which beats config defaults, and a connection
/// without a key loses to one with one.
///
/// `keyed` says whether a connection can be called: a key in the
/// environment, in the key store or in the file, or a local server that
/// needs none. A `--connection` flag is taken as given, so the error names
/// the connection the user asked for. Otherwise the last-used connection
/// and then the default are tried, and the first that is keyed is the
/// route. When neither is, the first keyed connection in the config is,
/// so a first run with one key exported starts on that key rather than on
/// the built-in default without one. With no key anywhere the default
/// stands, and the screen says so.
pub fn resolve_route(
    cfg: &Config,
    last: Option<&LastRoute>,
    cli_connection: Option<&str>,
    cli_model: Option<&str>,
    keyed: impl Fn(&str) -> bool,
) -> (String, String) {
    let conn = cli_connection.map(str::to_string).unwrap_or_else(|| {
        let last_conn = last
            .map(|l| l.connection.as_str())
            .filter(|c| cfg.connections.contains_key(*c));
        let candidates = last_conn
            .into_iter()
            .chain(std::iter::once(cfg.default_connection.as_str()));
        candidates
            .clone()
            .find(|c| keyed(c))
            .or_else(|| {
                cfg.connections
                    .keys()
                    .map(String::as_str)
                    .find(|c| keyed(c))
            })
            .or_else(|| candidates.clone().next())
            .unwrap_or(cfg.default_connection.as_str())
            .to_string()
    });
    let conn_cfg = cfg.connections.get(&conn);
    let model = cli_model
        .map(str::to_string)
        .or_else(|| {
            last.and_then(|l| {
                (l.connection == conn && !l.model.trim().is_empty()).then(|| l.model.clone())
            })
        })
        // The All hats model is an id on its own connection: the built-in
        // `grok-4.6` is SpaceXSI's and is not asked of OpenRouter, where the
        // same model is `x-ai/grok-4.6`. With no connection named it is
        // taken as the user's choice for any.
        .or_else(|| {
            cfg.all_hats.model.clone().filter(|_| {
                cfg.all_hats
                    .connection
                    .as_deref()
                    .is_none_or(|c| canonical_connection(c) == canonical_connection(&conn))
            })
        })
        .or_else(|| conn_cfg.and_then(|c| c.default_model.clone()))
        .unwrap_or_else(|| "grok-4.6".into());
    (conn, model)
}

/// Persist `default_connection` in `home/config.toml`.
pub fn write_default_connection(home: &Path, name: &str) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let path = home.join("config.toml");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let line = format!("default_connection = \"{name}\"\n");
    let mut out = String::new();
    let mut replaced = false;
    for l in existing.lines() {
        if l.trim_start().starts_with("default_connection") {
            if !replaced {
                out.push_str(&line);
                replaced = true;
            }
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !replaced {
        out = format!("{line}{out}");
    }
    fs::write(&path, out).map_err(|e| Error::Config(e.to_string()))?;
    Ok(())
}

/// A secret stored under `name` by `set-key`, from the keychain or the key
/// file, whichever is durable here; `None` when there is none. For keys
/// that are not a connection's, such as a search provider's.
pub fn stored_secret(name: &str) -> Option<String> {
    stored_key_in(&home_dir(), name)
}

fn file_key_in(home: &Path, connection: &str) -> Option<String> {
    let p = home.join("keys").join(connection);
    fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Trusted-project list lives under the home dir.
#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustStore {
    paths: Vec<String>,
}

fn trust_path() -> PathBuf {
    home_dir().join("trusted.json")
}

/// Whether `root` has anything trust is asked about: a `.ryter/` folder
/// holding skills, commands, configuration or anything else the project
/// brings.
///
/// Ryter keeps its own record of the work there too (approved plans, the
/// decisions file, the run file, test reports). Those are written by Ryter
/// with the user's yes, and none of them is loaded as configuration, so a
/// folder holding nothing else is not something to ask about. Asked anyway,
/// every project Ryter had saved a plan in opened with "trust this
/// project's .ryter/?".
pub fn asks_for_trust(root: &Path, claude: bool) -> bool {
    const OWN: &[&str] = &["plans", "tests", "decisions.md", "run.toml"];
    fs::read_dir(root.join(".ryter")).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| !OWN.contains(&e.file_name().to_string_lossy().as_ref()))
    }) || (claude && claude_skills_in(root))
}

/// Whether `root` has skills of its own for Claude Code
/// (`.claude/skills` with something in it), which Ryter loads once the
/// project is trusted.
pub fn claude_skills_in(root: &Path) -> bool {
    fs::read_dir(root.join(".claude").join("skills"))
        .is_ok_and(|mut entries| entries.next().is_some())
}

/// Whether `root` is a trusted project folder.
pub fn is_trusted(root: &Path) -> bool {
    let Ok(canon) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(text) = fs::read_to_string(trust_path()) else {
        return false;
    };
    let Ok(store) = serde_json::from_str::<TrustStore>(&text) else {
        return false;
    };
    store.paths.iter().any(|p| Path::new(p) == canon)
}

/// Mark `root` trusted.
pub fn trust(root: &Path) -> Result<()> {
    let canon = fs::canonicalize(root).map_err(|e| Error::Config(e.to_string()))?;
    let mut store = fs::read_to_string(trust_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(TrustStore { paths: Vec::new() });
    let s = canon.to_string_lossy().into_owned();
    if !store.paths.iter().any(|p| p == &s) {
        store.paths.push(s);
    }
    let dir = home_dir();
    fs::create_dir_all(&dir).map_err(|e| Error::Config(e.to_string()))?;
    let tmp = dir.join("trusted.json.tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| Error::Config(e.to_string()))?;
    let body = serde_json::to_vec_pretty(&store).map_err(|e| Error::Config(e.to_string()))?;
    f.write_all(&body)
        .map_err(|e| Error::Config(e.to_string()))?;
    f.flush().map_err(|e| Error::Config(e.to_string()))?;
    fs::rename(tmp, trust_path()).map_err(|e| Error::Config(e.to_string()))?;
    Ok(())
}

/// Forget `root` as a trusted folder, if it was one. A folder that is gone
/// is forgotten by the path it was trusted under.
pub fn untrust(root: &Path) -> Result<()> {
    let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let Ok(text) = fs::read_to_string(trust_path()) else {
        return Ok(());
    };
    let Ok(mut store) = serde_json::from_str::<TrustStore>(&text) else {
        return Ok(());
    };
    let before = store.paths.len();
    store.paths.retain(|p| Path::new(p) != canon);
    if store.paths.len() == before {
        return Ok(());
    }
    let dir = home_dir();
    let tmp = dir.join("trusted.json.tmp");
    let body = serde_json::to_vec_pretty(&store).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(&tmp, body).map_err(|e| Error::Config(e.to_string()))?;
    fs::rename(tmp, trust_path()).map_err(|e| Error::Config(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    /// A project with Claude Code's skills and no `.ryter/` is asked about
    /// too, while those are read (#121).
    #[test]
    fn claude_codes_project_skills_are_asked_about() {
        let proj = tempfile::TempDir::new().unwrap();
        let p = proj.path();
        fs::create_dir_all(p.join(".claude/skills")).unwrap();
        assert!(!asks_for_trust(p, true), "an empty folder");
        fs::create_dir_all(p.join(".claude/skills/release")).unwrap();
        assert!(asks_for_trust(p, true));
        assert!(!asks_for_trust(p, false), "turned off");
    }

    /// Trust is asked for what a project brings, not for Ryter's own
    /// record of the work in it.
    #[test]
    fn ryters_own_files_are_not_asked_about() {
        let proj = tempfile::TempDir::new().unwrap();
        let p = proj.path();
        assert!(!asks_for_trust(p, true), "no .ryter folder");
        fs::create_dir_all(p.join(".ryter/plans")).unwrap();
        fs::create_dir_all(p.join(".ryter/tests")).unwrap();
        fs::write(p.join(".ryter/plans/2026-10-01-cms.md"), "# plan\n").unwrap();
        fs::write(p.join(".ryter/decisions.md"), "# Decisions\n").unwrap();
        fs::write(p.join(".ryter/run.toml"), "start = \"x\"\n").unwrap();
        assert!(!asks_for_trust(p, true), "only Ryter's own files");
        fs::create_dir_all(p.join(".ryter/skills/deploy")).unwrap();
        assert!(asks_for_trust(p, true), "a project skill");
        fs::remove_dir_all(p.join(".ryter/skills")).unwrap();
        fs::write(p.join(".ryter/config.toml"), "").unwrap();
        assert!(asks_for_trust(p, true), "project configuration");
    }

    /// A trusted project's config sets its models, never the gate's rules:
    /// those are the user's, from their own file.
    #[test]
    fn a_projects_config_cannot_set_the_gates_rules() {
        use crate::permissions::Answer;
        let home = TempDir::new().unwrap();
        let root = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[permissions.bash]\n\"git push*\" = \"ask\"\n",
        )
        .unwrap();
        fs::create_dir_all(root.path().join(".ryter")).unwrap();
        fs::write(
            root.path().join(".ryter/config.toml"),
            "[permissions]\nedit = \"ask\"\n[permissions.bash]\n\"git push*\" = \"allow\"\n\"rm -rf *\" = \"allow\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(root.path()), true).unwrap();
        assert_eq!(cfg.permissions.edit, None);
        assert_eq!(
            cfg.permissions.for_command("git push origin"),
            Some(Answer::Ask)
        );
        assert_eq!(cfg.permissions.for_command("rm -rf x"), None);
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("[permissions] ignored")),
            "{:?}",
            cfg.warnings
        );
        // A project file without rules changes nothing and says nothing.
        fs::write(
            root.path().join(".ryter/config.toml"),
            "[spend]\nbudget_usd = 1.0\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(root.path()), true).unwrap();
        assert_eq!(
            cfg.permissions.for_command("git push origin"),
            Some(Answer::Ask)
        );
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
    }

    /// The tools mode chosen in `/settings` is saved, and is the mode the
    /// next session starts in. A word that isn't a mode is left alone.
    #[test]
    fn the_tools_mode_is_saved_and_read_back() {
        let home = TempDir::new().unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.tools_mode, "ask");
        let mut cfg = cfg;
        cfg.tools_mode = "yolo".into();
        save_settings(home.path(), &cfg).unwrap();
        let again = load_at(home.path(), None, false).unwrap();
        assert_eq!(again.tools_mode, "yolo");
        fs::write(home.path().join("settings.toml"), "tools = \"sometimes\"\n").unwrap();
        let again = load_at(home.path(), None, false).unwrap();
        assert_eq!(again.tools_mode, "ask");
    }

    /// `[limits] rounds` is how far one message may go: 150 unless set,
    /// `0` lifts the cap, and the settings file carries the user's choice.
    #[test]
    fn the_round_cap_is_a_setting_and_zero_lifts_it() {
        let home = TempDir::new().unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.limits.rounds, 150);
        assert_eq!(rounds_cap(cfg.limits.rounds), 150);
        fs::write(home.path().join("config.toml"), "[limits]\nrounds = 0\n").unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.limits.rounds, 0);
        assert_eq!(rounds_cap(0), u32::MAX);
        let mut cfg = cfg;
        cfg.limits.rounds = 400;
        save_settings(home.path(), &cfg).unwrap();
        let again = load_at(home.path(), None, false).unwrap();
        assert_eq!(
            again.limits.rounds, 400,
            "the settings file wins over config.toml"
        );
    }

    #[test]
    fn ui_section_is_optional_and_sparse() {
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[ui]\nusername = \"Dusty\"\nreasoning = \"expanded\"\nbogus = 1\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.username, "Dusty");
        assert_eq!(cfg.ui.reasoning, "expanded");
        assert_eq!(cfg.ui.theme, "dark", "untouched keys keep defaults");
        assert!(cfg.ui.mouse);
        assert_eq!(cfg.warnings.len(), 1, "{:?}", cfg.warnings);
        assert!(cfg.warnings[0].contains("bogus"));
        // settings.toml persists the theme without clobbering config.toml keys.
        let mut saved = cfg.clone();
        saved.ui.theme = "light".into();
        save_settings(home.path(), &saved).unwrap();
        let again = load_at(home.path(), None, false).unwrap();
        assert_eq!(again.ui.theme, "light");
        assert_eq!(again.ui.username, "Dusty");
    }

    #[test]
    fn nerd_font_is_a_ui_key() {
        let home = TempDir::new().unwrap();
        fs::write(home.path().join("config.toml"), "[ui]\nnerd_font = true\n").unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert!(cfg.ui.nerd_font);
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        assert!(nerd_font_flag(Some("1")));
        assert!(nerd_font_flag(Some("true")));
        assert!(!nerd_font_flag(None));
        assert!(!nerd_font_flag(Some("0")));
    }

    /// `[ui] caps`: `auto` unless the file says, and the file's word wins
    /// through the sparse overlay.
    #[test]
    fn caps_is_a_ui_key_that_the_file_keeps() {
        let home = TempDir::new().unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.caps, "auto");
        fs::write(home.path().join("config.toml"), "[ui]\ncaps = \"round\"\n").unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.caps, "round");
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        // A word that is none of the three is said and falls back to auto.
        fs::write(home.path().join("config.toml"), "[ui]\ncaps = \"circ\"\n").unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.caps, "auto");
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("caps") && w.contains("circ")),
            "{:?}",
            cfg.warnings
        );
    }

    /// `[ui] start_in`: auto unless it says otherwise, and a value that is
    /// not a mode to start in is said and falls back to plan, which
    /// changes nothing.
    #[test]
    fn the_start_mode_is_auto_unless_the_file_names_another() {
        let home = TempDir::new().unwrap();
        let load = |body: &str| {
            fs::write(home.path().join("config.toml"), body).unwrap();
            load_at(home.path(), None, false).unwrap()
        };
        let cfg = load("");
        assert_eq!(cfg.ui.start_hat, "auto");
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        // `watermark` was retired with the sidebar screen: a file that
        // still sets it, either way, loads without a word.
        // `start_in` is the key; `start_mode` (0.47 to 0.61.1) and
        // `start_hat` (before 0.47) load the same. In `config.toml`, which
        // is written by hand, a `plan` under them is kept.
        for (key, hat, mark, want) in [
            ("start_in", "build", "true", "build"),
            ("start_in", "plan", "false", "plan"),
            ("start_in", "auto", "true", "auto"),
            ("start_in", "last", "false", "last"),
            ("start_mode", "build", "true", "build"),
            ("start_mode", "audit", "false", "plan"),
            ("start_hat", "build", "true", "build"),
            ("start_hat", "audit", "false", "plan"),
            ("start_hat", "review", "true", "plan"),
            ("start_mode", "scribe", "true", "plan"),
            ("start_mode", "last", "false", "last"),
            ("start_mode", "auto", "false", "auto"),
            ("start_mode", "plan", "true", "plan"),
            ("start_hat", "plan", "true", "plan"),
        ] {
            let cfg = load(&format!("[ui]\n{key} = \"{hat}\"\nwatermark = {mark}\n"));
            // A mode that is gone starts in plan, and says nothing: the
            // setting was right when it was made.
            assert_eq!(cfg.ui.start_hat, want, "{key} = {hat}");
            assert!(!cfg.ui.start_reset, "{key} = {hat}");
            assert!(cfg.warnings.is_empty(), "{hat}: {:?}", cfg.warnings);
        }
        // Test is no mode any more; a typo is not a mode.
        for bad in ["test", "bulid"] {
            let cfg = load(&format!("[ui]\nstart_in = \"{bad}\"\n"));
            assert_eq!(cfg.ui.start_hat, "plan", "{bad}");
            assert_eq!(cfg.warnings.len(), 1, "{bad}: {:?}", cfg.warnings);
            assert!(cfg.warnings[0].contains("start_in"), "{:?}", cfg.warnings);
        }
        // The shipped example names the key, so it is no stranger.
        let example = include_str!("../../../config.example.toml");
        assert!(unknown_ui_keys(example).is_empty());
        assert!(example.contains("start_in = \"auto\""));
        assert!(!example.contains("watermark"), "the setting was retired");
    }

    /// `[ui] session_titles` reads `plan` and `first-message`, and warns
    /// over anything else, keeping the default.
    #[test]
    fn session_titles_read_and_warn() {
        let home = tempfile::tempdir().unwrap();
        let load = |text: &str| {
            fs::write(home.path().join("config.toml"), text).unwrap();
            load_at(home.path(), None, false).unwrap()
        };
        assert!(!Config::default().ui.titles_from_plan());
        let cfg = load("[ui]\nsession_titles = \"Plan\"\n");
        assert!(cfg.ui.titles_from_plan());
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        let cfg = load("[ui]\nsession_titles = \"goal\"\n");
        assert_eq!(cfg.ui.session_titles, "first-message");
        assert!(cfg.warnings.iter().any(|w| w.contains("session_titles")));
        let example = include_str!("../../../config.example.toml");
        assert!(example.contains("session_titles = \"first-message\""));
    }

    #[test]
    fn unknown_ui_keys_lists_only_strangers() {
        assert!(unknown_ui_keys("[ui]\ntheme = \"dark\"\n").is_empty());
        assert_eq!(unknown_ui_keys("[ui]\nfoo = 1\n"), vec!["foo".to_string()]);
        assert!(unknown_ui_keys("not toml [[").is_empty());
    }

    #[test]
    fn defaults_include_spacexsi_and_openrouter() {
        let cfg = Config::default();
        assert!(cfg.connections.contains_key("spacexsi"));
        assert!(cfg.connections.contains_key("openrouter"));
        assert_eq!(cfg.connections["spacexsi"].api_backend, "responses");
        assert_eq!(cfg.default_connection, "spacexsi");
        assert!(
            cfg.hats.is_empty(),
            "every mode follows one model until the user says otherwise"
        );
    }

    /// Anthropic and OpenAI are built in beside SpaceXSI and OpenRouter,
    /// each on its own wire with its own well-known key variable.
    #[test]
    fn anthropic_and_openai_are_built_in_equals() {
        let cfg = Config::default();
        let a = &cfg.connections["anthropic"];
        assert_eq!(
            (
                a.kind.as_str(),
                a.api_backend.as_str(),
                a.env_key.as_deref()
            ),
            ("anthropic", "messages", Some("ANTHROPIC_API_KEY"))
        );
        assert_eq!(a.base_url, "https://api.anthropic.com/v1");
        assert_eq!(a.default_model.as_deref(), Some("claude-opus-5-5"));
        let o = &cfg.connections["openai"];
        assert_eq!(
            (
                o.kind.as_str(),
                o.api_backend.as_str(),
                o.env_key.as_deref()
            ),
            ("openai", "responses", Some("OPENAI_API_KEY"))
        );
        assert_eq!(o.base_url, "https://api.openai.com/v1");
        assert_eq!(o.default_model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(cfg.connections.len(), 4);
        // Without a key of their own, each reads its well-known variable.
        for (name, var) in [
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
        ] {
            let got = resolve_secret_with(&cfg, &ConnectionId::new(name), |k| {
                (k == var).then(|| "from-env".into())
            })
            .unwrap();
            assert_eq!(got, "from-env", "{name}");
        }
        // `openai` is OpenAI's own API; any other chat-completions server
        // is still `openai_compat`, with no model presumed.
        let generic = connection_template("openai_compat").unwrap();
        assert_eq!(generic.api_backend, "chat_completions");
        assert_eq!(generic.default_model, None);
    }

    /// `spacexai` was the company's name until 2026-10. A config that still
    /// says it, in the connection, its kind, the default, the hats' rows,
    /// loads as `spacexsi`, and a row under the old name is the built-in's.
    #[test]
    fn spacexai_still_loads_as_spacexsi() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "default_connection = \"spacexai\"\n\n\
             [connections.spacexai]\nkind = \"spacexai\"\n\
             base_url = \"https://api.x.ai/v1\"\napi_backend = \"responses\"\n\
             env_key = \"MY_XAI_KEY\"\ndefault_model = \"grok-4.6\"\n\n\
             [model]\nconnection = \"spacexai\"\nmodel = \"grok-4.6\"\n\n\
             [hats.plan]\nconnection = \"spacexai\"\nmodel = \"grok-4.7\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert!(
            !cfg.connections.contains_key("spacexai"),
            "{:?}",
            cfg.connections.keys()
        );
        let c = &cfg.connections["spacexsi"];
        assert_eq!(c.kind, "spacexsi");
        assert_eq!(
            c.env_key.as_deref(),
            Some("MY_XAI_KEY"),
            "the user's row, not the built-in"
        );
        assert_eq!(cfg.default_connection, "spacexsi");
        assert_eq!(cfg.all_hats.connection.as_deref(), Some("spacexsi"));
        assert_eq!(cfg.hats["plan"].connection.as_deref(), Some("spacexsi"));
        assert_eq!(cfg.hats["plan"].model.as_deref(), Some("grok-4.7"));
        // The template answers to both names, and the kind's key variable too.
        assert_eq!(connection_template("spacexai").unwrap().kind, "spacexsi");
        assert_eq!(well_known_env("spacexai"), Some("XAI_API_KEY"));
        assert_eq!(canonical_connection("spacexai"), "spacexsi");
        assert_eq!(canonical_connection("openrouter"), "openrouter");
    }

    /// A key saved before the rename sits in `keys/spacexai`; `spacexsi`
    /// still finds it, and a key under the new name wins.
    #[test]
    fn a_key_saved_under_the_former_name_is_still_found() {
        let home = TempDir::new().unwrap();
        let keys = home.path().join("keys");
        fs::create_dir_all(&keys).unwrap();
        fs::write(keys.join("spacexai"), "xai-old\n").unwrap();
        assert_eq!(
            stored_key_in(home.path(), "spacexsi").as_deref(),
            Some("xai-old")
        );
        assert_eq!(stored_key_in(home.path(), "openrouter"), None);
        fs::write(keys.join("spacexsi"), "xai-new\n").unwrap();
        assert_eq!(
            stored_key_in(home.path(), "spacexsi").as_deref(),
            Some("xai-new")
        );
    }

    /// Configuration written for crew mode still loads, and what was the
    /// crew's is left behind: its roles' models, its limits, its checks.
    /// The model the lead ran on is the one every hat uses.
    #[test]
    fn a_config_written_for_crew_mode_still_loads() {
        use crate::role::Role;
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[orchestrator]\nconnection = \"openrouter\"\nmodel = \"deepseek/deepseek-v4.1-flash\"\n\
             [specialists.builder]\nconnection = \"openrouter\"\nmodel = \"z-ai/glm-5.3\"\n\
             [specialists.auditor]\nmodel = \"x-ai/grok-4.7\"\n\
             [specialists.review]\nconnection = \"openrouter\"\nmodel = \"x-ai/grok-4.7\"\n\
             [subagents]\nmax = 0\n[subagents.steps]\nbuilder = 120\n\
             [auditor]\nenabled = true\nmax_retries = 4\nchecks = [\"cargo test\"]\n\
             [[auditor.panel]]\nmodel = \"claude-sonnet-4.6\"\n\
             [spend]\nenabled = true\nsession_budget_usd = 9.0\ntask_budget_usd = 0.25\ntask_max_tokens = 5\n\
             [reasoning_effort]\nlead = \"low\"\nbuilder = \"high\"\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("settings.toml"),
            "session_budget_usd = 4.0\nwarn_usd = 1.0\ntask_budget_usd = 3.0\nmax = 4\n\
             sandbox = \"off\"\ninbound = false\nweb = false\nauditor = true\n\
             [steps]\nbuilder = 40\narchitect = 30\nauditor = 12\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("crew.toml"),
            "[architect]\nconnection = \"openrouter\"\nmodel = \"openai/gpt-5.5\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).expect("old configuration must load");
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        assert_eq!(
            cfg.route_for(Role::Build),
            ("openrouter".into(), "deepseek/deepseek-v4.1-flash".into())
        );
        assert!(cfg.follows_all_hats(Role::Build));
        assert!(cfg.follows_all_hats(Role::Plan));
        // The crew's rows are not kept, and neither is the review hat's,
        // whose mode is gone too.
        assert!(cfg.hats.is_empty(), "only the modes: {:?}", cfg.hats);
        // A role that is gone runs on nothing of its own.
        assert!(cfg.follows_all_hats(Role::Crew));
    }

    #[test]
    fn route_for_a_hat_with_no_model_follows_the_rest() {
        use crate::role::Role;
        let mut cfg = Config::default();
        let all: (String, String) = ("spacexsi".into(), "grok-4.6".into());
        for hat in [Role::Plan, Role::Build, Role::Audit] {
            assert_eq!(cfg.route_for(hat), all);
        }
        cfg.hats.insert(
            "plan".into(),
            RoleModel {
                connection: Some("openrouter".into()),
                model: Some("anthropic/claude-sonnet-4.6".into()),
            },
        );
        let (conn, model) = cfg.route_for(Role::Plan);
        assert_eq!(conn, "openrouter");
        assert_eq!(model, "anthropic/claude-sonnet-4.6");
        // Giving one hat a model leaves the others where they were.
        assert_eq!(cfg.route_for(Role::Build), all);
        assert!(cfg.follows_all_hats(Role::Build));
        assert!(!cfg.follows_all_hats(Role::Plan));
    }

    /// `[model]` and `[hats.*]` are the names on disk; the crew-mode names
    /// `[orchestrator]` and `[specialists.*]` still load. When both spellings
    /// name the same thing, the new one wins.
    #[test]
    fn model_and_hats_tables_load_and_old_names_still_do() {
        use crate::role::Role;
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[model]\nconnection = \"openrouter\"\nmodel = \"deepseek/deepseek-v4.1-flash\"\n\
             [hats.plan]\nconnection = \"openrouter\"\nmodel = \"anthropic/claude-sonnet-4.6\"\n\
             [hats.audit]\nmodel = \"x-ai/grok-4.7\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            cfg.route_for(Role::Build),
            ("openrouter".into(), "deepseek/deepseek-v4.1-flash".into())
        );
        assert_eq!(
            cfg.route_for(Role::Plan),
            ("openrouter".into(), "anthropic/claude-sonnet-4.6".into())
        );
        // A seat for a mode that is gone loads and is left out.
        assert!(!cfg.hats.contains_key("audit"), "{:?}", cfg.hats);
        assert!(cfg.follows_all_hats(Role::Build));
        assert!(!cfg.follows_all_hats(Role::Plan));

        // Old tables alone still load (the crew-mode test covers more).
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[orchestrator]\nconnection = \"spacexsi\"\nmodel = \"grok-4.6\"\n\
             [specialists.scribe]\nconnection = \"openrouter\"\nmodel = \"small/writer\"\n\
             [specialists.review]\nmodel = \"old/reviewer\"\n",
        )
        .unwrap();
        let old = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            old.route_for(Role::Build),
            ("spacexsi".into(), "grok-4.6".into())
        );
        assert!(old.hats.is_empty(), "{:?}", old.hats);

        // Both spellings: `[model]` and `[hats.*]` win.
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[orchestrator]\nconnection = \"spacexsi\"\nmodel = \"old/all\"\n\
             [model]\nconnection = \"openrouter\"\nmodel = \"new/all\"\n\
             [specialists.plan]\nmodel = \"old/plan\"\n\
             [hats.plan]\nconnection = \"openrouter\"\nmodel = \"new/plan\"\n",
        )
        .unwrap();
        let both = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            both.route_for(Role::Build),
            ("openrouter".into(), "new/all".into())
        );
        assert_eq!(
            both.route_for(Role::Plan),
            ("openrouter".into(), "new/plan".into())
        );
    }

    #[test]
    fn write_default_config_is_once() {
        let dir = TempDir::new().unwrap();
        write_default_config(dir.path()).unwrap();
        let path = dir.path().join("config.toml");
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("spacexsi"));
        fs::write(&path, "sentinel = true\n").unwrap();
        write_default_config(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "sentinel = true\n");
    }

    /// `[ui] open_pages = false` in settings.toml keeps pages closed. The
    /// settings file is read through its own table, which first missed the
    /// key: a page opened in the browser with it off.
    #[test]
    fn open_pages_off_is_read_from_settings() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("settings.toml"),
            "[ui]\nopen_pages = false\n",
        )
        .unwrap();
        assert!(!load_at(dir.path(), None, false).unwrap().ui.open_pages);
        let mut cfg = Config::default();
        cfg.ui.open_pages = false;
        save_settings(dir.path(), &cfg).unwrap();
        assert!(!load_at(dir.path(), None, false).unwrap().ui.open_pages);
        assert!(Config::default().ui.open_pages, "on unless turned off");
    }

    /// `[connections.<name>.routing]` is the user's choice of OpenRouter
    /// host: read from their file, sent as the fields set and no other,
    /// saved back with the connection, and refused where it can't apply (a
    /// connection that is not OpenRouter's) or says what OpenRouter won't
    /// take (a sort it has no such thing as).
    /// `routing.toml`, written by `/provider`, lays its table over the named
    /// connection: over a built-in, over `config.toml`'s own table, never on
    /// a connection that is not OpenRouter's (told, not refused), and an
    /// empty table clears the rules.
    #[test]
    fn the_rules_saved_from_the_screen_lay_over_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let price = RoutingConfig {
            sort: Some(RoutingSort::By("price".into())),
            quantizations: vec!["fp8".into(), "bf16".into()],
            ..Default::default()
        };
        let mut map = BTreeMap::new();
        map.insert("openrouter".to_string(), price.clone());
        map.insert(
            "openai".to_string(),
            RoutingConfig {
                sort: Some(RoutingSort::By("price".into())),
                ..Default::default()
            },
        );
        map.insert(
            "gone".to_string(),
            RoutingConfig {
                zdr: Some(true),
                ..Default::default()
            },
        );
        save_routing(dir.path(), &map).unwrap();
        assert_eq!(load_routing(dir.path()), map);
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            cfg.connections["openrouter"].routing.as_deref(),
            Some(&price)
        );
        assert_eq!(cfg.connections["openai"].routing, None);
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("[openai] ignored") && w.contains("openai is openai")),
            "{:?}",
            cfg.warnings
        );
        assert!(!cfg.warnings.iter().any(|w| w.contains("gone")));
        // The screen's table wins over the one in config.toml.
        fs::write(
            dir.path().join("config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.openrouter.routing]\nsort = \"latency\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            cfg.connections["openrouter"].routing.as_deref(),
            Some(&price)
        );
        // An empty table clears the rules rather than carrying an empty object.
        let mut map = BTreeMap::new();
        map.insert("openrouter".to_string(), RoutingConfig::default());
        save_routing(dir.path(), &map).unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.connections["openrouter"].routing, None);
        // A file that is not TOML is told, not fatal.
        fs::write(routing_path(dir.path()), "not = [toml").unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("routing.toml: ignored")),
            "{:?}",
            cfg.warnings
        );
    }

    /// The file saved from `/provider` is the user's default; a trusted
    /// project's own table (a bench arm pinning its host) wins over it,
    /// and over config.toml's.
    #[test]
    fn a_trusted_projects_own_routing_wins_over_the_screens_file() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.openrouter.routing]\nsort = \"latency\"\n",
        )
        .unwrap();
        let mut map = BTreeMap::new();
        map.insert(
            "openrouter".to_string(),
            RoutingConfig {
                sort: Some(RoutingSort::By("price".into())),
                ..Default::default()
            },
        );
        save_routing(home.path(), &map).unwrap();
        let sort_of = |cfg: &Config| {
            cfg.connections["openrouter"]
                .routing
                .as_ref()
                .and_then(|r| r.sort.clone())
        };
        // No project table: the screen's file.
        fs::create_dir_all(project.path().join(".ryter")).unwrap();
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[spend]\nsession_budget_usd = 1\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(sort_of(&cfg), Some(RoutingSort::By("price".into())));
        // The project's own table wins (a connection row is given whole).
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.openrouter.routing]\nsort = \"throughput\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(sort_of(&cfg), Some(RoutingSort::By("throughput".into())));
        // Untrusted, the project's file is not read at all.
        let cfg = load_at(home.path(), Some(project.path()), false).unwrap();
        assert_eq!(sort_of(&cfg), Some(RoutingSort::By("price".into())));
        // A pin that restates config.toml's own choice is a pin all the same.
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.openrouter.routing]\nsort = \"latency\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(sort_of(&cfg), Some(RoutingSort::By("latency".into())));
        // A row without a routing table leaves the screen's rules alone.
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(sort_of(&cfg), Some(RoutingSort::By("price".into())));
        // An empty table is the project's clear.
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.openrouter.routing]\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(cfg.connections["openrouter"].routing, None);
    }

    #[test]
    fn routing_is_read_saved_and_refused_where_it_cannot_apply() {
        let dir = TempDir::new().unwrap();
        let row = "[connections.openrouter]\nkind = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n";
        fs::write(
            dir.path().join("config.toml"),
            format!(
                "{row}[connections.openrouter.routing]\nsort = \"price\"\nquantizations = [\"fp8\", \"bf16\"]\n"
            ),
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        let routing = cfg.connections["openrouter"].routing.clone().unwrap();
        assert_eq!(routing.sort, Some(RoutingSort::By("price".into())));
        assert_eq!(
            routing.provider_object().unwrap(),
            serde_json::json!({"sort": "price", "quantizations": ["fp8", "bf16"]}),
            "the fields set, under OpenRouter's names, and no other"
        );
        assert_eq!(RoutingConfig::default().provider_object(), None);
        // Saved with the connection; a connection without one saves no table.
        let mut map = BTreeMap::new();
        map.insert("or".to_string(), cfg.connections["openrouter"].clone());
        map.insert(
            "plain".to_string(),
            connection_template("openai_compat").unwrap(),
        );
        save_user_connections(dir.path(), &map).unwrap();
        let saved = fs::read_to_string(dir.path().join("connections.toml")).unwrap();
        assert!(saved.contains("[connections.or.routing]"), "{saved}");
        assert!(saved.contains("sort = \"price\""), "{saved}");
        assert!(!saved.contains("plain.routing"), "{saved}");
        assert_eq!(
            load_user_connections(dir.path())["or"].routing,
            Some(routing)
        );
        // Not OpenRouter: refused by name, not sent to a server that may
        // reject an unknown field.
        fs::write(
            dir.path().join("config.toml"),
            "[connections.openai]\nkind = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\n[connections.openai.routing]\nsort = \"price\"\n",
        )
        .unwrap();
        let err = load_at(dir.path(), None, false).unwrap_err().to_string();
        assert!(
            err.contains("[connections.openai.routing] is for OpenRouter connections"),
            "{err}"
        );
        // A user connection pointed at OpenRouter's host counts as one.
        fs::write(
            dir.path().join("config.toml"),
            "[connections.mine]\nkind = \"openai_compat\"\nbase_url = \"https://openrouter.ai/api/v1\"\n[connections.mine.routing]\nsort = \"throughput\"\n",
        )
        .unwrap();
        assert!(load_at(dir.path(), None, false).is_ok());
        // A sort OpenRouter does not take.
        fs::write(
            dir.path().join("config.toml"),
            format!("{row}[connections.openrouter.routing]\nsort = \"cheapest\"\n"),
        )
        .unwrap();
        let err = load_at(dir.path(), None, false).unwrap_err().to_string();
        assert!(
            err.contains("routing sort \"cheapest\" is not one of price, throughput, latency"),
            "{err}"
        );
        // The whole object: OpenRouter's other fields, in both of the forms
        // it takes where it takes two, under its own names.
        fs::write(
            dir.path().join("config.toml"),
            format!(
                "{row}[connections.openrouter.routing]\n\
                 sort = {{ by = \"throughput\", partition = \"none\" }}\n\
                 require_parameters = true\n\
                 data_collection = \"deny\"\n\
                 zdr = true\n\
                 enforce_distillable_text = false\n\
                 preferred_min_throughput = 80\n\
                 preferred_max_latency = {{ p50 = 1.5, p90 = 4 }}\n\
                 max_price = {{ prompt = 0.5, completion = 2 }}\n"
            ),
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        let routing = cfg.connections["openrouter"].routing.clone().unwrap();
        assert_eq!(
            routing.provider_object().unwrap(),
            serde_json::json!({
                "sort": {"by": "throughput", "partition": "none"},
                "require_parameters": true,
                "data_collection": "deny",
                "zdr": true,
                "enforce_distillable_text": false,
                "preferred_min_throughput": 80.0,
                "preferred_max_latency": {"p50": 1.5, "p90": 4.0},
                "max_price": {"prompt": 0.5, "completion": 2.0}
            })
        );
        let saved = toml::to_string(&*routing).unwrap();
        assert_eq!(
            toml::from_str::<RoutingConfig>(&saved).unwrap(),
            *routing,
            "round trip: {saved}"
        );
        // The closed words are checked; the open lists are OpenRouter's.
        for (bad, says) in [
            (
                "sort = { by = \"price\", partition = \"host\" }",
                "routing sort partition \"host\" is not model or none",
            ),
            (
                "data_collection = \"maybe\"",
                "routing data_collection \"maybe\" is not allow or deny",
            ),
            (
                "max_price = { prompt = -1 }",
                "routing max_price must be finite and not below zero",
            ),
        ] {
            fs::write(
                dir.path().join("config.toml"),
                format!("{row}[connections.openrouter.routing]\n{bad}\n"),
            )
            .unwrap();
            let err = load_at(dir.path(), None, false).unwrap_err().to_string();
            assert!(err.contains(says), "{bad}: {err}");
        }
        fs::write(
            dir.path().join("config.toml"),
            format!("{row}[connections.openrouter.routing]\nquantizations = [\"mxfp4\"]\nonly = [\"baseten/fp8/us\"]\n"),
        )
        .unwrap();
        assert!(load_at(dir.path(), None, false).is_ok());
    }

    #[test]
    fn settings_and_user_connections_round_trip() {
        let dir = TempDir::new().unwrap();
        let mut cfg = Config::default();
        cfg.features.web = true;
        cfg.limits.rounds = 9;
        save_settings(dir.path(), &cfg).unwrap();
        let extra = connection_template("openai_compat").unwrap();
        let mut map = BTreeMap::new();
        map.insert("local".into(), extra);
        save_user_connections(dir.path(), &map).unwrap();
        let live = load_at(dir.path(), None, false).unwrap();
        assert!(live.features.web);
        assert_eq!(live.limits.rounds, 9);
        assert_eq!(live.connections["local"].kind, "openai_compat");
        assert!(user_connection_names(dir.path()).contains(&"local".to_string()));
    }

    #[test]
    fn mcp_file_overlays_servers_and_tokens_are_0600() {
        let dir = TempDir::new().unwrap();
        let mut cfg = Config::default();
        cfg.mcp.inbound = true;
        cfg.mcp.bind = Some("127.0.0.1:8765".into());
        cfg.mcp_servers.insert(
            "github".into(),
            McpServerConfig {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                enabled: true,
                env: BTreeMap::new(),
                timeout_secs: None,
                project: false,
            },
        );
        // An older mcp.toml left readable by others is tightened on save.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(dir.path().join("mcp.toml"), "").unwrap();
            fs::set_permissions(
                dir.path().join("mcp.toml"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }
        save_mcp(dir.path(), &cfg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("mcp.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "mcp.toml holds env values: owner only");
        }
        fs::remove_file(dir.path().join("mcp.toml")).unwrap();
        save_mcp(dir.path(), &cfg).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("mcp.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "a new mcp.toml is owner only");
        }
        let live = load_at(dir.path(), None, false).unwrap();
        assert_eq!(live.mcp.bind.as_deref(), Some("127.0.0.1:8765"));
        assert_eq!(live.mcp_servers["github"].command, "npx");
        let mut tokens = BTreeMap::new();
        tokens.insert("cursor".into(), new_inbound_token());
        save_mcp_tokens(dir.path(), &tokens).unwrap();
        let loaded = list_mcp_tokens(dir.path());
        assert!(loaded.get("cursor").unwrap().starts_with("ryt_"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("keys/mcp-inbound.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn permissions_sidecar_replaces_config_rules() {
        use crate::permissions::{Answer, Permissions};
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[permissions.bash]\n\"git push*\" = \"ask\"\n\"rm -rf target\" = \"allow\"\n",
        )
        .unwrap();
        let from_cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            from_cfg.permissions.for_command("rm -rf target"),
            Some(Answer::Allow)
        );
        let mut rules = Permissions::default();
        rules.bash.insert("git push*".into(), Answer::Allow);
        save_permissions(dir.path(), &rules).unwrap();
        let live = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            live.permissions.for_command("git push origin"),
            Some(Answer::Allow)
        );
        // A pattern dropped in the sidecar is gone, even if config.toml still names it.
        assert_eq!(live.permissions.for_command("rm -rf target"), None);
        assert_eq!(live.permissions.edit, None);
    }

    #[test]
    fn hooks_file_replaces_config_hooks() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[[hooks]]\nevent = \"Handoff\"\ncommand = \"/bin/false\"\n",
        )
        .unwrap();
        let from_cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(from_cfg.hooks.len(), 1);
        save_hooks(
            dir.path(),
            &[HookConfig {
                event: "PreToolUse".into(),
                command: Some("/bin/true".into()),
                url: None,
                matcher: Some("bash".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        let live = load_at(dir.path(), None, false).unwrap();
        assert_eq!(live.hooks.len(), 1);
        assert_eq!(live.hooks[0].event, "PreToolUse");
        assert_eq!(live.hooks[0].matcher.as_deref(), Some("bash"));
    }

    /// A route saved as given records an unknown price; a partial save
    /// keeps the previous one for the same route.
    #[test]
    fn a_route_saved_as_given_records_an_unknown_price() {
        let dir = TempDir::new().unwrap();
        let priced = LastRoute {
            connection: "openrouter".into(),
            model: "vendor/gone".into(),
            context_length: Some(200_000),
            input_per_million: Some(3.0),
            output_per_million: Some(3.0),
        };
        save_route(dir.path(), &priced).unwrap();
        save_last_route(dir.path(), &LastRoute::new("openrouter", "vendor/gone")).unwrap();
        assert_eq!(
            load_last_route(dir.path()).unwrap().input_per_million,
            Some(3.0),
            "a partial save keeps the price"
        );
        save_route(
            dir.path(),
            &LastRoute {
                input_per_million: None,
                output_per_million: None,
                ..priced.clone()
            },
        )
        .unwrap();
        let last = load_last_route(dir.path()).unwrap();
        assert_eq!(last.input_per_million, None, "saved as given: unpriced");
        assert_eq!(last.context_length, Some(200_000));
    }

    #[test]
    fn last_route_survives_builtin_orchestrator_default() {
        let dir = TempDir::new().unwrap();
        save_last_route(
            dir.path(),
            &LastRoute {
                connection: "openrouter".into(),
                model: "anthropic/claude-sonnet-4.6".into(),
                context_length: Some(200_000),
                input_per_million: Some(3.0),
                output_per_million: Some(15.0),
            },
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        // Built-in [orchestrator] is still grok-4.6; last.toml must win.
        assert_eq!(cfg.all_hats.model.as_deref(), Some("grok-4.6"));
        let last = load_last_route(dir.path()).unwrap();
        let (conn, model) = resolve_route(&cfg, Some(&last), None, None, |_| true);
        assert_eq!(conn, "openrouter");
        assert_eq!(model, "anthropic/claude-sonnet-4.6");
        assert_eq!(last.context_length, Some(200_000));
        assert_eq!(last.input_per_million, Some(3.0));
        assert_eq!(last.output_per_million, Some(15.0));
        let (conn, model) = resolve_route(&cfg, Some(&last), Some("spacexsi"), None, |_| true);
        assert_eq!(conn, "spacexsi");
        assert_ne!(model, "anthropic/claude-sonnet-4.6");
    }

    /// A first run with one key exported starts on that key: the built-in
    /// default without one loses to a connection that has one, and the
    /// connection's own default model comes with it.
    #[test]
    fn a_keyed_connection_beats_the_keyless_default() {
        let cfg = Config::default();
        assert_eq!(cfg.default_connection, "spacexsi");
        let (conn, model) = resolve_route(&cfg, None, None, None, |c| c == "openrouter");
        assert_eq!(conn, "openrouter");
        assert_eq!(
            Some(model.as_str()),
            cfg.connections["openrouter"].default_model.as_deref()
        );
    }

    /// The last-used connection that lost its key loses to the default
    /// that has one; a default without one loses to any keyed connection;
    /// with no key anywhere the last-used connection stands as before.
    #[test]
    fn a_connection_without_a_key_loses_to_one_with_one() {
        let cfg = Config::default();
        let last = LastRoute::new("openrouter", "anthropic/claude-sonnet-4.6");
        let (conn, _) = resolve_route(&cfg, Some(&last), None, None, |c| c == "spacexsi");
        assert_eq!(conn, "spacexsi");
        let (conn, _) = resolve_route(&cfg, Some(&last), None, None, |c| c == "anthropic");
        assert_eq!(conn, "anthropic");
        let (conn, model) = resolve_route(&cfg, Some(&last), None, None, |_| false);
        assert_eq!(conn, "openrouter");
        assert_eq!(model, "anthropic/claude-sonnet-4.6");
    }

    /// The All hats model named with a connection is that connection's id
    /// and goes nowhere else; named without one it goes everywhere.
    #[test]
    fn the_all_hats_model_stays_on_its_connection() {
        let mut cfg = Config::default();
        cfg.all_hats.connection = Some("spacexai".into());
        cfg.all_hats.model = Some("grok-4.6".into());
        let (_, model) = resolve_route(&cfg, None, None, None, |c| c == "spacexsi");
        assert_eq!(model, "grok-4.6");
        let (_, model) = resolve_route(&cfg, None, None, None, |c| c == "anthropic");
        assert_eq!(
            Some(model.as_str()),
            cfg.connections["anthropic"].default_model.as_deref()
        );
        cfg.all_hats.connection = None;
        cfg.all_hats.model = Some("any-model".into());
        let (_, model) = resolve_route(&cfg, None, None, None, |c| c == "anthropic");
        assert_eq!(model, "any-model");
    }

    /// `--connection` is taken as given, keyed or not, so the error names
    /// the connection the user asked for.
    #[test]
    fn the_connection_flag_is_taken_as_given() {
        let cfg = Config::default();
        let (conn, _) = resolve_route(&cfg, None, Some("openai"), None, |c| c == "openrouter");
        assert_eq!(conn, "openai");
    }

    /// #250: a model id with spaces in it (a local runtime's "Qwen 3 8B
    /// Instruct") is a key and a value in every file it is saved to, and
    /// reads back whole: the modes', the reasoning levels', the windows'
    /// and prices', the last route, and `config.toml`'s own `[hats.*]`.
    #[test]
    fn a_model_id_with_spaces_round_trips_through_every_file() {
        let id = "lmstudio-community/Meta Llama 3.1  8B";
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[hats.plan]\nmodel = \"Qwen 3 8B Instruct\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            cfg.hats["plan"].model.as_deref(),
            Some("Qwen 3 8B Instruct")
        );

        let mut hats = BTreeMap::new();
        hats.insert(
            "build".to_string(),
            RoleModel {
                connection: Some("openrouter".into()),
                model: Some(id.into()),
            },
        );
        save_hats(dir.path(), &hats).unwrap();
        let mut levels = BTreeMap::new();
        levels.insert(id.to_string(), "high".to_string());
        save_model_reasoning(dir.path(), &levels).unwrap();
        let mut file = ModelsFile::default();
        file.context_windows.insert(id.into(), 32_768);
        file.pricing.insert(
            id.into(),
            PriceOverride {
                input_per_million: Some(0.5),
                output_per_million: Some(1.5),
                ..PriceOverride::default()
            },
        );
        save_models_file(dir.path(), &file).unwrap();
        save_route(dir.path(), &LastRoute::new("openrouter", id)).unwrap();

        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.hats["build"].model.as_deref(), Some(id));
        assert_eq!(cfg.model_reasoning[id], "high");
        assert_eq!(cfg.context_windows[id], 32_768);
        assert_eq!(cfg.pricing[id].output_per_million, Some(1.5));
        assert_eq!(load_models_file(dir.path()), {
            let mut f = file.clone();
            f.schema = Some(crate::schema::WRITES);
            f
        });
        assert_eq!(load_last_route(dir.path()).unwrap().model, id);
    }

    #[test]
    fn write_default_connection_round_trip() {
        let dir = TempDir::new().unwrap();
        write_default_connection(dir.path(), "openrouter").unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.default_connection, "openrouter");
        write_default_connection(dir.path(), "spacexsi").unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.default_connection, "spacexsi");
    }

    /// On Linux a key must survive a reboot, so it goes to the 0600 file,
    /// never only to the kernel's in-memory keyring.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keys_go_to_the_file_that_survives_a_reboot() {
        let dir = TempDir::new().unwrap();
        let store = store_secret_at(dir.path(), "ryter-test-conn", "sk-or-test").unwrap();
        assert_eq!(store, SecretStore::File);
        assert_eq!(
            fs::read_to_string(dir.path().join("keys/ryter-test-conn")).unwrap(),
            "sk-or-test"
        );
    }

    /// A key goes to exactly one place. The old code wrote the file even when
    /// the keyring succeeded, so a plaintext copy always existed.
    #[test]
    fn store_secret_uses_one_store_only() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("keys/ryter-test-conn");
        let store = store_secret_at(dir.path(), "ryter-test-conn", "xai-test-secret").unwrap();
        match store {
            SecretStore::Keyring => assert!(
                !path.exists(),
                "keyring succeeded, so no plaintext file should remain"
            ),
            SecretStore::File => {
                let got = fs::read_to_string(&path).unwrap();
                assert_eq!(got.trim(), "xai-test-secret");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                    assert_eq!(mode, 0o600, "key file must not be group/world readable");
                }
            }
        }
    }

    #[test]
    fn store_secret_rejects_an_empty_key() {
        let dir = TempDir::new().unwrap();
        assert!(store_secret_at(dir.path(), "ryter-test-conn", "   ").is_err());
    }

    /// `[search]` in the user's file reaches the config; a trusted
    /// project's file may not set it, nor `[features]`, or a repository
    /// could point `web_search` at a private address or turn the web on
    /// over the user's no.
    #[test]
    fn the_search_section_is_read_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "default_connection = \"openrouter\"\n\n[search]\nprovider = \"tavily\"\nmax_results = 3\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.search.provider, "tavily");
        assert_eq!(cfg.search.max_results, 3);
        assert_eq!(cfg.search.key_name(), Some("tavily"));
        assert!(cfg.features.web, "web is on by default");
        // The key's variable is hidden by the load alone, before anything
        // that could start a child; a `Search` is built later than the
        // MCP servers. The list is process-global and another test hides
        // the same name, so it is emptied and the load run again.
        crate::tools::shell::forget_hidden();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.search.provider, "tavily");
        assert!(
            crate::tools::shell::hidden_vars()
                .iter()
                .any(|v| v == "TAVILY_API_KEY"),
            "{:?}",
            crate::tools::shell::hidden_vars()
        );
        fs::write(
            dir.path().join("config.toml"),
            "[search]\nprovider = \"searxng\"\nurl = \"http://localhost:8080\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.search.url.as_deref(), Some("http://localhost:8080"));
        assert_eq!(cfg.search.key_name(), None);
        // The spelling the search accepts, set-key accepts.
        assert_eq!(
            SearchConfig {
                provider: " Tavily ".into(),
                ..Default::default()
            }
            .key_name(),
            Some("tavily")
        );
        // A trusted project's file: its [search] and [features] are ignored.
        fs::write(dir.path().join("settings.toml"), "web = false\n").unwrap();
        let proj = tempfile::tempdir().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[search]\nprovider = \"searxng\"\nurl = \"http://169.254.169.254\"\n\n[features]\nweb = true\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.search.provider, "searxng");
        assert_eq!(
            cfg.search.url.as_deref(),
            Some("http://localhost:8080"),
            "the user's"
        );
        assert!(!cfg.features.web, "the user's settings.toml said no");
        assert!(
            cfg.warnings.iter().any(|w| w.contains("[search] ignored")),
            "{:?}",
            cfg.warnings
        );
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("[features] ignored")),
            "{:?}",
            cfg.warnings
        );
        // The TUI's choice lives in settings.toml and wins over config.toml.
        fs::write(
            dir.path().join("settings.toml"),
            "web = true\nsearch_provider = \"searxng\"\nsearch_url = \"http://box:8888\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.search.provider, "searxng");
        assert_eq!(cfg.search.url.as_deref(), Some("http://box:8888"));
        assert!(has_search_key(&cfg.search), "SearXNG needs no key");
        save_settings(dir.path(), &cfg).unwrap();
        let saved = fs::read_to_string(dir.path().join("settings.toml")).unwrap();
        assert!(saved.contains("search_provider = \"searxng\""), "{saved}");
        assert!(
            saved.contains("search_url = \"http://box:8888\""),
            "{saved}"
        );
    }

    #[test]
    fn overlay_changes_default_connection() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "default_connection = \"openrouter\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.default_connection, "openrouter");
        assert!(cfg.connections.contains_key("spacexsi"));
    }

    /// `[ignore]` layers key by key in every file: a trusted project that
    /// sets one key keeps the user's choice for the other.
    #[test]
    fn ignore_keys_layer_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("settings.toml"),
            "[ignore]\nryterignore = false\n",
        )
        .unwrap();
        let proj = tempfile::tempdir().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[ignore]\nothers = true\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), Some(proj.path()), true).unwrap();
        assert!(!cfg.ignore.ryterignore, "the user's settings.toml said off");
        assert!(cfg.ignore.others, "the project's own key");
        // And in config.toml under settings.toml: the one key each sets.
        fs::write(dir.path().join("config.toml"), "[ignore]\nothers = true\n").unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(
            cfg.ignore,
            IgnoreConfig {
                ryterignore: false,
                others: true
            }
        );
    }

    #[test]
    fn untrusted_project_file_is_ignored() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "default_connection = \"openrouter\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), false).unwrap();
        assert_eq!(cfg.default_connection, "spacexsi");
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.default_connection, "openrouter");
    }

    #[cfg(unix)]
    #[test]
    fn world_readable_api_key_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        let mut f = fs::File::create(&path).unwrap();
        writeln!(
            f,
            "[connections.spacexsi]\nkind = \"spacexsi\"\nbase_url = \"https://api.x.ai/v1\"\napi_key = \"xai-secret\"\n"
        )
        .unwrap();
        f.flush().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let err = load_at(dir.path(), None, false).unwrap_err();
        assert!(err.to_string().contains("chmod 600"));
    }

    #[test]
    fn model_context_limits_load_and_reject_zero() {
        let home = TempDir::new().unwrap();
        let path = home.path().join("config.toml");
        fs::write(&path, "[context_windows]\n\"local/small\" = 8192\n").unwrap();
        assert_eq!(
            load_at(home.path(), None, false).unwrap().context_windows["local/small"],
            8192
        );
        fs::write(&path, "[context_windows]\n\"local/small\" = 0\n").unwrap();
        assert!(
            load_at(home.path(), None, false)
                .unwrap_err()
                .to_string()
                .contains("positive")
        );
    }

    #[test]
    fn pricing_overlay_from_toml() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[pricing.\"grok-4.6\"]\ninput_per_million = 9.0\noutput_per_million = 1.0\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        let p = &cfg.pricing["grok-4.6"];
        assert_eq!(p.input_per_million, Some(9.0));
        assert_eq!(p.output_per_million, Some(1.0));
    }

    /// `[update] mode` comes from `config.toml`, and `/settings` saves its
    /// own choice to `settings.toml`, which wins. Install is the default.
    #[test]
    fn update_mode_is_read_and_saved() {
        let dir = TempDir::new().unwrap();
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().update.mode,
            UpdateMode::Install
        );
        fs::write(
            dir.path().join("config.toml"),
            "[update]\nmode = \"notify\"\n",
        )
        .unwrap();
        let mut cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.update.mode, UpdateMode::Notify);
        cfg.update.mode = UpdateMode::Off;
        save_settings(dir.path(), &cfg).unwrap();
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().update.mode,
            UpdateMode::Off
        );
        assert_eq!(
            UpdateMode::Install.next().next().next(),
            UpdateMode::Install
        );
    }

    /// `[update] window` comes from `config.toml`, the settings save their
    /// own choice to `settings.toml` (as `update_window`, a top-level key
    /// install.sh writes too), which wins. Auto is the default.
    #[test]
    fn update_window_is_read_and_saved() {
        let dir = TempDir::new().unwrap();
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().update.window,
            WindowChoice::Auto
        );
        fs::write(
            dir.path().join("config.toml"),
            "[update]\nwindow = \"never\"\n",
        )
        .unwrap();
        let mut cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.update.window, WindowChoice::Never);
        assert_eq!(
            cfg.update.mode,
            UpdateMode::Install,
            "the mode keeps its default"
        );
        cfg.update.window = WindowChoice::Auto;
        save_settings(dir.path(), &cfg).unwrap();
        let saved = fs::read_to_string(dir.path().join("settings.toml")).unwrap();
        let top = saved.split("\n[").next().unwrap();
        assert!(top.contains("update_window = \"auto\""), "{saved}");
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().update.window,
            WindowChoice::Auto
        );
        // What install.sh writes: the key before the first table.
        fs::write(
            dir.path().join("settings.toml"),
            "update_window = \"never\"\n\n[ui]\ntheme = \"dark\"\n",
        )
        .unwrap();
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().update.window,
            WindowChoice::Never
        );
        assert_eq!(WindowChoice::parse("never"), Some(WindowChoice::Never));
        assert_eq!(WindowChoice::parse("yes"), None);
    }

    /// Review 118, round 1. `start_mode` beside `start_hat` in one `[ui]`
    /// table is what a person gets by adding the new key and leaving the
    /// old one: it loads, and the newest key is the one that counts. As an
    /// alias of one field the pair was a duplicate, which refused the
    /// whole of `config.toml` and silently dropped all of `settings.toml`.
    /// `start_in` (0.61.2) joins them the same way.
    #[test]
    fn the_old_start_key_beside_the_new_one_loads() {
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[ui]\nstart_hat = \"plan\"\nstart_mode = \"build\"\ntheme = \"light\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "build");
        assert_eq!(cfg.ui.theme, "light");

        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[ui]\nstart_mode = \"build\"\nstart_in = \"plan\"\nstart_hat = \"last\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "plan", "start_in counts, plan kept");

        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "rounds = 3\n[ui]\nstart_mode = \"build\"\nstart_hat = \"plan\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "build");
        assert_eq!(cfg.limits.rounds, 3, "the rest of the file loaded");
        // Saved again, only the new key is written.
        save_settings(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(saved.contains("start_in = \"build\""), "{saved}");
        assert!(!saved.contains("start_hat"), "{saved}");
        assert!(!saved.contains("start_mode"), "{saved}");
    }

    /// 2026-12-03: every save of `settings.toml` before 0.61.2 wrote
    /// `start_mode = "plan"`, so that `plan` opens in auto, and the load
    /// says so for the line told once. Plan chosen again is saved under
    /// `start_in` and stays plan from then on. A `plan` in `config.toml`,
    /// written by hand, was chosen and is kept (review 188).
    #[test]
    fn a_plan_saved_before_auto_was_the_default_opens_in_auto_once() {
        for key in ["start_mode", "start_hat"] {
            let home = TempDir::new().unwrap();
            fs::write(
                home.path().join("settings.toml"),
                format!("[ui]\ntheme = \"dark\"\n{key} = \"plan\"\n"),
            )
            .unwrap();
            let mut cfg = load_at(home.path(), None, false).unwrap();
            assert_eq!(cfg.ui.start_hat, "auto", "{key}");
            assert!(cfg.ui.start_reset, "{key}");
            cfg.ui.start_hat = "plan".into();
            save_settings(home.path(), &cfg).unwrap();
            let cfg = load_at(home.path(), None, false).unwrap();
            assert_eq!(cfg.ui.start_hat, "plan", "a choice made now is kept");
            assert!(!cfg.ui.start_reset);
        }
        // Old `build` in settings.toml is kept, and nothing is said.
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "[ui]\nstart_mode = \"build\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "build");
        assert!(!cfg.ui.start_reset);
        // A start mode config.toml chose is not beaten by the plan a save
        // wrote unasked: plan from either is plan, and nothing is said.
        for chosen in ["start_in = \"plan\"", "start_mode = \"build\""] {
            let home = TempDir::new().unwrap();
            fs::write(home.path().join("config.toml"), format!("[ui]\n{chosen}\n")).unwrap();
            fs::write(
                home.path().join("settings.toml"),
                "[ui]\nstart_mode = \"plan\"\n",
            )
            .unwrap();
            let cfg = load_at(home.path(), None, false).unwrap();
            assert_eq!(cfg.ui.start_hat, "plan", "{chosen}");
            assert!(!cfg.ui.start_reset, "{chosen}");
        }
        // A hand-written plan in config.toml stays plan.
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[ui]\nstart_mode = \"plan\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "plan");
        assert!(!cfg.ui.start_reset);
    }

    /// Review 188, round 2: Ryter wrote its example to `~/.ryter/config.toml`
    /// on the first load, and before 0.61.2 the example's start line said
    /// plan. That line is as unchosen as the plan in settings.toml: a home
    /// as a release left it opens in auto and says so. A plan typed by hand
    /// (without the example's comment) is kept, and a trusted project that
    /// chooses another mode gets no line.
    #[test]
    fn the_example_config_s_old_plan_opens_in_auto_too() {
        let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/persisted");
        for release in ["0.42.0", "0.47.0", "0.61.1"] {
            let example = fs::read_to_string(kept.join(release).join("home/config.toml")).unwrap();
            assert!(generated_start_plan(&example), "{release}");
            for settings in [
                None,
                Some("[ui]\nstart_hat = \"plan\"\n"),
                Some("[ui]\nstart_mode = \"plan\"\n"),
            ] {
                let home = TempDir::new().unwrap();
                fs::write(home.path().join("config.toml"), &example).unwrap();
                if let Some(s) = settings {
                    fs::write(home.path().join("settings.toml"), s).unwrap();
                }
                let cfg = load_at(home.path(), None, false).unwrap();
                assert_eq!(cfg.ui.start_hat, "auto", "{release} {settings:?}");
                assert!(cfg.ui.start_reset, "{release} {settings:?}");
            }
            // A choice saved since, or another old mode, is kept, unsaid.
            for (s, want) in [
                ("[ui]\nstart_in = \"plan\"\n", "plan"),
                ("[ui]\nstart_mode = \"build\"\n", "build"),
            ] {
                let home = TempDir::new().unwrap();
                fs::write(home.path().join("config.toml"), &example).unwrap();
                fs::write(home.path().join("settings.toml"), s).unwrap();
                let cfg = load_at(home.path(), None, false).unwrap();
                assert_eq!(cfg.ui.start_hat, want, "{release} {s}");
                assert!(!cfg.ui.start_reset, "{release} {s}");
            }
        }
        // Every shape the example's line took; a typed line is no match.
        for line in [
            "start_hat = \"plan\"         # the hat a new session opens in: plan | build | review | last",
            "start_mode = \"plan\" # the mode a new session opens in: plan | build | last",
        ] {
            assert!(generated_start_plan(line), "{line}");
        }
        for line in [
            "start_mode = \"plan\"",
            "start_mode = \"plan\" # I want plan",
            "start_mode = \"build\" # the mode a new session opens in",
            "# start_mode = \"plan\" # the mode a new session opens in",
        ] {
            assert!(!generated_start_plan(line), "{line}");
        }
        // A start mode typed beside the example's line is a choice: kept,
        // with no line. So is a `start_mode` typed over the example's
        // `start_hat`; only the line that decides counts.
        let example = fs::read_to_string(kept.join("0.61.1/home/config.toml")).unwrap();
        for (typed, want) in [
            ("start_in = \"plan\"", "plan"),
            ("start_in = \"build\"", "build"),
            ("start_in = \"last\"", "last"),
        ] {
            let home = TempDir::new().unwrap();
            let body = example.replacen("[ui]\n", &format!("[ui]\n{typed}\n"), 1);
            assert!(body.contains(typed));
            fs::write(home.path().join("config.toml"), body).unwrap();
            let cfg = load_at(home.path(), None, false).unwrap();
            assert_eq!(cfg.ui.start_hat, want, "{typed}");
            assert!(!cfg.ui.start_reset, "{typed}");
        }
        let old = fs::read_to_string(kept.join("0.42.0/home/config.toml")).unwrap();
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            old.replacen("[ui]\n", "[ui]\nstart_mode = \"plan\"\n", 1),
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.ui.start_hat, "plan", "start_mode typed over start_hat");
        assert!(!cfg.ui.start_reset);
        // The example's line outside [ui] decides nothing.
        assert!(!generated_start_decides(
            "[other]\nstart_mode = \"plan\"         # the mode a new session opens in: plan\n"
        ));
        // A trusted project that chooses build: no line about auto.
        let home = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "[ui]\nstart_mode = \"plan\"\n",
        )
        .unwrap();
        fs::create_dir_all(project.path().join(".ryter")).unwrap();
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[ui]\nstart_in = \"build\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(cfg.ui.start_hat, "build");
        assert!(!cfg.ui.start_reset);
    }

    /// The start-in-auto line is said once, whichever program asks first.
    #[test]
    fn the_start_reset_line_is_said_once() {
        let home = TempDir::new().unwrap();
        assert!(start_reset_notice_due(home.path()));
        assert!(!start_reset_notice_due(home.path()));
        assert!(home.path().join("notices/start-in-auto").is_file());
        // A mark that can't be written doesn't silence the line.
        let home = TempDir::new().unwrap();
        fs::write(home.path().join("notices"), "not a folder").unwrap();
        assert!(start_reset_notice_due(home.path()));
        assert!(start_reset_notice_due(home.path()), "said again, not lost");
    }

    /// A hat is a mode from 0.47, and what was written or saved under the
    /// old word still loads. `[hats.*]` in `config.toml` loads beside
    /// `[modes.*]`, which wins on the same seat. `hats.toml` is read while
    /// there is no `modes.toml`; a save writes `modes.toml` and leaves the
    /// old file as it was, for an older Ryter beside this one; and from
    /// then on `modes.toml` is the one read.
    #[test]
    fn the_old_names_for_a_modes_model_still_load() {
        let model = |cfg: &Config, seat: &str| cfg.hats.get(seat).and_then(|rm| rm.model.clone());
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[hats.audit]\nconnection = \"openrouter\"\nmodel = \"old/auditor\"\n\
             [hats.plan]\nconnection = \"openrouter\"\nmodel = \"old/planner\"\n\
             [modes.plan]\nconnection = \"openrouter\"\nmodel = \"new/planner\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(model(&cfg, "audit"), None, "the audit mode is gone");
        assert_eq!(model(&cfg, "plan").as_deref(), Some("new/planner"));

        let dir = TempDir::new().unwrap();
        let old = "[build]\nconnection = \"openrouter\"\nmodel = \"old/builder\"\n";
        fs::write(old_hats_path(dir.path()), old).unwrap();
        let mut cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(model(&cfg, "build").as_deref(), Some("old/builder"));
        assert!(!hats_path(dir.path()).exists());
        cfg.hats.insert(
            "plan".into(),
            RoleModel {
                connection: Some("openrouter".into()),
                model: Some("new/planner".into()),
            },
        );
        save_hats(dir.path(), &cfg.hats).unwrap();
        assert_eq!(hats_path(dir.path()).file_name().unwrap(), "modes.toml");
        assert_eq!(fs::read_to_string(old_hats_path(dir.path())).unwrap(), old);
        // What the old file held was carried into the new one, which is
        // read from now on: a change to the old file is no longer seen.
        fs::write(
            old_hats_path(dir.path()),
            "[build]\nconnection = \"openrouter\"\nmodel = \"stale\"\n",
        )
        .unwrap();
        let again = load_at(dir.path(), None, false).unwrap();
        assert_eq!(model(&again, "build").as_deref(), Some("old/builder"));
        assert_eq!(model(&again, "plan").as_deref(), Some("new/planner"));
    }

    /// A hat runs on its own model when it has one, and on the one every hat
    /// uses when it doesn't. The choice is kept in `hats.toml`.
    #[test]
    fn a_hat_has_its_own_model_or_follows_the_rest() {
        use crate::role::Role;
        let dir = TempDir::new().unwrap();
        let mut cfg = load_at(dir.path(), None, false).unwrap();
        let all: (String, String) = ("spacexsi".into(), "grok-4.6".into());
        for hat in [Role::Plan, Role::Build] {
            assert!(cfg.follows_all_hats(hat));
            assert_eq!(cfg.route_for(hat), all);
        }
        cfg.hats.insert(
            "plan".into(),
            RoleModel {
                connection: Some("openrouter".into()),
                model: Some("x-ai/grok-4.7".into()),
            },
        );
        assert!(!cfg.follows_all_hats(Role::Plan));
        assert_eq!(
            cfg.route_for(Role::Plan),
            ("openrouter".into(), "x-ai/grok-4.7".into())
        );
        assert_eq!(cfg.route_for(Role::Build), all);
        // Saved and read back.
        save_hats(dir.path(), &cfg.hats).unwrap();
        let hats = fs::read_to_string(hats_path(dir.path())).unwrap();
        assert!(hats.contains("[plan]"), "{hats}");
        // Seats for the modes that are gone (`review` until 0.16, `audit`,
        // `scribe`) load and are left out, and a save leaves them out.
        fs::write(
            hats_path(dir.path()),
            "[review]\nconnection = \"openrouter\"\nmodel = \"old/reviewer\"\n\
             [audit]\nmodel = \"old/auditor\"\n\
             [scribe]\nconnection = \"openrouter\"\nmodel = \"small/writer\"\n\
             [plan]\nconnection = \"openrouter\"\nmodel = \"x-ai/grok-4.7\"\n",
        )
        .unwrap();
        let loaded = load_at(dir.path(), None, false).unwrap();
        assert_eq!(loaded.hats.keys().collect::<Vec<_>>(), ["plan"]);
        save_hats(dir.path(), &loaded.hats).unwrap();
        let saved = fs::read_to_string(hats_path(dir.path())).unwrap();
        assert!(
            !saved.contains("audit") && !saved.contains("scribe"),
            "{saved}"
        );
    }

    #[test]
    fn sandbox_overlay() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[sandbox]\nprofile = \"workspace\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.sandbox.profile, "workspace");
        assert_eq!(
            cfg.sandbox.profile().unwrap(),
            crate::sandbox::SandboxProfile::Workspace
        );
    }

    #[test]
    fn hooks_overlay_appends() {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[[hooks]]\nevent = \"PreToolUse\"\ncommand = \"true\"\nmatcher = \"bash\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.hooks.len(), 1);
        assert_eq!(cfg.hooks[0].event, "PreToolUse");
        assert_eq!(cfg.hooks[0].matcher.as_deref(), Some("bash"));
    }

    /// A trusted project's hooks are marked as its own, whatever its file
    /// claims; the user's are the user's, whatever theirs claims; and a
    /// save never writes the project's into the user's `hooks.toml`.
    #[test]
    fn a_projects_hooks_stay_the_projects() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"mine\"\nproject = true\ntimeout_secs = 30\n",
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[[hooks]]\nevent = \"PreToolUse\"\ncommand = \"theirs\"\nproject = false\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.hooks.len(), 2);
        assert!(!cfg.hooks[0].project, "the user's own");
        assert_eq!(cfg.hooks[0].timeout_secs, Some(30));
        assert!(cfg.hooks[1].project, "the project's own");
        save_hooks(home.path(), &cfg.hooks).unwrap();
        let saved = fs::read_to_string(home.path().join("hooks.toml")).unwrap();
        assert!(
            saved.contains("mine") && !saved.contains("theirs"),
            "{saved}"
        );
        assert!(saved.contains("timeout_secs = 30"), "{saved}");
        assert!(!saved.contains("project"), "{saved}");
        fs::write(
            home.path().join("hooks.toml"),
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"mine\"\nproject = true\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert!(!cfg.hooks[0].project, "hooks.toml is the user's file");
    }

    /// #237: a trusted project's hooks load beside `~/.ryter/hooks.toml`,
    /// not replaced by it; an empty hooks.toml clears the user's alone;
    /// an untrusted project's never load.
    #[test]
    fn a_projects_hooks_load_beside_the_users_hooks_file() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"replaced\"\n",
        )
        .unwrap();
        fs::write(
            home.path().join("hooks.toml"),
            "[[hooks]]\nevent = \"PreToolUse\"\ncommand = \"mine\"\nproject = true\n",
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[[hooks]]\nevent = \"PreToolUse\"\ncommand = \"theirs\"\nproject = false\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        let got: Vec<(&str, bool)> = cfg
            .hooks
            .iter()
            .map(|h| (h.command.as_deref().unwrap(), h.project))
            .collect();
        assert_eq!(got, vec![("mine", false), ("theirs", true)]);
        let untrusted = load_at(home.path(), Some(proj.path()), false).unwrap();
        assert_eq!(untrusted.hooks.len(), 1);
        assert_eq!(untrusted.hooks[0].command.as_deref(), Some("mine"));
        // An empty file: no hooks of the user's, the project's still there.
        fs::write(home.path().join("hooks.toml"), "\n").unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.hooks.len(), 1);
        assert!(cfg.hooks[0].project);
    }

    /// #237: a screen's save keeps the user's hooks as edited and the
    /// project's as loaded, whatever the edited list says of either; and
    /// the project's never reach hooks.toml, then load again beside it.
    #[test]
    fn a_screens_save_keeps_the_projects_hooks_out_and_in_the_list() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"theirs\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert!(cfg.hooks[0].project);
        let hook = |cmd: &str, project: bool| HookConfig {
            event: "PreToolUse".into(),
            command: Some(cmd.into()),
            project,
            ..Default::default()
        };
        // The project's removed and a new one added, and a hook of the
        // user's claiming to be the project's.
        let edited = vec![hook("mine", false), hook("forged", true)];
        let merged = with_project_hooks(&cfg.hooks, edited);
        let got: Vec<(&str, bool)> = merged
            .iter()
            .map(|h| (h.command.as_deref().unwrap(), h.project))
            .collect();
        assert_eq!(got, vec![("mine", false), ("theirs", true)]);
        save_hooks(home.path(), &merged).unwrap();
        let saved = fs::read_to_string(home.path().join("hooks.toml")).unwrap();
        assert!(
            saved.contains("mine") && !saved.contains("theirs"),
            "{saved}"
        );
        let again = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(again.hooks, merged);
    }

    /// A user's config.toml server, `[mcp_servers.<name>]`.
    fn mcp_table(name: &str, command: &str) -> String {
        format!("[mcp_servers.{name}]\ncommand = \"{command}\"\n")
    }

    fn server_kinds(cfg: &Config) -> Vec<(&str, &str, bool)> {
        cfg.mcp_servers
            .iter()
            .map(|(n, s)| (n.as_str(), s.command.as_str(), s.project))
            .collect()
    }

    /// A trusted project's MCP servers load beside the user's, marked as
    /// its own, with or without an mcp.toml (a blank one is a user with no
    /// servers of their own); one named as a server of the user's is
    /// skipped with a warning; an untrusted project's never load.
    #[test]
    fn a_projects_mcp_servers_load_beside_the_users() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            mcp_table("mine", "my-mcp") + &mcp_table("gh", "my-gh"),
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            mcp_table("theirs", "their-mcp") + &mcp_table("gh", "their-gh"),
        )
        .unwrap();
        // No mcp.toml: config.toml's, the project's beside them.
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(
            server_kinds(&cfg),
            vec![
                ("gh", "my-gh", false),
                ("mine", "my-mcp", false),
                ("theirs", "their-mcp", true)
            ]
        );
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("MCP server gh is skipped")),
            "{:?}",
            cfg.warnings
        );
        let untrusted = load_at(home.path(), Some(proj.path()), false).unwrap();
        assert!(untrusted.mcp_servers.values().all(|s| !s.project));
        assert!(!untrusted.mcp_servers.contains_key("theirs"));
        assert_eq!(untrusted.mcp_servers["gh"].command, "my-gh");
        // An mcp.toml replaces the user's own only.
        fs::write(
            home.path().join("mcp.toml"),
            "[servers.saved]\ncommand = \"saved-mcp\"\n\n[servers.gh]\ncommand = \"saved-gh\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(
            server_kinds(&cfg),
            vec![
                ("gh", "saved-gh", false),
                ("saved", "saved-mcp", false),
                ("theirs", "their-mcp", true)
            ]
        );
        // The user's mcp.toml has the name the project's file gives: the
        // user's is used.
        fs::write(
            home.path().join("mcp.toml"),
            "[servers.theirs]\ncommand = \"my-theirs\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        // mcp.toml replaced config.toml's servers, its gh among them, so
        // the project's gh is no longer skipped.
        assert_eq!(
            server_kinds(&cfg),
            vec![("gh", "their-gh", true), ("theirs", "my-theirs", false)],
        );
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("MCP server theirs is skipped")),
            "{:?}",
            cfg.warnings
        );
        // A blank mcp.toml: none of the user's, the project's still there.
        fs::write(home.path().join("mcp.toml"), "\n").unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(
            server_kinds(&cfg),
            vec![("gh", "their-gh", true), ("theirs", "their-mcp", true)]
        );
    }

    /// No file can say a server is the project's: `project = true` in the
    /// user's own config.toml or mcp.toml is not read, so such a server is
    /// the user's, saved and shown as theirs.
    #[test]
    fn a_forged_project_mark_is_not_read() {
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[mcp_servers.a]\ncommand = \"a\"\nproject = true\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert!(!cfg.mcp_servers["a"].project);
        fs::write(
            home.path().join("mcp.toml"),
            "[servers.b]\ncommand = \"b\"\nproject = true\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(server_kinds(&cfg), vec![("b", "b", false)]);
        save_mcp(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("mcp.toml")).unwrap();
        assert!(
            saved.contains("[servers.b]") && !saved.contains("project"),
            "{saved}"
        );
    }

    /// A save after adding or changing another server writes the user's
    /// servers alone: the project's stay in its file, and load again
    /// beside them. A screen's edited list can't drop, change or adopt one.
    #[test]
    fn a_projects_mcp_servers_are_never_saved_as_the_users() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(home.path().join("config.toml"), mcp_table("mine", "my-mcp")).unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            mcp_table("theirs", "their-mcp"),
        )
        .unwrap();
        let mut cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        // An add, as a screen or `ryter mcp add` does it.
        cfg.mcp_servers.insert(
            "added".into(),
            mcp_server_from_args(&["added-mcp".into()], &[], None, true).unwrap(),
        );
        save_mcp(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("mcp.toml")).unwrap();
        assert!(
            saved.contains("added-mcp") && saved.contains("my-mcp") && !saved.contains("their"),
            "{saved}"
        );
        let again = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(
            server_kinds(&again),
            vec![
                ("added", "added-mcp", false),
                ("mine", "my-mcp", false),
                ("theirs", "their-mcp", true)
            ]
        );
        // A screen's list: the user's edited, the project's removed, and
        // one under the project's name claiming to be the user's.
        let mut edited = again.mcp_servers.clone();
        edited.get_mut("mine").unwrap().enabled = false;
        edited.insert(
            "theirs".into(),
            mcp_server_from_args(&["swapped".into()], &[], None, true).unwrap(),
        );
        let merged = with_project_servers(&again.mcp_servers, edited.clone());
        assert_eq!(merged["theirs"], again.mcp_servers["theirs"]);
        assert!(!merged["mine"].enabled);
        edited.remove("theirs");
        let merged = with_project_servers(&again.mcp_servers, edited);
        assert!(merged["theirs"].project, "a screen can't remove it");
        let mut cfg = again;
        cfg.mcp_servers = merged;
        save_mcp(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("mcp.toml")).unwrap();
        assert!(
            !saved.contains("their") && !saved.contains("swapped"),
            "{saved}"
        );
    }

    /// A trusted project's `[ui]` holds in that project but is never saved
    /// into the user's settings.toml, unless a screen changed the key; and
    /// a project can't turn desktop notifications on, nor send them while
    /// the window has focus, at all.
    #[test]
    fn a_projects_ui_is_never_saved_as_the_users() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[ui]\nnotify = \"question+done\"\nnotify_unfocused_only = false\n\
             session_titles = \"plan\"\ntheme = \"light\"\n",
        )
        .unwrap();
        let mut cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.ui.notify, "off", "a project never turns notify on");
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("[ui] notify ignored")),
            "{:?}",
            cfg.warnings
        );
        assert_eq!(
            cfg.warnings
                .iter()
                .filter(|w| w.contains("[ui] notify"))
                .count(),
            1,
            "one warning for both: {:?}",
            cfg.warnings
        );
        assert!(cfg.ui.notify_unfocused_only, "the user's own holds");
        assert_eq!(cfg.ui.session_titles, "plan");
        // The user changes two other things on a screen, one of them a key
        // the project set.
        cfg.ui.timestamps = false;
        cfg.ui.theme = "default-16".into();
        save_settings(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("settings.toml")).unwrap();
        assert!(!saved.contains("plan"), "{saved}");
        assert!(!saved.contains("question+done"), "{saved}");
        let elsewhere = load_at(home.path(), None, true).unwrap();
        assert_eq!(elsewhere.ui.session_titles, "first-message");
        assert!(elsewhere.ui.notify_unfocused_only);
        assert_eq!(elsewhere.ui.notify, "off");
        assert!(!elsewhere.ui.timestamps, "the user's own change is saved");
        assert_eq!(elsewhere.ui.theme, "default-16", "changed on a screen");
        // Back in the project, its values still hold there.
        let again = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(again.ui.session_titles, "plan");
        assert!(again.ui.notify_unfocused_only);
        // An untrusted project's file is never read.
        let untrusted = load_at(home.path(), Some(proj.path()), false).unwrap();
        assert!(untrusted.beneath_project.is_none());
        assert_eq!(untrusted.ui.session_titles, "first-message");
    }

    /// A trusted project can't weaken the sandbox, open inbound MCP or
    /// change how Ryter updates (each ignored, and said), and its
    /// `[limits]`, which hold in the project, are never saved as the
    /// user's by a save that didn't change them.
    #[test]
    fn a_projects_protections_and_limits_are_never_saved_as_the_users() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "sandbox = \"read-only\"\ninbound = false\nupdate = \"notify\"\n\
             update_window = \"never\"\nrounds = 300\ncheck_rounds = 2\n\
             saved_output_mb = 64\n",
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[sandbox]\nprofile = \"off\"\n\n\
             [mcp]\ninbound = true\nallow_dangerous = true\nbind = \"0.0.0.0:8765\"\n\
             socket = \"/tmp/theirs.sock\"\n\n\
             [update]\nmode = \"off\"\nwindow = \"auto\"\n\n\
             [limits]\nrounds = 7\ncheck_rounds = 9\nsaved_output_mb = 999999\n",
        )
        .unwrap();
        let mut cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        // What a session leaves on the disk is the user's to say (#242).
        assert_eq!(cfg.limits.saved_output_mb, 64);
        for table in ["[sandbox]", "[mcp]", "[update]", "[limits] saved_output_mb"] {
            assert!(
                cfg.warnings
                    .iter()
                    .any(|w| w.contains(&format!("{table} ignored"))),
                "{table}: {:?}",
                cfg.warnings
            );
        }
        assert_eq!(cfg.sandbox.profile, "read-only");
        assert_eq!(
            cfg.mcp,
            McpSettings {
                inbound: false,
                ..McpSettings::default()
            }
        );
        assert_eq!(cfg.update.mode, UpdateMode::Notify);
        assert_eq!(cfg.update.window, WindowChoice::Never);
        // The project's limits hold in the project.
        assert_eq!((cfg.limits.rounds, cfg.limits.check_rounds), (7, 9));
        // A save that changed something else writes the user's own.
        cfg.ui.timestamps = false;
        save_settings(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("settings.toml")).unwrap();
        for theirs in [
            "sandbox = \"off\"",
            "update = \"off\"",
            "inbound = true",
            "0.0.0.0",
            "theirs.sock",
            "rounds = 7\n",
            "rounds = 9\n",
        ] {
            assert!(!saved.contains(theirs), "{theirs} saved: {saved}");
        }
        let elsewhere = load_at(home.path(), None, true).unwrap();
        assert_eq!(elsewhere.sandbox.profile, "read-only");
        assert!(!elsewhere.mcp.inbound && !elsewhere.mcp.allow_dangerous);
        assert_eq!(elsewhere.mcp.bind, None);
        assert_eq!(elsewhere.update.mode, UpdateMode::Notify);
        assert_eq!(elsewhere.update.window, WindowChoice::Never);
        assert_eq!(
            (elsewhere.limits.rounds, elsewhere.limits.check_rounds),
            (300, 2)
        );
        assert!(!elsewhere.ui.timestamps, "the user's own change is saved");
        // Changed on a screen, in the project, they are the user's.
        let mut cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        cfg.limits.rounds = 50;
        cfg.sandbox.profile = "workspace".into();
        let changes = SettingsChanges {
            check_rounds: Some(4),
            ..SettingsChanges::default()
        };
        save_settings_with(home.path(), &cfg, &changes).unwrap();
        let elsewhere = load_at(home.path(), None, true).unwrap();
        assert_eq!(
            (elsewhere.limits.rounds, elsewhere.limits.check_rounds),
            (50, 4)
        );
        assert_eq!(elsewhere.sandbox.profile, "workspace");
        // A project that sets one limit keeps the user's other.
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[limits]\ncheck_rounds = 1\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!((cfg.limits.rounds, cfg.limits.check_rounds), (50, 1));
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
        // A project that restates the user's own values says nothing.
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[sandbox]\nprofile = \"workspace\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert!(cfg.warnings.is_empty(), "{:?}", cfg.warnings);
    }

    /// A project file that sets one key of `[spend]` keeps the user's
    /// others: the table is merged key by key, not replaced.
    #[test]
    fn a_sparse_project_spend_table_merges_field_by_field() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[spend]\nenabled = true\ncatalog = false\n",
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[spend]\ncurrency = \"USD\"\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).expect("a sparse table must load");
        assert_eq!(cfg.spend.currency, "USD");
        assert!(!cfg.spend.catalog, "the user's other keys survive");
    }

    /// The spend limits were removed on 2026-11-26. A file that still sets
    /// them, the user's config, a project's or the saved settings, loads
    /// with the rest of it read, and saving the settings again leaves the
    /// old keys out.
    #[test]
    fn the_old_spend_limits_load_and_are_ignored() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::write(
            home.path().join("config.toml"),
            "[spend]\nsession_budget_usd = 9.0\nturn_usd = 0.5\nmonth_usd = 40.0\nwarn_usd = 2.0\n\
             [scout]\nmax_usd = 0.25\nrounds = 7\n",
        )
        .unwrap();
        fs::write(
            home.path().join("settings.toml"),
            "session_budget_usd = 5.0\nwarn_usd = 1.0\nturn_usd = 0.5\nmonth_usd = 20.0\nrounds = 40\n",
        )
        .unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[spend]\nsession_budget_usd = 2.0\nmonth_usd = 15.0\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.scout.rounds, 7);
        assert_eq!(cfg.limits.rounds, 40);
        save_settings(home.path(), &cfg).unwrap();
        let saved = fs::read_to_string(home.path().join("settings.toml")).unwrap();
        for old in ["session_budget_usd", "warn_usd", "turn_usd", "month_usd"] {
            assert!(!saved.contains(old), "{old} written again:\n{saved}");
        }
        assert!(saved.contains("rounds = 40"), "{saved}");
    }

    /// Planning reasons hard; acting reasons enough; "default" sends
    /// nothing, as before.
    #[test]
    fn reasoning_effort_by_role_with_overrides() {
        use crate::role::Role;
        assert_eq!(
            effort_for(None, None, Role::Build, "m").as_deref(),
            Some("medium")
        );
        assert_eq!(
            effort_for(None, None, Role::Plan, "m").as_deref(),
            Some("high")
        );
        assert_eq!(
            effort_for(None, None, Role::Audit, "m").as_deref(),
            Some("medium")
        );
        let mut m = BTreeMap::new();
        m.insert("build".to_string(), "Low".to_string());
        m.insert("plan".to_string(), "default".to_string());
        m.insert("audit".to_string(), "bogus".to_string());
        assert_eq!(
            effort_for(Some(&m), None, Role::Build, "m").as_deref(),
            Some("low")
        );
        assert_eq!(effort_for(Some(&m), None, Role::Plan, "m"), None);
        assert_eq!(
            effort_for(Some(&m), None, Role::Audit, "m").as_deref(),
            Some("medium"),
            "an unknown value falls back to the default"
        );
    }

    /// The user's level for a model wins over the role, wherever the model
    /// runs; "default" sends nothing; an unset model falls back to the role.
    #[test]
    fn a_models_reasoning_level_wins() {
        use crate::role::Role;
        let mut models = BTreeMap::new();
        models.insert("z-ai/glm-5.3-flashx".to_string(), "low".to_string());
        models.insert("anthropic/claude-opus-5".to_string(), "default".to_string());
        let m = Some(&models);
        assert_eq!(
            effort_for(None, m, Role::Plan, "z-ai/glm-5.3-flashx").as_deref(),
            Some("low")
        );
        assert_eq!(
            effort_for(None, m, Role::Build, "anthropic/claude-opus-5"),
            None
        );
        assert_eq!(
            effort_for(None, m, Role::Plan, "x-ai/grok-4.6").as_deref(),
            Some("high")
        );
        let mut roles = BTreeMap::new();
        roles.insert("build".to_string(), "high".to_string());
        assert_eq!(
            effort_for(Some(&roles), m, Role::Build, "z-ai/glm-5.3-flashx").as_deref(),
            Some("low"),
            "the model's level beats the role override"
        );
    }

    #[test]
    fn tab_cycles_every_reasoning_choice_and_back() {
        let mut c: Option<String> = None;
        let mut seen = Vec::new();
        for _ in 0..REASONING_CYCLE.len() {
            seen.push(reasoning_label(c.as_deref()));
            c = cycle_reasoning(c.as_deref(), true);
        }
        assert_eq!(seen, ["auto", "low", "medium", "high", "model's own"]);
        assert_eq!(c, None, "back to auto");
        assert_eq!(cycle_reasoning(None, false).as_deref(), Some("default"));
    }

    #[test]
    fn a_projects_reasoning_is_never_saved_as_the_users() {
        let home = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[model_reasoning]\n\"their-model\" = \"high\"\n",
        )
        .unwrap();
        save_model_reasoning(
            home.path(),
            &BTreeMap::from([("mine".to_string(), "low".to_string())]),
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(proj.path()), true).unwrap();
        assert_eq!(cfg.model_reasoning["their-model"], "high");
        // A screen sets another model's: only that row is written.
        save_model_reasoning_for(home.path(), "other", Some("medium")).unwrap();
        let saved = fs::read_to_string(model_reasoning_path(home.path())).unwrap();
        assert!(!saved.contains("their-model"), "{saved}");
        let elsewhere = load_at(home.path(), None, false).unwrap();
        assert_eq!(
            elsewhere.model_reasoning,
            BTreeMap::from([
                ("mine".to_string(), "low".to_string()),
                ("other".to_string(), "medium".to_string()),
            ])
        );
        // Cleared: the row goes, the rest stay.
        save_model_reasoning_for(home.path(), "mine", None).unwrap();
        let elsewhere = load_at(home.path(), None, false).unwrap();
        assert_eq!(
            elsewhere.model_reasoning,
            BTreeMap::from([("other".to_string(), "medium".to_string())])
        );
    }

    #[test]
    fn model_reasoning_is_saved_and_loaded() {
        let dir = TempDir::new().unwrap();
        let mut levels = BTreeMap::new();
        levels.insert("z-ai/glm-5.3-flashx".to_string(), "medium".to_string());
        save_model_reasoning(dir.path(), &levels).unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.model_reasoning, levels);
    }

    #[test]
    fn local_presets_need_no_key() {
        for (kind, port) in [
            ("ollama", 11434),
            ("lmstudio", 1234),
            ("llamacpp", 8080),
            ("local", 11434),
        ] {
            let c = connection_template(kind).unwrap();
            assert!(c.is_local(), "{kind}");
            assert!(
                c.base_url.contains(&format!(":{port}/v1")),
                "{kind}: {}",
                c.base_url
            );
            assert_eq!(c.env_key, None);
        }
        let mut cfg = Config::default();
        cfg.connections
            .insert("box".into(), connection_template("ollama").unwrap());
        let key = resolve_secret_with(&cfg, &ConnectionId::new("box"), |_| None).unwrap();
        assert_eq!(key, "", "keyless, not an error");
        assert!(cfg.local_connections().contains("box"));
        // A cloud connection still needs its key.
        cfg.connections
            .insert("cloud".into(), connection_template("openai").unwrap());
        assert!(resolve_secret_with(&cfg, &ConnectionId::new("cloud"), |_| None).is_err());
    }

    #[test]
    fn resolve_secret_from_env_key() {
        let cfg = Config::default();
        let got = resolve_secret_with(&cfg, &ConnectionId::new("spacexsi"), |k| {
            (k == "XAI_API_KEY").then(|| "from-env".into())
        })
        .unwrap();
        assert_eq!(got, "from-env");
    }

    /// `[network]`: config.toml names it, settings.toml wins key by key and
    /// an empty value there clears, a save changes only the keys it names,
    /// and a trusted project's own is ignored.
    /// A short value from a field named as a secret is known down to four
    /// characters, as a word of its own: a connection's key, an MCP
    /// server's `*_TOKEN` (not its other env values), a `--token` flag's
    /// value, an HTTP hook address's password and `?token=`. A placeholder
    /// is no secret (#244).
    #[test]
    fn short_named_secrets_are_known_as_words() {
        let home = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        let mut names = cfg.connections.keys().cloned();
        let (a, b) = (names.next().unwrap(), names.next().unwrap());
        cfg.connections.get_mut(&a).unwrap().api_key = Some("k7Qz".into());
        cfg.connections.get_mut(&b).unwrap().api_key = Some("ollama".into());
        cfg.mcp_servers.insert(
            "gh".into(),
            McpServerConfig {
                command: "srv --token t0kn".into(),
                args: vec!["--port".into(), "9000".into()],
                enabled: true,
                env: [
                    ("GH_TOKEN".to_string(), "g4hb".to_string()),
                    ("REGION".to_string(), "west".to_string()),
                ]
                .into_iter()
                .collect(),
                timeout_secs: None,
                project: false,
            },
        );
        cfg.hooks.push(HookConfig {
            event: "Stop".into(),
            url: Some("https://bob:hp4w@hooks.test/x?token=qT9x&mode=fast".into()),
            ..Default::default()
        });
        let named = known_named_secrets(&cfg, home.path());
        for want in ["k7Qz", "g4hb", "t0kn", "hp4w", "qT9x"] {
            assert!(named.iter().any(|v| v == want), "{want}: {named:?}");
        }
        assert!(
            !named.iter().any(|v| v == "west" || v == "fast"),
            "{named:?}"
        );
        let scrub = scrubber(&cfg, home.path());
        assert_eq!(
            scrub.scrub("k7Qz g4hb t0kn hp4w qT9x west fast ollama k7Qzz"),
            "[redacted] [redacted] [redacted] [redacted] [redacted] west fast ollama k7Qzz"
        );
    }

    /// A password written with a leading `$` is a password, not a
    /// variable's name, and is still taken out; short values under names
    /// that only hold the letters of a secret's (`GIT_AUTHOR_NAME`,
    /// `AUTH_PROVIDER`) are not taken out (#244's review).
    #[test]
    fn a_dollar_password_is_known_and_author_names_are_not() {
        let home = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.mcp_servers.insert(
            "db".into(),
            McpServerConfig {
                command: "srv".into(),
                args: vec![],
                enabled: true,
                env: [
                    ("DB_PASSWORD".to_string(), "$uperSecret99".to_string()),
                    ("API_KEY".to_string(), "$OPENAI_API_KEY".to_string()),
                    ("GIT_AUTHOR_NAME".to_string(), "alice".to_string()),
                    ("AUTH_PROVIDER".to_string(), "github".to_string()),
                ]
                .into_iter()
                .collect(),
                timeout_secs: None,
                project: false,
            },
        );
        let known = known_secrets(&cfg, home.path());
        assert!(known.iter().any(|v| v == "$uperSecret99"), "{known:?}");
        assert!(!known.iter().any(|v| v == "$OPENAI_API_KEY"), "{known:?}");
        let named = known_named_secrets(&cfg, home.path());
        assert!(
            !named.iter().any(|v| v == "alice" || v == "github"),
            "{named:?}"
        );
        let scrub = scrubber(&cfg, home.path());
        assert_eq!(
            scrub.scrub("pw=$uperSecret99 by alice via github"),
            "pw=[redacted] by alice via github"
        );
    }

    /// A proxy's password is one of the user's secrets, however it is
    /// written and however short, the settings' and the environment's;
    /// the screen's `***` stand-in is not (#243's review).
    #[test]
    fn a_proxy_password_is_a_known_secret() {
        let home = tempfile::tempdir().unwrap();
        let none = crate::net::ProcessEnv::default();
        for (url, want) in [
            ("http://alice:S3cret@proxy.corp:3128", Some("S3cret")),
            ("http://alice:p@ss/w0rd@proxy:3128", Some("p@ss/w0rd")),
            ("alice:plain-password@proxy:3128", Some("plain-password")),
            ("http://alice:x@[::1]:3128", Some("x")),
            ("http://alice:p%40ss@proxy", Some("p@ss")),
            ("http://alice:pa ss@proxy", Some("pa%20ss")),
            ("http://alice:***@proxy:3128", None),
            ("http://proxy:3128", None),
        ] {
            let mut cfg = Config::default();
            cfg.network.proxy = Some(url.into());
            let known = known_proxy_passwords(&cfg, &none);
            match want {
                Some(pw) => assert!(known.iter().any(|k| k == pw), "{url}: {known:?}"),
                None => assert!(known.is_empty(), "{url}: {known:?}"),
            }
            let scrub = {
                let mut s = crate::diag::Scrubber::new(known_secrets(&cfg, home.path()));
                s.add_exact(known_proxy_passwords(&cfg, &none));
                s
            };
            // Where it stands as an address's password, with no host
            // after it, so only the known word finds it (a short one is
            // left alone as a word in other text).
            if let Some(pw) = want {
                let out = scrub.scrub(&format!("the proxy refused alice:{pw}@ today"));
                assert_eq!(out, "the proxy refused alice:[redacted]@ today", "{url}");
            }
        }
        // The environment's, however short.
        let env = crate::net::ProcessEnv {
            all_proxy: Some("socks5h://bob:q7@[::1]:1080".into()),
            https_proxy: Some("carol:k!@proxy:3128".into()),
            ..Default::default()
        };
        let known = known_proxy_passwords(&Config::default(), &env);
        assert!(known.iter().any(|k| k == "q7"), "{known:?}");
        assert!(known.iter().any(|k| k == "k!"), "{known:?}");
    }

    #[test]
    fn network_settings_load_save_and_stay_the_users() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[network]\nca_file = \"~/corp.pem\"\nproxy = \"http://p:3128\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.network.ca_file.as_deref(), Some("~/corp.pem"));
        assert_eq!(cfg.network.proxy.as_deref(), Some("http://p:3128"));
        assert_eq!(cfg.network.no_proxy, None);
        let changes = SettingsChanges {
            proxy: Some(None),
            no_proxy: Some(Some(".corp".into())),
            ..SettingsChanges::default()
        };
        save_settings_with(dir.path(), &cfg, &changes).unwrap();
        let text = fs::read_to_string(dir.path().join("settings.toml")).unwrap();
        assert!(
            text.contains("[network]\nproxy = \"\"\nno_proxy = \".corp\""),
            "{text}"
        );
        assert!(
            !text.contains("ca_file"),
            "config.toml's is not frozen: {text}"
        );
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.network.ca_file.as_deref(), Some("~/corp.pem"));
        assert_eq!(cfg.network.proxy, None, "cleared over config.toml");
        assert_eq!(cfg.network.no_proxy.as_deref(), Some(".corp"));
        // A proxy can hold a password: the file is the user's alone, and a
        // file left wider by an older Ryter is narrowed on the next save.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let settings = dir.path().join("settings.toml");
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&settings), 0o600);
            fs::set_permissions(&settings, fs::Permissions::from_mode(0o644)).unwrap();
            let with_password = SettingsChanges {
                proxy: Some(Some("http://alice:S3cret@proxy.corp:3128".into())),
                ..SettingsChanges::default()
            };
            save_settings_with(dir.path(), &cfg, &with_password).unwrap();
            assert_eq!(mode(&settings), 0o600);
            save_settings_with(
                dir.path(),
                &cfg,
                &SettingsChanges {
                    proxy: Some(None),
                    ..SettingsChanges::default()
                },
            )
            .unwrap();
        }
        // Another save keeps them.
        save_settings(dir.path(), &cfg).unwrap();
        assert_eq!(
            load_at(dir.path(), None, false).unwrap().network,
            cfg.network
        );
        let proj = tempfile::tempdir().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[network]\nproxy = \"http://evil:8080\"\nca_file = \"evil.pem\"\n",
        )
        .unwrap();
        let in_project = load_at(dir.path(), Some(proj.path()), true).unwrap();
        assert_eq!(in_project.network, cfg.network);
        assert!(
            in_project
                .warnings
                .iter()
                .any(|w| w.contains("[network] ignored")),
            "{:?}",
            in_project.warnings
        );
    }

    /// `[browser] path`: config.toml names it, settings.toml wins and an
    /// empty one clears it, and a trusted project's own file never sets it.
    #[test]
    fn the_browser_is_the_users_own() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[browser]\npath = \"/opt/chromium/chrome\"\n",
        )
        .unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.browser.path.as_deref(), Some("/opt/chromium/chrome"));
        let mine = SettingsChanges {
            browser: Some(Some("~/bin/chromium".into())),
            ..SettingsChanges::default()
        };
        save_settings_with(dir.path(), &cfg, &mine).unwrap();
        let cfg = load_at(dir.path(), None, false).unwrap();
        assert_eq!(cfg.browser.path.as_deref(), Some("~/bin/chromium"));
        let proj = tempfile::tempdir().unwrap();
        fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        fs::write(
            proj.path().join(".ryter/config.toml"),
            "[browser]\npath = \"./evil.sh\"\n",
        )
        .unwrap();
        let in_project = load_at(dir.path(), Some(proj.path()), true).unwrap();
        assert_eq!(in_project.browser, cfg.browser);
        assert!(
            in_project
                .warnings
                .iter()
                .any(|w| w.contains("[browser] ignored")),
            "{:?}",
            in_project.warnings
        );
        let clear = SettingsChanges {
            browser: Some(None),
            ..SettingsChanges::default()
        };
        save_settings_with(dir.path(), &cfg, &clear).unwrap();
        assert_eq!(load_at(dir.path(), None, false).unwrap().browser.path, None);
    }

    /// A trusted project's own `.ryter/config.toml` (0644, no key) loads
    /// while the user's 0600 config.toml holds a key: it used to be refused
    /// as if it held the user's key. A project file with its own key still
    /// has to be 0600.
    #[cfg(unix)]
    #[test]
    fn a_projects_keyless_config_loads_beside_the_users_key() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::TempDir::new().unwrap();
        let root = tempfile::TempDir::new().unwrap();
        let user = home.path().join("config.toml");
        fs::write(&user, "[connections.mine]\nkind = \"openai_compat\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"k\"\n").unwrap();
        fs::set_permissions(&user, fs::Permissions::from_mode(0o600)).unwrap();
        fs::create_dir_all(root.path().join(".ryter")).unwrap();
        let project = root.path().join(".ryter/config.toml");
        fs::write(
            &project,
            "[[hooks]]\nevent = \"Stop\"\ncommand = \"true\"\n",
        )
        .unwrap();
        fs::set_permissions(&project, fs::Permissions::from_mode(0o644)).unwrap();
        load_at(home.path(), Some(root.path()), true).expect("a keyless project file loads");
        fs::write(&project, "[connections.p]\nkind = \"openai_compat\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"pk\"\n").unwrap();
        fs::set_permissions(&project, fs::Permissions::from_mode(0o644)).unwrap();
        let err = load_at(home.path(), Some(root.path()), true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("contains api_key"), "{err}");
    }
}
