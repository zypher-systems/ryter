//! Drawable UI state (no terminal, no agent). `R-STATE-01/02`.

pub mod history;
pub mod scroll;

use std::cell::RefCell;
use std::collections::BTreeMap;

use ryter_core::{SlashCatalog, UiConfig, format_usd};

use crate::action::Action;
use crate::activity::{Activity, Mode as ActivityMode};
use crate::chat::cache::RenderCache;
use crate::chat::{Message, MessageKind, MessageMeta, OffsetTimestamp, SystemLevel, ToolStatus};
use crate::composer::Composer;
use crate::palette::Palette;
use crate::panel::PanelStack;
use history::History;
use scroll::ChatScroll;

/// What is said after the model when hats that had their own now follow
/// it: shared with the window.
pub use ryter_app::followed;

/// The clipboard `^v` reads an image from: the system's
/// ([`ryter_app::SystemClipboard`]), or a fake a test puts in.
#[derive(Clone)]
pub struct Clipboard(pub std::sync::Arc<dyn ryter_app::ClipboardProvider>);

impl Default for Clipboard {
    fn default() -> Self {
        Self(std::sync::Arc::new(ryter_app::SystemClipboard::new()))
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clipboard")
    }
}

/// How long a word on the last row stays (`copied 3 lines`).
const FLASH_MS: u64 = 1800;
/// How often the conversation scrolls a row while a selection is held past
/// its edge.
const PULL_MS: u64 = 40;

/// One configured connection for `/provider` and the info panel.
#[derive(Debug, Clone, PartialEq)]
pub struct ConnRow {
    /// Name (`spacexsi`).
    pub name: String,
    /// Kind.
    pub kind: String,
    /// Default model id.
    pub model: String,
    /// Whether a key is resolvable (never the secret).
    pub has_key: bool,
    /// Served by OpenRouter (by kind or by host), so routing rules apply.
    pub openrouter: bool,
    /// The routing rules in force, set in `/provider` or in config.toml.
    pub routing: Option<Box<ryter_core::RoutingConfig>>,
}

/// The search provider as the `/provider` panel shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchRow {
    /// `tavily`, `searxng`, or empty for none.
    pub provider: String,
    /// A SearXNG server's address.
    pub url: Option<String>,
    /// Whether the key the provider needs is in place (never the secret).
    pub has_key: bool,
}

/// The product a test started, while it is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductUp {
    /// When it was started, as the user's clock reads.
    pub at: String,
    /// Where it answers.
    pub address: Option<String>,
    /// The command that stops it.
    pub stop: Option<String>,
}

/// Output tokens as they stream, for the pulse meter: how fast the model
/// is writing now, and over the last few seconds.
#[derive(Debug, Clone, Default)]
pub struct Pulse {
    /// `(when, tokens)`, oldest first, for the last [`Pulse::KEEP_MS`].
    arrivals: std::collections::VecDeque<(u64, u64)>,
}

impl Pulse {
    /// How long arrivals are kept.
    const KEEP_MS: u64 = 10_000;
    /// The rate is tokens over this long.
    const RATE_MS: u64 = 2_000;
    /// Nothing for this long is idle.
    const IDLE_MS: u64 = 3_000;
    /// Seconds of history the meter shows.
    pub const HISTORY: usize = 8;

    /// `tokens` arrived at `now_ms`.
    pub fn push(&mut self, now_ms: u64, tokens: u64) {
        self.arrivals.push_back((now_ms, tokens));
        while self
            .arrivals
            .front()
            .is_some_and(|(t, _)| now_ms.saturating_sub(*t) > Self::KEEP_MS)
        {
            self.arrivals.pop_front();
        }
    }

    /// Tokens a second, over the last two seconds; `None` when nothing has
    /// arrived for three.
    pub fn rate(&self, now_ms: u64) -> Option<u64> {
        let last = self.arrivals.back()?.0;
        if now_ms.saturating_sub(last) > Self::IDLE_MS {
            return None;
        }
        let tokens: u64 = self
            .arrivals
            .iter()
            .filter(|(t, _)| now_ms.saturating_sub(*t) < Self::RATE_MS)
            .map(|(_, n)| n)
            .sum();
        Some(tokens * 1000 / Self::RATE_MS)
    }

    /// Tokens in each of the last [`Pulse::HISTORY`] seconds, oldest first.
    pub fn history(&self, now_ms: u64) -> [u64; Self::HISTORY] {
        let mut out = [0; Self::HISTORY];
        for (t, n) in &self.arrivals {
            let ago = usize::try_from(now_ms.saturating_sub(*t) / 1000).unwrap_or(usize::MAX);
            if ago < Self::HISTORY {
                out[Self::HISTORY - 1 - ago] += n;
            }
        }
        out
    }
}

/// Everything the draw path needs.
#[derive(Debug, Clone)]
pub struct View {
    /// The mode the next message goes out in: plan or build.
    pub mode: ryter_core::Role,
    /// `.ryter/plan.md` as the guard card says it: its heading, or `None`.
    pub plan_file: Option<String>,
    /// Connection name.
    pub connection: String,
    /// Model id.
    pub model: String,
    /// Known USD total.
    pub spend: Option<f64>,
    /// Some turns unpriced.
    pub spend_unknown: bool,
    /// Context fill 0–100, if known.
    pub ctx_pct: Option<u8>,
    /// Transcript, oldest first (`R-CHAT-02`).
    pub messages: Vec<Message>,
    /// Next message id.
    pub next_id: u64,
    /// Current turn number.
    pub turn: u64,
    /// Scroll state.
    pub scroll: ChatScroll,
    /// Reasoning per turn (display only, `R-ACT-12/13`).
    pub reasoning: BTreeMap<u64, String>,
    /// Activity strip.
    pub activity: Activity,
    /// Composer.
    pub composer: Composer,
    /// Images and PDFs waiting to go with the next message: the chips on
    /// the prompt's first row (0.70.0).
    pub attachments: ryter_app::Attachments,
    /// Where `^v` reads an image from: the system clipboard, or a test's.
    pub clipboard: Clipboard,
    /// What the turn being started sends with its text: the tray, moved
    /// here when the message went, and taken by the loop's `Submit`.
    pub outgoing: Vec<ryter_core::media::Part>,
    /// The tray and the words of the message that took it, kept until the
    /// worker says it stored them (its `Media` for the user's parts). A
    /// turn that ends first was refused (a model without vision), and they
    /// come back to the prompt ([`View::give_back`]), as in the window.
    pub sent: Option<(ryter_app::Attachments, String)>,
    /// Command palette when open.
    pub palette: Option<Palette>,
    /// The list of project files while an `@` mention is typed (#219).
    pub mention: Option<crate::mention::Popup>,
    /// Where the mention starts whose list Esc closed: it stays closed.
    pub mention_closed: Option<usize>,
    /// The project's files for that list, walked on a thread of its own
    /// when it first opens.
    pub mention_index: Option<ryter_core::mention::FileIndex>,
    /// Popouts.
    pub panels: PanelStack,
    /// Prompt history.
    pub history: History,
    /// Info panel visible (session state).
    pub panel_visible: bool,
    /// Messages queued while busy (`R-COMP-16`) with `Ctrl+N`, each sent
    /// as a turn of its own, in order, as the one before it ends (#203).
    pub queued: ryter_app::MessageQueue,
    /// Messages sent while busy, as typed, until the model takes them at
    /// its next round (#131).
    pub steering: Vec<String>,
    /// Resolved speaker name (`R-CHAT-11`).
    pub username: String,
    /// Local UTC offset in seconds.
    pub tz_offset: i32,
    /// Model is running.
    pub busy: bool,
    /// A `/benchmark` run is going in its thread.
    pub bench_running: bool,
    /// The sandbox `/benchmark` offers first: the platform's, set at start;
    /// `workspace` until then, so a test sees one screen on every platform.
    pub bench_sandbox: &'static str,
    /// Cancel requested.
    pub cancelling: bool,
    /// `Ctrl+O`: every edit's diff shown whole instead of folded.
    pub diffs_expanded: bool,
    /// The edit row `Alt+↑`/`Alt+↓` picked (a message id): `Alt+E` opens
    /// its file in the editor.
    pub picked_edit: Option<u64>,
    /// `Ctrl+F`'s bar, while it is open (0.76.0).
    pub find: Option<crate::find::FindBar>,
    /// Project path shown in the header (`~/workspace/ryter`).
    pub cwd: String,
    /// Current git branch, if any.
    pub git_branch: Option<String>,
    /// `ask` / `always` / `yolo`.
    pub perm_mode: String,
    /// Durable `[permissions]` rules (`permissions.toml` / config.toml).
    pub permissions: ryter_core::permissions::Permissions,
    /// Skills + user slash commands.
    pub catalog: SlashCatalog,
    /// Editable hook rows (persisted to `hooks.toml`).
    pub hooks: Vec<ryter_core::HookConfig>,
    /// Active theme name.
    pub theme_name: String,
    /// Built-ins plus `~/.ryter/themes/*.toml`.
    pub theme_names: Vec<String>,
    /// Render-cache generation (bumped on theme change).
    pub theme_generation: u32,
    /// Known connections.
    pub connections: Vec<ConnRow>,
    /// Whether the active connection has a key.
    pub has_key: bool,
    /// Where the model list stands (`AgentEvent::ModelsNote`): from the
    /// cache and refreshing, or why the fresh one didn't come.
    pub models_note: Option<String>,
    /// The chat's folded lookup row and what it has counted, while lookups
    /// keep coming.
    pub lookups: Option<(u64, crate::chat::toolview::Lookups)>,
    /// What this turn has done, for its closing line.
    pub tally: crate::chat::toolview::TurnTally,
    /// Session spend when the latest turn started, for the drawer's "this
    /// turn". `None` until a turn starts in this session here.
    pub turn_spend_from: Option<f64>,
    /// Tool call id → (tool, target), for its result.
    pub tool_calls: BTreeMap<String, (String, String)>,
    /// Last known token count.
    pub ctx_tokens: Option<u64>,
    /// Window used for the context bar.
    pub ctx_window: Option<u64>,
    /// Nothing states this model's window: `ctx_window` is a guess.
    pub ctx_window_assumed: bool,
    /// Transcript message count from the last `Context` event.
    pub ctx_messages: Option<usize>,
    /// Per-contributor token estimates.
    pub ctx_breakdown: Vec<(String, u64)>,
    /// What the system prompt holds, part by part (`/context`).
    pub ctx_parts: Vec<ryter_core::event::ContextPart>,
    /// What `/context` says of the ignore files: how many paths
    /// `.ryterignore` leaves out (`ryter_core::ryterignore::context_line`).
    pub ctx_ignored: Option<String>,
    /// `$2/M input / $6/M output` for the active model.
    pub price_label: String,
    /// Last known USD / million input.
    pub price_in: Option<f64>,
    /// Last known USD / million output.
    pub price_out: Option<f64>,
    /// Prices from the model lists providers returned (`/models`), by
    /// connection and model id: the fallback when the built-in price book
    /// doesn't know a model, which is most of OpenRouter's catalog. One id
    /// can be on two connections at two prices.
    pub catalog_rates: BTreeMap<(String, String), (f64, f64)>,
    /// Context windows from the same lists, by connection and model id:
    /// OpenRouter's `x-ai/grok-4.7` is not the `grok-4.7` Ryter knows by
    /// name, and a chosen row's length is the one the picker's column
    /// showed.
    pub catalog_windows: BTreeMap<(String, String), u64>,
    /// The header's price is to be set from the price book again: the
    /// session's connection answered `/models` without the session's
    /// model, so the catalog price the header showed is one the book no
    /// longer charges the turns at. Taken by the event loop, which has the
    /// config the book is loaded from.
    pub reprice: bool,
    /// What this project (its git repository) has cost across sessions.
    /// Read from disk at startup and when `/spend` opens; live spend is added
    /// as it happens.
    pub project_spend: Option<ryter_core::project::ProjectSpend>,
    /// Where the project cost is counted, when that isn't the folder Ryter
    /// runs in: the repository around it (`~/workspace`). The rail names it,
    /// so a total that carries over from other folders explains itself.
    pub project_root: Option<String>,
    /// The newest undo checkpoint: `/changes` compares the last turn to it.
    pub last_checkpoint: Option<String>,
    /// The latest test run's result (`✓ 13 passed`), for a commit receipt.
    pub last_tests: Option<String>,
    /// The model edited files after that run.
    pub tests_stale: bool,
    /// The user's reasoning level per model (`low` / `medium` / `high` /
    /// `default`); a model not listed is "auto".
    pub model_reasoning: BTreeMap<String, String>,
    /// Context windows in effect by model (`[context_windows]` and
    /// `~/.ryter/models.toml`).
    pub context_windows: BTreeMap<String, u64>,
    /// Price overrides in effect by model (`[pricing]` and `models.toml`).
    pub pricing: BTreeMap<String, ryter_core::PriceOverride>,
    /// `[spend] catalog`: the public price catalog is pulled.
    pub spend_catalog: bool,
    /// Each hat's own model, where it has one (set in `/models`).
    pub hats: BTreeMap<String, ryter_core::RoleModel>,
    /// Unix socket path if inbound MCP is listening.
    pub mcp_listen: Option<String>,
    /// Current session id.
    pub session_id: String,
    /// Session title.
    pub session_title: String,
    /// What may earn a desktop notification (0.78.0, `[ui] notify`),
    /// waiting for the loop: it decides with the terminal's focus.
    pub alerts: Vec<ryter_app::notify::Alert>,
    /// Follows the turn for its end: done, failed or stopped.
    pub turn_watch: ryter_app::notify::TurnWatch,
    /// Inbound MCP enabled.
    pub mcp_inbound: bool,
    /// Configured TCP bind (`127.0.0.1:8765`).
    pub mcp_bind: Option<String>,
    /// Bound TCP address, if the TUI started a listener.
    pub mcp_tcp_listen: Option<String>,
    /// Outbound MCP servers.
    pub mcp_servers: BTreeMap<String, ryter_core::McpServerConfig>,
    /// Each outbound server's state, as the engine last told it.
    pub mcp_status: BTreeMap<String, ryter_core::McpServerState>,
    /// The resources the running servers offer, for the `@` list (0.79.0).
    pub mcp_resources: Vec<ryter_core::mcp::McpResource>,
    /// The prompts the running servers offer, for the palette (0.79.0).
    pub mcp_prompts: Vec<ryter_core::mcp::McpPrompt>,
    /// Named inbound bearer tokens (full secret; panel masks unless revealed).
    pub mcp_tokens: Vec<(String, String)>,
    /// Token name to show in the clear.
    pub mcp_reveal: Option<String>,
    /// Known USD by role name.
    pub spend_by_role: BTreeMap<String, f64>,
    /// Known USD by connection.
    pub spend_by_conn: BTreeMap<String, f64>,
    /// `(calls, input, output, cached, usd)` by role.
    pub spend_rows_role: BTreeMap<String, SpendRow>,
    /// Same by connection (`connection · host` where a router names one).
    pub spend_rows_conn: BTreeMap<String, SpendRow>,
    /// This session's spend rows, oldest first: the log on resume, and each
    /// call as its spend event comes.
    pub spend_records: Vec<ryter_core::SpendRecord>,
    /// The spend review made from [`Self::spend_records`] (ryter-app's,
    /// the one the window and `ryter spend --json` show).
    pub spend_view: ryter_app::spend_view::SpendView,
    /// Calls with unknown price (`R-POP-45`).
    pub unpriced_calls: u32,
    /// `[limits] rounds`: model rounds one message may use (0 = no cap).
    pub rounds: u32,
    /// `rounds` came from `--rounds`, for this run: a save of the settings
    /// leaves the saved value alone until the user edits the row.
    pub rounds_from_flag: bool,
    /// Sandbox profile name.
    pub sandbox_profile: String,
    /// `[update] mode`: what Ryter does about a newer release at launch.
    pub update_mode: ryter_core::config::UpdateMode,
    /// `[update] window`: whether an update adds the window beside Ryter.
    pub update_window: ryter_core::config::WindowChoice,
    /// `/update` is running.
    pub updating: bool,
    /// `[features] web`.
    pub web: bool,
    /// Claude Code's rules and skills are read (`[features] claude`).
    pub claude: bool,
    /// Where `web_search` looks, for the `/provider` panel's row.
    pub search: SearchRow,
    /// `[ui]` settings in effect.
    pub ui: UiConfig,
    /// The scout, check rounds, the map's size, each mode's reasoning
    /// effort and `[ui] colors`, as `/settings` shows and saves them
    /// (`ryter_app::sidecar_settings`). `colors` here is the one saved;
    /// `ui.colors` follows it on a save.
    pub sidecar: ryter_app::SidecarSettings,
    /// Whether the terminal this run is in draws the Powerline half-circles
    /// itself: decided once at startup, what `[ui] caps = "auto"` reads.
    pub caps_terminal: bool,
    /// Recently run command names (`R-PAL-12`).
    pub recent_commands: Vec<String>,
    /// Connectivity test status per connection.
    pub conn_tests: BTreeMap<String, String>,
    /// A local runtime's state per connection, as `/provider` asked it
    /// (`Ollama · running · qwen3:8b loaded`).
    pub runtime_states: BTreeMap<String, String>,
    /// Last export path reported by `/spend`.
    pub last_export: Option<String>,
    /// Monotonic clock in ms, advanced by the loop.
    pub now_ms: u64,
    /// When a key last went into a message ([`crate::panel::TYPING_GAP_MS`]).
    pub last_typed_ms: Option<u64>,
    /// `Ctrl+C` armed for quit until this time (`R-COMP-14`).
    pub quit_armed_until: Option<u64>,
    /// A first `Esc` on an empty prompt with no turn running: a second
    /// before this time opens the rewind picker (0.73.0).
    pub rewind_armed_until: Option<u64>,
    /// Text being selected with the mouse: the button is down.
    pub selection: Option<crate::select::Selection>,
    /// A word on the screen's last row, and when it goes: `copied 3 lines`.
    pub flash: Option<(String, u64)>,
    /// What the last frame drew over the conversation: the pinned
    /// question, the "new rows" mark, the palette. A selection of the
    /// conversation is not painted there, and a press there is not one.
    pub covers: RefCell<Vec<ratatui::layout::Rect>>,
    /// Where the last frame drew the welcome, the hat chip and the worn
    /// hat's row, for the motion drawn after it.
    pub marks: RefCell<crate::draw::Marks>,
    /// Render cache (derived; clones start empty).
    pub cache: RefCell<RenderCache>,
    /// Startup warnings not yet shown.
    pub pending_warnings: Vec<String>,
    /// The product is being started right now (the id of the step doing
    /// it): quitting waits for that to be undone.
    pub starting_product: Option<String>,
    /// A turn's events are still arriving: from its start to its close,
    /// whatever ended it. What arrives then is that turn's.
    pub turn_open: bool,
    /// The hat the agent is in, as it last said.
    pub agent_hat: ryter_core::Role,
    /// Hats chosen with Tab that the agent has not yet said it put on.
    pub hats_pending: u32,
    /// The product Ryter started with `run_project`, while it is up:
    /// `/stop` stops it, and quitting asks about it.
    pub product: Option<ProductUp>,
    /// What each hat has done this session: the hat rack.
    pub rack: ryter_core::rack::Rack,
    /// What differs from the last commit, for the instruments: `None`
    /// where there is no repository to compare with.
    pub uncommitted: Option<Vec<ryter_core::review::FileChange>>,
    /// The project's folder, to read those from.
    pub workspace: Option<std::path::PathBuf>,
    /// The screen's size at the last frame: a key that depends on what is
    /// on screen (`^b`) reads it.
    pub screen: std::cell::Cell<(u16, u16)>,
    /// How fast the model is writing.
    pub pulse: Pulse,
    /// Earlier sessions of this project with something in them: the
    /// welcome says how to resume one only when there is one. Read from
    /// disk by [`View::refresh_sessions_count`].
    pub sessions_count: usize,
    /// `~/.ryter`, so that count can be read again.
    pub ryter_home: Option<std::path::PathBuf>,
    /// Checkbox lines of `.ryter/plan.md`, in order.
    pub plan_steps: Vec<(bool, String)>,
    /// Auto mode (#129): Ryter goes between plan and build on its own;
    /// `mode` is the one it is in or starts the next message in.
    pub auto: bool,
    /// The model's todo list, as it last saved it (#128).
    pub todos: Vec<ryter_core::todo::Todo>,
    /// A step with no row of its own went by since the model last wrote:
    /// what it writes next starts a new paragraph.
    pub text_parted: bool,
    /// `/effort` for the next message (0.77.0), as the worker last said:
    /// used up when that message is sent.
    pub effort_next: Option<String>,
    /// `/effort … session`, as the worker last said.
    pub effort_session: Option<String>,
}

/// Aggregated spend row for `/spend`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpendRow {
    /// Model calls.
    pub calls: u32,
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Tokens read from the cache.
    pub cached: u64,
    /// Tokens written to the cache.
    pub written: u64,
    /// Known USD.
    pub usd: f64,
    /// Any unpriced call.
    pub unpriced: bool,
}

impl View {
    /// Make the spend review again from [`Self::spend_records`], and the
    /// `/spend` panel's mode and connection rows from it.
    pub fn refresh_spend(&mut self) {
        self.spend_view = ryter_app::spend_view::SpendView::of(&self.spend_records);
        let row = |f: &ryter_app::spend_view::Figures| SpendRow {
            calls: f.calls,
            input: f.input_tokens,
            output: f.output_tokens,
            cached: f.cached_tokens,
            written: f.cache_write_tokens,
            usd: f.usd,
            unpriced: f.unpriced,
        };
        self.spend_rows_role = self
            .spend_view
            .by_mode
            .iter()
            .map(|g| (role_label(&g.name).to_string(), row(&g.figures)))
            .collect();
        self.spend_rows_conn = self
            .spend_view
            .by_host
            .iter()
            .map(|g| (g.name.clone(), row(&g.figures)))
            .collect();
    }

    /// Empty session chrome for tests / startup.
    /// The seats that can have a model of their own, after the first (the
    /// model the rest follow): the hats.
    pub fn seat_roles(&self) -> &'static [&'static str] {
        HAT_ROLES
    }

    /// Every hat follows the model all hats use: a hat that had a model of
    /// its own loses it. Returns those hats, in the seats' order.
    ///
    /// Choosing a model for "All hats" is this. It used to change only the
    /// model the hats without one of their own follow, so with every hat
    /// set the choice changed nothing that ran, and each hat had to be put
    /// back to `default` by hand.
    pub fn hats_follow(&mut self) -> Vec<&'static str> {
        let own: Vec<&'static str> = HAT_ROLES
            .iter()
            .copied()
            .filter(|role| self.hats.get(*role).is_some_and(|m| m.is_override()))
            .collect();
        for role in HAT_ROLES {
            self.hats.remove(*role);
        }
        own
    }

    /// The model the next message goes to: this hat's own where it has
    /// one, otherwise the one every hat uses.
    pub fn hat_model(&self) -> &str {
        self.model_of(self.mode)
    }

    /// The model `hat` runs on: its own where the user gave it one,
    /// otherwise the one every hat uses.
    pub fn model_of(&self, hat: ryter_core::Role) -> &str {
        self.hats
            .get(hat.as_str())
            .filter(|r| r.is_override())
            .and_then(|r| r.model.as_deref())
            .unwrap_or(&self.model)
    }

    /// The connection `hat` runs on: its own where the user gave it one,
    /// otherwise the session's.
    pub fn connection_of(&self, hat: ryter_core::Role) -> &str {
        self.hats
            .get(hat.as_str())
            .filter(|r| r.is_override())
            .and_then(|r| r.connection.as_deref())
            .unwrap_or(&self.connection)
    }

    /// What the status says of an effort chosen with `/effort` (0.77.0),
    /// in the window's words: `effort high · next message`.
    pub fn effort_status(&self) -> Option<String> {
        ryter_app::effort::status(self.effort_next.as_deref(), self.effort_session.as_deref())
    }

    /// The hat whose model is working: the agent's own while a turn runs,
    /// since a Tab during the turn chooses the hat for the next message
    /// and not for this one (`R-KEY-05`); the hat on otherwise.
    pub fn working_hat(&self) -> ryter_core::Role {
        if self.busy { self.agent_hat } else { self.mode }
    }

    /// `build`, `plan`, `review`, or `test`.
    pub fn mode_label(&self) -> &'static str {
        self.mode.as_str()
    }

    /// `model`'s reasoning choice for people: `auto`, `low`, … .
    pub fn reasoning_label(&self, model: &str) -> &'static str {
        ryter_core::config::reasoning_label(self.model_reasoning.get(model).map(String::as_str))
    }

    /// The level `model` actually gets in `role`, after auto picks one:
    /// the model's own level, else the mode's from /settings, as the
    /// engine reads them.
    pub fn reasoning_effective(&self, role: ryter_core::Role, model: &str) -> String {
        ryter_core::config::effort_for(
            Some(&self.sidecar.reasoning_effort),
            Some(&self.model_reasoning),
            role,
            model,
        )
        .unwrap_or_else(|| "model's own".into())
    }

    pub fn new(connection: String, model: String, cwd: String) -> Self {
        Self {
            mode: ryter_core::Role::Build,
            connection,
            model,
            spend: None,
            spend_unknown: false,
            ctx_pct: None,
            messages: Vec::new(),
            next_id: 1,
            turn: 0,
            scroll: ChatScroll::new(),
            reasoning: BTreeMap::new(),
            activity: Activity::new(ActivityMode::Collapsed),
            composer: Composer::new(),
            attachments: ryter_app::Attachments::default(),
            clipboard: Clipboard::default(),
            outgoing: Vec::new(),
            sent: None,
            palette: None,
            mention: None,
            mention_closed: None,
            mention_index: None,
            panels: PanelStack::default(),
            history: History::default(),
            panel_visible: true,
            queued: ryter_app::MessageQueue::new(),
            steering: Vec::new(),
            username: "you".into(),
            tz_offset: 0,
            busy: false,
            bench_running: false,
            bench_sandbox: "workspace",
            cancelling: false,
            diffs_expanded: false,
            picked_edit: None,
            find: None,
            cwd,
            git_branch: None,
            perm_mode: "ask".into(),
            permissions: ryter_core::permissions::Permissions::default(),
            catalog: SlashCatalog::default(),
            hooks: Vec::new(),
            theme_name: "dark".into(),
            theme_names: crate::theme::BUILTIN_THEMES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            theme_generation: 0,
            connections: Vec::new(),
            has_key: false,
            models_note: None,
            lookups: None,
            tally: Default::default(),
            turn_spend_from: None,
            tool_calls: BTreeMap::new(),
            ctx_tokens: None,
            ctx_window: None,
            ctx_window_assumed: false,
            ctx_messages: None,
            ctx_breakdown: Vec::new(),
            ctx_parts: Vec::new(),
            ctx_ignored: None,
            price_label: String::new(),
            price_in: None,
            catalog_rates: BTreeMap::new(),
            catalog_windows: BTreeMap::new(),
            reprice: false,
            project_spend: None,
            project_root: None,
            last_checkpoint: None,
            last_tests: None,
            tests_stale: false,
            model_reasoning: BTreeMap::new(),
            context_windows: BTreeMap::new(),
            pricing: BTreeMap::new(),
            spend_catalog: true,
            price_out: None,
            hats: BTreeMap::new(),
            mcp_listen: None,
            session_id: String::new(),
            session_title: String::new(),
            alerts: Vec::new(),
            turn_watch: ryter_app::notify::TurnWatch::default(),
            mcp_inbound: true,
            mcp_bind: None,
            mcp_tcp_listen: None,
            mcp_servers: BTreeMap::new(),
            mcp_status: BTreeMap::new(),
            mcp_resources: Vec::new(),
            mcp_prompts: Vec::new(),
            mcp_tokens: Vec::new(),
            mcp_reveal: None,
            spend_by_role: BTreeMap::new(),
            spend_by_conn: BTreeMap::new(),
            spend_rows_role: BTreeMap::new(),
            spend_rows_conn: BTreeMap::new(),
            spend_records: Vec::new(),
            spend_view: Default::default(),
            unpriced_calls: 0,
            rounds: 150,
            rounds_from_flag: false,
            sandbox_profile: "off".into(),
            update_mode: ryter_core::config::UpdateMode::default(),
            update_window: ryter_core::config::WindowChoice::default(),
            updating: false,
            web: false,
            claude: true,
            search: SearchRow::default(),
            ui: UiConfig::default(),
            sidecar: ryter_app::SidecarSettings::from_config(&ryter_core::config::Config::default()),
            caps_terminal: false,
            recent_commands: Vec::new(),
            conn_tests: BTreeMap::new(),
            runtime_states: BTreeMap::new(),
            last_export: None,
            now_ms: 0,
            last_typed_ms: None,
            quit_armed_until: None,
            rewind_armed_until: None,
            selection: None,
            flash: None,
            covers: RefCell::new(Vec::new()),
            marks: RefCell::new(crate::draw::Marks::default()),
            cache: RefCell::new(RenderCache::new()),
            pending_warnings: Vec::new(),
            starting_product: None,
            turn_open: false,
            agent_hat: ryter_core::Role::Build,
            hats_pending: 0,
            product: None,
            rack: ryter_core::rack::Rack::default(),
            uncommitted: None,
            workspace: None,
            plan_file: None,
            screen: std::cell::Cell::new((0, 0)),
            pulse: Pulse::default(),
            sessions_count: 0,
            ryter_home: None,
            plan_steps: Vec::new(),
            todos: Vec::new(),
            auto: false,
            text_parted: false,
            effort_next: None,
            effort_session: None,
        }
    }

    // -- clock ----------------------------------------------------------------

    /// Current wall-clock timestamp at the configured offset.
    pub fn now(&self) -> OffsetTimestamp {
        OffsetTimestamp::now(self.tz_offset)
    }

    /// Advance the monotonic clock (spinner, elapsed, quit arming).
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.activity.tick(now_ms);
        if self.quit_armed_until.is_some_and(|t| now_ms > t) {
            self.quit_armed_until = None;
        }
        if self
            .flash
            .as_ref()
            .is_some_and(|(_, until)| now_ms > *until)
        {
            self.flash = None;
        }
        self.pull_selection(now_ms);
    }

    /// Say `text` on the screen's last row for a moment.
    /// Each configured outbound server's state, in name order: `None`
    /// when the engine hasn't told it yet (no session running).
    pub fn mcp_rows(&self) -> Vec<(String, Option<ryter_core::McpServerState>)> {
        self.mcp_servers
            .iter()
            .map(|(name, cfg)| {
                let state = if cfg.enabled {
                    self.mcp_status.get(name).cloned()
                } else {
                    Some(ryter_core::McpServerState::Disabled)
                };
                (name.clone(), state)
            })
            .collect()
    }

    /// `2/3 up`, the words the window shows too; `None` when no server
    /// is turned on.
    pub fn mcp_summary(&self) -> Option<String> {
        let list: Vec<ryter_core::McpServerStatus> = self
            .mcp_rows()
            .into_iter()
            .map(|(name, state)| {
                ryter_core::McpServerStatus::new(
                    &name,
                    state.unwrap_or(ryter_core::McpServerState::Connecting),
                )
            })
            .collect();
        ryter_core::mcp::mcp_summary(&list)
    }

    /// Whether a turned-on server is down.
    pub fn mcp_any_down(&self) -> bool {
        self.mcp_rows()
            .iter()
            .any(|(_, s)| matches!(s, Some(ryter_core::McpServerState::Down { .. })))
    }

    pub fn flash(&mut self, text: impl Into<String>) {
        self.flash = Some((text.into(), self.now_ms + FLASH_MS));
    }

    /// While the pointer is held past the conversation's edge with the
    /// button down, scroll that way a row at a time and select on.
    fn pull_selection(&mut self, now_ms: u64) {
        let Some(sel) = &mut self.selection else {
            return;
        };
        if sel.pull == 0 || now_ms < sel.pulled_at + PULL_MS {
            return;
        }
        sel.pulled_at = now_ms;
        // The selection ends at a row of the pane, so it takes in whatever
        // the scroll brings there; at the document's end nothing moves.
        self.scroll.scroll_by(isize::from(sel.pull), self.busy);
    }

    // -- messages -------------------------------------------------------------

    /// Append a message and return it for further edits.
    pub fn push(&mut self, kind: MessageKind, body: impl Into<String>) -> &mut Message {
        let id = self.next_id;
        self.next_id += 1;
        let at = self.now();
        self.messages.push(Message {
            id,
            turn: self.turn,
            kind,
            body: body.into(),
            at,
            meta: MessageMeta {
                hat: Some(self.agent_hat),
                ..MessageMeta::default()
            },
            rev: 0,
        });
        self.messages.last_mut().expect("just pushed")
    }

    /// Info system message.
    pub fn system(&mut self, text: impl Into<String>) {
        self.push(
            MessageKind::System {
                level: SystemLevel::Info,
            },
            text,
        );
    }

    /// Warning system message.
    pub fn warn(&mut self, text: impl Into<String>) {
        self.push(
            MessageKind::System {
                level: SystemLevel::Warn,
            },
            text,
        );
    }

    /// Error system message.
    pub fn error(&mut self, text: impl Into<String>) {
        self.push(
            MessageKind::System {
                level: SystemLevel::Error,
            },
            text,
        );
    }

    /// Streamed assistant delta (`R-CHAT-03`).
    pub fn on_token(&mut self, text: &str) {
        // The model that is answering: the one of the hat the agent is in,
        // which a Tab during the turn does not change.
        let model = self.model_of(self.agent_hat).to_string();
        // A step that put no row in the chat (a todo list saved) still
        // parts what the model said before it from what it says after.
        let parted = std::mem::take(&mut self.text_parted);
        match self.messages.last_mut() {
            Some(m) if matches!(m.kind, MessageKind::Assistant { .. }) => {
                if parted && !m.body.trim().is_empty() {
                    m.append("\n\n");
                }
                m.append(text);
            }
            _ => {
                self.push(MessageKind::Assistant { model }, text);
            }
        }
        let tokens = (text.len() as u64).div_ceil(4);
        self.pulse.push(self.now_ms, tokens);
        if self.activity.busy() {
            self.activity.verb = crate::activity::Verb::Writing;
            self.activity.tokens += tokens;
            self.activity.note_delta(self.now_ms);
            self.activity.note_text(text);
        }
    }

    /// Take the engine's word on the outbound MCP servers: each one's
    /// state, and what the running ones offer (their resources for the `@`
    /// list, their prompts for the palette).
    pub fn take_mcp_status(&mut self, servers: &[ryter_core::mcp::McpServerStatus]) {
        self.mcp_status = servers
            .iter()
            .map(|s| (s.name.clone(), s.state.clone()))
            .collect();
        self.mcp_resources = servers
            .iter()
            .flat_map(|s| s.resources.iter().cloned())
            .collect();
        self.mcp_prompts = servers
            .iter()
            .flat_map(|s| s.prompts.iter().cloned())
            .collect();
    }

    /// Send `/mcp__server__prompt` (0.79.0): the worker gets the prompt's
    /// text from its server and sends that. It is a message of its own, so
    /// it waits for no turn: while one is under way, or messages wait, it
    /// goes back on the prompt to send after. The line as typed is the
    /// user's message; the tray goes with it.
    pub fn submit_mcp_prompt(&mut self, call: ryter_app::slash::McpPromptCall) -> Action {
        if self.queued.route(self.turn_state(), true) != ryter_app::Route::Send {
            let name = ryter_core::mcp::prompt_command(&call.server, &call.prompt);
            self.warn(ryter_app::slash::mcp_prompt_waits(&name));
            self.composer.set_text(&call.shown);
            return Action::None;
        }
        // Its arguments, checked here when the server's list has the
        // prompt, so a missing one is said before anything starts.
        if let Some(p) = self
            .mcp_prompts
            .iter()
            .find(|p| p.server == call.server && p.name == call.prompt)
            && let Err(why) = ryter_app::slash::bind_prompt_args(&call, &p.arguments)
        {
            self.warn(why);
            self.composer
                .set_text(&format!("{} ", call.shown.trim_end()));
            return Action::None;
        }
        self.history.push(&call.shown);
        if !self.attachments.is_empty() {
            self.sent = Some((self.attachments.clone(), call.shown.clone()));
        }
        let parts = self.attachments.take();
        self.begin_turn(call.shown.clone());
        if !parts.is_empty()
            && let Some(m) = self.messages.last_mut()
        {
            m.meta.media = parts.iter().map(|p| p.info().tag()).collect();
            m.touch();
        }
        self.outgoing = parts;
        Action::McpPrompt(call)
    }

    /// Start a turn from user text: push the message, anchor, mark busy.
    pub fn submit_user(&mut self, shown: String, expanded: String) -> Action {
        // A pick belongs to what was on screen before this message: it
        // never outlives it, so a later Esc cancels the turn instead.
        self.picked_edit = None;
        // While the model works, a message steers it: it is handed over at
        // the model's next round (#131). A failed turn is still open until
        // it closes, and a message never goes ahead of those already
        // waiting: it joins the queue (#203). The rules are ryter-app's,
        // shared with the window.
        match self.queued.route(self.turn_state(), false) {
            ryter_app::Route::Steer => {
                if self.steering.is_empty() {
                    self.system("steering · the model gets this at its next round");
                }
                self.history.push(&shown);
                self.steering.push(shown);
                return Action::Steer(expanded);
            }
            ryter_app::Route::Queue => return self.enqueue(shown, expanded),
            ryter_app::Route::Send => {}
        }
        self.history.push(&shown);
        // The tray goes with this message, and is shown under it.
        // A copy is kept until the worker stores it; `take` keeps the
        // count of pasted images, so the next is `pasted image 2`.
        if !self.attachments.is_empty() {
            self.sent = Some((self.attachments.clone(), expanded.clone()));
        }
        let parts = self.attachments.take();
        let action = self.start_turn(shown, expanded);
        if !parts.is_empty()
            && let Some(m) = self.messages.last_mut()
        {
            m.meta.media = parts.iter().map(|p| p.info().tag()).collect();
            m.touch();
        }
        self.outgoing = parts;
        action
    }

    /// Where a relative path given to `/attach`, or pasted, starts: the
    /// project's folder.
    pub fn attach_dir(&self) -> std::path::PathBuf {
        self.workspace
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    /// Why a message can't take the tray now, if it can't: images and PDFs
    /// go with a new turn, never with a steer or a queued message.
    pub fn attachments_wait(&self) -> Option<&'static str> {
        (!self.attachments.is_empty() && (self.busy || self.turn_open || !self.queued.is_empty()))
            .then_some(ryter_app::attach::NOT_WHILE_BUSY)
    }

    /// The turn ended before the worker stored the files that went with
    /// its message (a model without vision refused them, before anything
    /// was sent): they go back on the tray, and the message's words into an
    /// empty prompt, to send again on another model. A tray filled since is
    /// left as it is.
    pub fn give_back(&mut self) {
        let Some((back, text)) = self.sent.take() else {
            return;
        };
        if !self.attachments.is_empty() {
            return;
        }
        self.attachments = back;
        if self.composer.is_empty() {
            self.composer.set_text(&text);
        }
    }

    /// A chip and what it holds, as the prompt's tray row says it:
    /// `[image 1] shot.png · 1 KB`.
    pub fn attachment_line(a: &ryter_app::Attachment) -> String {
        format!(
            "{} {} · {}",
            a.chip(),
            a.name,
            ryter_core::media::size_label(a.bytes)
        )
    }

    /// Show `shown` as the user's message of a new turn and mark busy.
    /// Recording it in the prompt history is the caller's: a queued message
    /// was recorded when it was queued.
    fn start_turn(&mut self, shown: String, expanded: String) -> Action {
        self.begin_turn(shown);
        Action::Submit(expanded)
    }

    /// [`Self::start_turn`]'s screen half: `shown` as the user's message,
    /// and busy.
    fn begin_turn(&mut self, shown: String) {
        self.picked_edit = None;
        self.turn += 1;
        let turn = self.turn;
        self.push(MessageKind::User, shown);
        self.scroll.on_submit(turn);
        self.busy = true;
        self.cancelling = false;
        self.activity.start(turn, self.now_ms);
    }

    /// Hold a message until the turn under way is done (`Ctrl+N`); with no
    /// turn under way it is sent now.
    pub fn queue_user(&mut self, shown: String, expanded: String) -> Action {
        // A turn that failed is still under way until it closes, and what
        // already waits goes first.
        match self.queued.route(self.turn_state(), true) {
            ryter_app::Route::Send => self.submit_user(shown, expanded),
            _ => self.enqueue(shown, expanded),
        }
    }

    /// Where the turn stands, for the shared queue rules.
    pub fn turn_state(&self) -> ryter_app::TurnState {
        ryter_app::TurnState {
            busy: self.busy,
            open: self.turn_open,
        }
    }

    /// `↑` on an empty prompt with messages waiting: the newest comes off
    /// the queue into the prompt, to change and send again. False when
    /// none waits.
    pub fn recall_queued(&mut self) -> bool {
        let Some(text) = self.queued.pop_back() else {
            return false;
        };
        self.composer.set_text(&text);
        self.flash(match self.queued.len() {
            0 => "queued message back in the prompt".to_string(),
            n => format!("queued message back in the prompt · {n} still queued"),
        });
        true
    }

    /// `Esc` with messages waiting: the newest is dropped, one each press.
    /// False when none waits.
    pub fn drop_last_queued(&mut self) -> bool {
        if self.queued.pop_back().is_none() {
            return false;
        }
        self.system(ryter_app::queue::dropped_last_line(self.queued.len()));
        true
    }

    /// Put a message after those already waiting, recorded in the prompt
    /// history now, and say where it stands.
    fn enqueue(&mut self, shown: String, expanded: String) -> Action {
        self.history.push(&shown);
        self.queued.push(expanded);
        self.system(ryter_app::queue::queued_line(self.queued.len()));
        Action::None
    }

    /// Start the turn that carries what was typed to steer a turn that
    /// ended before its next round (#131). It was said during that turn,
    /// so it goes ahead of the queue, and it was recorded in the prompt
    /// history when it was typed.
    pub fn send_steer_leftover(&mut self, shown: String, expanded: String) -> Action {
        self.start_turn(shown, expanded)
    }

    /// Say that `n` queued messages were dropped, as `Esc`, `/new` and a
    /// resume do; nothing when none were.
    pub fn say_queue_dropped(&mut self, n: usize) {
        if let Some(line) = ryter_app::queue::dropped_line(n) {
            self.system(line);
        }
    }

    /// Send the oldest queued message once no turn is under way. One at a
    /// time: sending it starts a turn, and the next waits for that one to
    /// end.
    ///
    /// "Under way" lasts until the turn's close (`TurnFinished`), not until
    /// `busy` drops: a failed or cancelled turn says so first, and sending
    /// then would let the stale close release the next message while this
    /// one runs, one turn ahead from there on (#203).
    pub fn send_queued(&mut self) -> Option<Action> {
        let q = self.queued.next(self.turn_state())?;
        Some(self.start_turn(q.clone(), q))
    }

    /// What the model said last in this turn, before it asked: its last
    /// paragraph, on one line, for the "why" on a permission prompt.
    pub fn last_words(&self) -> Option<String> {
        let m = self
            .messages
            .iter()
            .rev()
            .take_while(|m| m.turn == self.turn)
            .find(|m| {
                matches!(m.kind, MessageKind::Assistant { .. }) && !m.body.trim().is_empty()
            })?;
        let para = m
            .body
            .rsplit("\n\n")
            .map(str::trim)
            .find(|p| !p.is_empty())?;
        let flat = para.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(crate::chat::wrap::truncate(&flat, 160))
    }

    /// Whether the session has a turn on screen: before the first one the
    /// transcript shows the opening block instead.
    pub fn has_turns(&self) -> bool {
        self.has_content() || self.busy
    }

    /// Whether the hat chip takes round caps: `round`
    /// does, `square` does not, and `auto` follows the terminal decided at
    /// startup or a Nerd Font, which has the glyphs.
    pub fn round_caps(&self) -> bool {
        match self.ui.caps.as_str() {
            "round" => true,
            "square" => false,
            _ => self.caps_terminal || self.ui.nerd_font,
        }
    }

    /// Count the earlier sessions of this project with something in them,
    /// other than the one open. The welcome names `/sessions` on it, so
    /// it is read again whenever the open session changes (`/new`, a
    /// resume) and after a delete, not once at the start. A session with
    /// no messages is nothing to go back to.
    pub fn refresh_sessions_count(&mut self) {
        let (Some(home), Some(cwd)) = (&self.ryter_home, &self.workspace) else {
            return;
        };
        let open = self.session_id.as_str();
        let n = ryter_core::Session::list(home, cwd).map_or(0, |v| {
            v.iter()
                .filter(|s| s.meta.id.as_str() != open && s.messages > 0)
                .count()
        });
        self.sessions_count = n;
    }

    /// Anything in the transcript worth confirming before `/new`.
    pub fn has_content(&self) -> bool {
        self.messages
            .iter()
            .any(|m| matches!(m.kind, MessageKind::User | MessageKind::Assistant { .. }))
    }

    /// Reset transcript state for `/new` / `/resume` (`R-CHAT-04`).
    /// Returns how many queued messages it dropped: the caller says so
    /// once its own lines are in, since this clears the chat.
    pub fn reset_transcript(&mut self) -> usize {
        self.rack = ryter_core::rack::Rack::default();
        self.messages.clear();
        self.picked_edit = None;
        self.find = None;
        self.reasoning.clear();
        self.history.clear();
        self.turn = 0;
        self.scroll = ChatScroll::new();
        self.activity = Activity::new(self.activity.mode);
        let dropped = self.queued.clear();
        self.steering.clear();
        self.busy = false;
        self.turn_open = false;
        self.cancelling = false;
        self.cache.borrow_mut().clear();
        dropped
    }

    /// Read what is uncommitted again, for the instruments. Nothing is
    /// written to the repository.
    pub fn refresh_uncommitted(&mut self) {
        if let Some(root) = &self.workspace {
            self.uncommitted = ryter_core::review::uncommitted(root).ok();
            let plan = root.join(".ryter/plan.md");
            self.plan_file = file_label(&plan);
            self.plan_steps = plan_steps(&plan);
        }
    }

    /// Put on `role`: plan or build. A session saved in a mode that is
    /// gone opens in the one it maps to.
    pub fn set_mode(&mut self, role: ryter_core::Role) {
        self.mode = role.hat();
    }

    /// Mark a tool row whose call never ran, or never came back: a
    /// resumed session's call the turn stopped before. Not running, and
    /// not failed either.
    pub fn stop_tool(&mut self, id: &str) {
        self.tool_calls.remove(id);
        if let Some(m) = self.messages.iter_mut().rev().find(|m| {
            matches!(m.kind, MessageKind::Tool { .. }) && m.meta.tool_id.as_deref() == Some(id)
        }) {
            if let MessageKind::Tool { status, .. } = &mut m.kind {
                *status = ToolStatus::Stopped;
            }
            m.meta.detail = Some("not run".into());
            m.touch();
        }
    }

    /// Mark the last running tool row with its result.
    pub fn finish_tool(&mut self, id: &str, is_error: bool, duration_ms: Option<u64>) {
        if let Some(m) = self.messages.iter_mut().rev().find(|m| {
            matches!(m.kind, MessageKind::Tool { .. }) && m.meta.tool_id.as_deref() == Some(id)
        }) {
            if let MessageKind::Tool { status, .. } = &mut m.kind {
                *status = if is_error {
                    ToolStatus::Error
                } else {
                    ToolStatus::Ok
                };
            }
            m.meta.duration_ms = duration_ms;
            m.touch();
        }
    }

    /// Top row of the anchored turn's first message, if rendered.
    pub fn anchor_top(&self) -> Option<usize> {
        let t = self.scroll.anchor_turn?;
        self.scroll
            .turn_tops
            .borrow()
            .iter()
            .find(|(turn, _)| *turn == t)
            .map(|(_, top)| *top)
    }

    /// Whether the ledger folds any finished turn right now.
    pub fn has_folded_turns(&self) -> bool {
        let latest = self.messages.iter().map(|m| m.turn).max().unwrap_or(0);
        self.messages.iter().any(|m| {
            m.turn != latest
                && matches!(
                    m.kind,
                    MessageKind::System {
                        level: crate::chat::SystemLevel::Receipt
                    }
                )
        })
    }

    /// The anchored user message.
    pub fn anchor_message(&self) -> Option<&Message> {
        let t = self.scroll.anchor_turn?;
        self.messages
            .iter()
            .find(|m| m.turn == t && matches!(m.kind, MessageKind::User))
    }

    // -- commands -------------------------------------------------------------

    /// Record a palette run for the recency boost.
    pub fn note_recent(&mut self, name: &str) {
        self.recent_commands.retain(|n| n != name);
        self.recent_commands.insert(0, name.to_string());
        self.recent_commands.truncate(10);
    }

    /// What the session has cost, where that can be said: `0` before its
    /// first call, and `None` only when calls were made and none had a
    /// price. A new session used to read as one whose price was unknown.
    pub fn spent(&self) -> Option<f64> {
        match self.spend {
            None if !self.spend_unknown => Some(0.0),
            spend => spend,
        }
    }

    /// Spend label for the header / cards (`$?.??` when any turn was unpriced).
    pub fn spend_label(&self) -> String {
        match self.spend {
            None if self.spend_unknown => format_usd(None),
            // No call yet: nothing spent, and nothing unknown about it.
            None => "$0".into(),
            // Three places under a dime, as every row that names a cost
            // says it: a session that cost $0.004 is never `$0.00`.
            Some(usd) => crate::chat::turn_usd(usd),
        }
    }

    /// Context window in use for gauges.
    /// The context window of `model` on `connection`: the length its
    /// list row gave, else Ryter's own guess for the id, which is 200k for
    /// one it does not know by name.
    pub fn window_of(&self, connection: &str, model: &str) -> u64 {
        self.catalog_windows
            .get(&(connection.to_string(), model.to_string()))
            .copied()
            .unwrap_or_else(|| ryter_core::window_for(model))
    }

    pub fn ctx_window_or_default(&self) -> u64 {
        self.ctx_window
            .unwrap_or_else(|| ryter_core::window_for(&self.model))
    }

    /// Context fraction 0..1.
    pub fn ctx_frac(&self) -> f64 {
        let w = self.ctx_window_or_default().max(1) as f64;
        (self.ctx_tokens.unwrap_or(0) as f64 / w).clamp(0.0, 1.0)
    }
}

/// What a row of spend is called on screen. A total saved while crew mode
/// existed names its roles, and its lead was `orchestrator` in the logs.
pub fn role_label(role: &str) -> &str {
    match role {
        "orchestrator" => "lead",
        other => other,
    }
}

/// The hats that can have a model of their own, in the order the work goes.
pub const HAT_ROLES: &[&str] = &["plan", "build"];

/// Checkbox lines of a plan file, in file order. Anything that is not a
/// task line is left out.
pub fn plan_steps(path: &std::path::Path) -> Vec<(bool, String)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let (done, rest) = if let Some(rest) = t
            .strip_prefix("- [x]")
            .or_else(|| t.strip_prefix("- [X]"))
            .or_else(|| t.strip_prefix("* [x]"))
            .or_else(|| t.strip_prefix("* [X]"))
        {
            (true, rest)
        } else if let Some(rest) = t.strip_prefix("- [ ]").or_else(|| t.strip_prefix("* [ ]")) {
            (false, rest)
        } else {
            continue;
        };
        let text = rest.trim();
        if !text.is_empty() {
            out.push((done, text.to_string()));
        }
    }
    out
}

/// What the guard card says of a file under `.ryter/`: the day it was
/// written and its first heading, cut to fit; `None` when it isn't there.
pub fn file_label(path: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let heading = text
        .lines()
        .find_map(|l| l.strip_prefix("# "))
        .unwrap_or("")
        .trim()
        .to_string();
    let day = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            ryter_core::clock::stamp_at(d.as_secs(), ryter_core::clock::local_offset())
                .chars()
                .take(10)
                .collect::<String>()
        })
        .unwrap_or_default();
    let slug: String = heading
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    Some(match (day.is_empty(), slug.is_empty()) {
        (false, false) => format!("{day} {slug}"),
        (false, true) => day,
        (true, false) => slug,
        (true, true) => "there".to_string(),
    })
}

/// Shipped model list when `GET /models` is unavailable.
pub fn fallback_models(kind: &str, default_model: &str) -> Vec<ryter_core::ModelInfo> {
    let mut v = Vec::new();
    if kind == "spacexsi" || default_model.starts_with("grok-") {
        v.push(model_row("grok-4.7", 500_000, 2.0, 6.0));
        v.push(model_row("grok-4.6", 500_000, 2.0, 6.0));
        v.push(model_row("grok-4.5", 500_000, 2.0, 6.0));
        v.push(model_row("grok-4.3", 1_000_000, 1.25, 2.5));
        v.push(model_row("grok-build-0.1", 256_000, 1.0, 2.0));
    }
    if kind == "anthropic" || default_model.starts_with("claude-") {
        v.push(model_row("claude-opus-5-5", 1_000_000, 4.0, 20.0));
        v.push(model_row("claude-sonnet-5-5", 1_000_000, 2.0, 10.0));
        v.push(model_row("claude-haiku-5-5", 1_000_000, 0.1, 0.5));
    }
    if kind == "openai" || default_model.starts_with("gpt-") {
        v.push(model_row("gpt-6-astra", 1_050_000, 10.0, 50.0));
        v.push(model_row("gpt-6.1-sol", 1_050_000, 2.0, 10.0));
        v.push(model_row("gpt-6-luna", 1_050_000, 0.1, 0.5));
    }
    if !default_model.is_empty() && !v.iter().any(|m| m.id == default_model) {
        v.insert(
            0,
            ryter_core::ModelInfo::named(
                default_model,
                Some(ryter_core::window_for(default_model)),
            ),
        );
    }
    v
}

fn model_row(id: &str, window: u64, input: f64, output: f64) -> ryter_core::ModelInfo {
    ryter_core::ModelInfo {
        id: id.into(),
        context_length: Some(window),
        input_per_million: Some(input),
        output_per_million: Some(output),
        cached_per_million: None,
        cache_write_per_million: None,
        connection: None,
        created: None,
        tools: None,
        images: None,
        runtime: None,
        reasoning: None,
    }
}

/// Resolve the speaker name (`R-CHAT-11`): `[ui] username` → git → `$USER` → `you`.
pub fn resolve_username(
    configured: &str,
    git_name: Option<String>,
    env_user: Option<String>,
) -> String {
    let c = configured.trim();
    if !c.is_empty() {
        return c.to_string();
    }
    if let Some(g) = git_name
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
    {
        return g;
    }
    if let Some(u) = env_user
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
    {
        return u;
    }
    "you".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level /models shows follows the mode's effort from /settings,
    /// as the engine does; a model's own level still wins.
    #[test]
    fn the_shown_reasoning_follows_the_settings_effort() {
        let mut v = View::new("c".into(), "m".into(), "/".into());
        assert_eq!(
            v.reasoning_effective(ryter_core::Role::Build, "m"),
            "medium"
        );
        v.sidecar
            .reasoning_effort
            .insert("build".into(), "low".into());
        assert_eq!(v.reasoning_effective(ryter_core::Role::Build, "m"), "low");
        v.sidecar
            .reasoning_effort
            .insert("build".into(), "off".into());
        assert_eq!(
            v.reasoning_effective(ryter_core::Role::Build, "m"),
            "model's own"
        );
        v.model_reasoning.insert("m".into(), "high".into());
        assert_eq!(v.reasoning_effective(ryter_core::Role::Build, "m"), "high");
    }

    #[test]
    fn username_resolution_order() {
        assert_eq!(
            resolve_username("Dusty", Some("Git".into()), Some("u".into())),
            "Dusty"
        );
        assert_eq!(
            resolve_username("", Some("Git Name".into()), Some("u".into())),
            "Git Name"
        );
        assert_eq!(
            resolve_username("", Some("  ".into()), Some("u".into())),
            "u"
        );
        assert_eq!(resolve_username("", None, None), "you");
    }

    #[test]
    fn submit_streams_into_one_assistant_message() {
        let mut v = View::new("x".into(), "m".into(), "p".into());
        let a = v.submit_user("hi".into(), "hi".into());
        assert_eq!(a, Action::Submit("hi".into()));
        assert_eq!(v.turn, 1);
        assert!(v.busy);
        assert_eq!(v.scroll.anchor_turn, Some(1));
        v.on_token("hel");
        v.on_token("lo");
        assert_eq!(v.messages.len(), 2);
        assert_eq!(v.messages[1].body, "hello");
        assert_eq!(v.messages[1].rev, 1);
        // Submitting while busy steers the turn (#131); Ctrl+N's way
        // queues it for the turn's end (R-COMP-16).
        let a = v.submit_user("next".into(), "next".into());
        assert_eq!(a, Action::Steer("next".into()));
        assert_eq!(v.steering, ["next"]);
        let a = v.queue_user("later".into(), "later".into());
        assert_eq!(a, Action::None);
        assert_eq!(v.queued.iter().collect::<Vec<_>>(), ["later"]);
    }

    /// Without a model list from the server, each built-in has a shipped
    /// one, by its kind or by the shape of its default model's name.
    #[test]
    fn each_built_in_has_a_shipped_model_list() {
        let ids = |kind: &str, model: &str| -> Vec<String> {
            fallback_models(kind, model)
                .into_iter()
                .map(|m| m.id)
                .collect()
        };
        assert_eq!(ids("spacexsi", "grok-4.6")[..2], ["grok-4.7", "grok-4.6"]);
        let claude = ids("anthropic", "claude-opus-5-5");
        assert_eq!(claude[0], "claude-opus-5-5");
        assert!(
            claude.contains(&"claude-haiku-5-5".to_string()),
            "{claude:?}"
        );
        let gpt = ids("openai", "gpt-6.1-sol");
        assert!(
            gpt.contains(&"gpt-6-astra".to_string()) && gpt.contains(&"gpt-6.1-sol".to_string()),
            "{gpt:?}"
        );
        // A user connection is told by its default model's name.
        assert_eq!(
            ids("openai_compat", "claude-sonnet-5-5")[0],
            "claude-opus-5-5"
        );
        // An unknown default model still leads its own list.
        assert_eq!(ids("openai_compat", "my-model"), ["my-model"]);
        let w = fallback_models("anthropic", "claude-opus-5-5")[0].context_length;
        assert_eq!(w, Some(1_000_000));
    }
}
