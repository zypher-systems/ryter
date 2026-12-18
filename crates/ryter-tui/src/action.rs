//! Side effects the event loop performs on behalf of commands, keys, and panels.

use ryter_core::{ConnectionConfig, Permission, RoutingConfig};

/// Session browser entry mode (`R-POP-38`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionsMode {
    /// Resume on Enter.
    Browse,
    /// Rename focused.
    Rename,
    /// Delete focused.
    Delete,
}

/// Panels the loop can open (`panel::open`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelId {
    /// `/provider`.
    Providers,
    /// `/models`.
    Models,
    /// `/sessions`.
    Sessions(SessionsMode),
    /// `/spend`.
    Spend,
    /// `$` on an empty prompt: the spend drawer.
    SpendDrawer,
    /// `/settings`.
    Settings,
    /// `/theme`.
    Theme,
    /// `/tools`.
    Tools,
    /// `/permissions` — durable `[permissions]` rules.
    Permissions,
    /// `/mcp`.
    Mcp,
    /// `/skills`.
    Skills,
    /// `/rules`.
    Rules,
    /// `/hooks`.
    Hooks,
    /// `/context`.
    Context,
    /// `/help`.
    Help,
    /// `/doctor`.
    Doctor,
    /// `/storage`.
    Storage,
    /// `/changes`.
    Changes,
    /// `/benchmark`.
    Benchmark,
    /// `/commit`.
    Commit,
    /// Enter on an empty prompt: the pager on the newest tool output that
    /// was saved whole (#220).
    SavedOutput,
    /// Esc Esc on an empty prompt, or `/rewind`: the turns to rewind to.
    Rewind,
    /// `/checkpoints`: the session's checkpoints, newest first.
    Checkpoints,
}

/// Everything the loop knows how to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Nothing extra.
    None,
    /// Leave the TUI.
    Quit,
    /// Clear and repaint the terminal (`Ctrl+L`).
    Redraw,
    /// Release or re-grab the mouse (`Ctrl+G`).
    ToggleMouse,
    /// Start a new session.
    New,
    /// Submit the user's message.
    Submit(String),
    /// Run a prompt from an MCP server (`/mcp__server__prompt`): the worker
    /// gets its text from the server and sends that (0.79.0).
    McpPrompt(ryter_app::slash::McpPromptCall),
    /// Hand a message to the turn under way, at its next round (#131).
    Steer(String),
    /// Drop the messages held for the turn under way.
    DropSteer,
    /// Switch and persist the theme.
    SetTheme(String),
    /// Live-preview a theme without persisting.
    PreviewTheme(String),
    /// Drop the preview.
    RevertTheme,
    /// Ask the worker for `/context`.
    Context,
    /// Force a compact pass.
    Compact,
    /// `/btw <question>`: a side question, between turns.
    Btw(String),
    /// Close a side question still out: stop it.
    BtwStop,
    /// Switch the active connection.
    UseConnection(String),
    /// Persist an API key for `name`.
    SetKey {
        /// Connection.
        name: String,
        /// Secret.
        key: String,
    },
    /// Begin secret capture for a connection, or for the search provider.
    BeginSetKey(String),
    /// Choose where `web_search` looks (`/provider`): `tavily`, `searxng`
    /// with its address, or empty for none. Saved to settings.toml.
    SetSearch {
        /// The provider word.
        provider: String,
        /// A SearXNG server's address.
        url: Option<String>,
    },
    /// Live connectivity test.
    TestConnection(String),
    /// Write a new user connection.
    AddConnection {
        /// Name.
        name: String,
        /// Definition.
        conn: ConnectionConfig,
    },
    /// Remove a user connection.
    RemoveConnection(String),
    /// The routing rules for an OpenRouter connection, from `/provider`'s
    /// routing form: a table, or none to leave the host to OpenRouter.
    /// Saved to `~/.ryter/routing.toml`.
    SetRouting {
        /// The connection's name.
        connection: String,
        /// The rules, or none.
        routing: Option<Box<RoutingConfig>>,
    },
    /// The model every hat runs on: on `connection` when given (the
    /// session switches to it), else on the current one.
    SetModel {
        /// The connection the model is on, or the current one.
        connection: Option<String>,
        /// The model id.
        model: String,
    },
    /// Tool permission mode: ask, always, or yolo.
    SetTools {
        /// The mode.
        mode: ryter_core::ToolsMode,
    },
    /// Give a hat its own model (and persist).
    SetHatModel {
        /// The hat: `plan`, `build`, or `review`.
        role: String,
        /// Connection.
        connection: String,
        /// Model.
        model: String,
    },
    /// Put a hat back to following the model every hat uses.
    ResetHatModel(String),
    /// Stop the in-flight turn.
    Cancel,
    /// Open a popout.
    OpenPanel(PanelId),
    /// Load a saved session.
    Resume(String),
    /// Load a saved session found by a word, with `Ctrl+F`'s bar open on
    /// that word at its `nth` match (0.76.0).
    ResumeAt {
        /// Session id.
        id: String,
        /// The word.
        query: String,
        /// Which of the session's matches (0 is the first).
        nth: usize,
    },
    /// Pin or archive a saved session, or undo either (0.76.0).
    MarkSession {
        /// Its folder.
        dir: std::path::PathBuf,
        /// Its title, for the line that says what was done.
        label: String,
        /// Pin (`true`) or unpin.
        pinned: Option<bool>,
        /// Archive (`true`) or bring back.
        archived: Option<bool>,
    },
    /// Delete a saved session.
    DeleteSession(String),
    /// Do a cleanup `/storage` previewed.
    CleanStorage(Box<ryter_core::storage::Plan>),
    /// Set the current session title.
    RenameSession(String),
    /// Set a model's reasoning level (`None` is auto), wherever it runs.
    SetModelReasoning {
        /// Model id.
        model: String,
        /// A level (`none` to `max`), `default`, or `None` for auto.
        level: Option<String>,
    },
    /// `/models` → `Tab`/`Shift+Tab` on a row (0.77.0): the next or
    /// previous reasoning choice `model` takes on `connection` — auto, each
    /// level it takes, the model's own — worked out where the config is
    /// and set as [`Action::SetModelReasoning`].
    CycleModelReasoning {
        /// The connection the row is on.
        connection: String,
        /// Model id.
        model: String,
        /// `Tab` (forward) or `Shift+Tab`.
        forward: bool,
    },
    /// `/effort` (0.77.0): an effort for the next message or the rest of
    /// the session; `None` takes the choice away.
    SetEffort {
        /// Next message or session.
        scope: ryter_core::llm::effort::Scope,
        /// A level, `default` (the model's own), or `None` (auto).
        choice: Option<String>,
    },
    /// `/models` → on a row: a model's context window (`None` clears it),
    /// saved to `~/.ryter/models.toml`.
    SetContextWindow {
        /// Model id.
        model: String,
        /// Tokens, or `None` for what the lists say.
        window: Option<u64>,
    },
    /// `/models` → on a row: a model's price (`None` clears it).
    SetPrice {
        /// Model id.
        model: String,
        /// USD per million tokens.
        price: Option<ryter_core::PriceOverride>,
    },
    /// `/spend` `c`: pull the public price catalog, or not.
    SetCatalog(bool),
    /// `/mcp` add or `e`: a server added (`was` is `None`) or changed.
    EditMcpServer {
        /// The name it had, when edited.
        was: Option<String>,
        /// What the wizard made; env values the user did not retype are
        /// `None`, kept from the saved server.
        edit: ryter_app::overrides::ServerEdit,
    },
    /// Switch hats.
    SetMode(ryter_core::Role),
    /// Auto mode: plan and build on its own (#129).
    SetAuto,
    /// `/undo [force]`: put back what the last build turn changed.
    Undo {
        /// Even over the user's later edits to those files.
        force: bool,
    },
    /// `/redo [force]`: reverse the last undo.
    Redo {
        /// Even over the user's edits since the undo.
        force: bool,
    },
    /// `/stop`: stop the product Ryter started for a test.
    StopProduct,
    /// The answer to "stop the project?" on quit: stop it and leave, or
    /// leave it running.
    QuitAnswer {
        /// Stop it first.
        stop: bool,
    },
    /// `/changes` `X`: put one file back as `base` had it.
    Revert {
        /// Commit to restore from.
        base: String,
        /// Repository-relative path.
        path: String,
    },
    /// `/changes` `x`: put one change of a file back as `base` had it,
    /// keeping the file's other changes.
    /// `/benchmark`: run the bench's tasks on a model.
    StartBench {
        /// The models to run, each on its connection; several are compared.
        seats: Vec<ryter_bench::Seat>,
        /// One level, or every task.
        level: Option<ryter_bench::Level>,
        /// The build hat's `--sandbox` for each copy.
        sandbox: String,
    },
    /// Stop the benchmark run after the task in progress.
    CancelBench,
    /// `/update`: check for a newer release and install it, off the UI
    /// thread, as `ryter update` does.
    UpdateNow,
    RevertHunk {
        /// Commit to restore from.
        base: String,
        /// Repository-relative path.
        path: String,
        /// The change, as the diff numbers them (0-based).
        hunk: usize,
    },
    /// `/commit`: draft a message for these paths.
    DraftCommit(Vec<String>),
    /// `/commit`: commit these paths with this message.
    Commit {
        /// Repository-relative paths.
        paths: Vec<String>,
        /// Full message, receipt included.
        message: String,
        /// Past the pre-commit secret check: the user said commit anyway.
        anyway: bool,
    },
    /// Turn commit receipts on or off, and remember it.
    SetReceipts(bool),
    /// Persist MCP config and reconnect outbound servers.
    SaveMcp,
    /// Bind TCP inbound on the running TUI.
    McpListenTcp,
    /// Stop one outbound MCP server and start it again.
    ReconnectMcp(String),
    /// Give the default inbound token a new value, and show it.
    McpRotateToken,
    /// Put this text on the clipboard, and say so.
    CopyText(String),
    /// Write a skill stub and reload the catalog.
    WriteSkill {
        /// Slash name.
        name: String,
        /// One-line description.
        description: String,
    },
    /// Write a user-command stub.
    WriteCommand {
        /// Slash name.
        name: String,
    },
    /// Delete a skill or command file.
    RemoveCatalog(std::path::PathBuf),
    /// Open a catalog file in `$EDITOR`.
    EditCatalog(std::path::PathBuf),
    /// Open a project file in `$VISUAL`/`$EDITOR` at a line, once the
    /// shared open check (`ryter_app::open::check_open`) lets it.
    EditAt {
        /// As the screen knows it: relative to the project, or absolute.
        path: std::path::PathBuf,
        /// 1-based line to start at.
        line: Option<usize>,
    },
    /// Put this text on the clipboard; what was copied is already said.
    Clipboard(String),
    /// Persist hooks and reload the agent set.
    SaveHooks,
    /// Persist `permissions.toml` and update the live gate.
    SavePermissions,
    /// Persist settings.toml and apply live knobs.
    SaveSettings,
    /// Ask every keyed connection for its models (the scout's picker).
    ListAllModels,
    /// The scout's model, picked from `/settings`: back to the form, to
    /// be saved with it. `None` and `None` is the calling mode's model.
    ScoutPicked {
        /// The connection its row came from.
        connection: Option<String>,
        /// The model id.
        model: Option<String>,
    },
    /// Reply to a permission prompt.
    PermissionReply(Permission),
    /// The mouse button came up over a selection: copy what it covers.
    CopySelection(crate::select::Selection),
    /// Reply to a plan.
    PlanReply(ryter_core::user_io::PlanAnswer),
    /// Reply to `ask_user`.
    AskUserReply(String),
    /// Trust or skip project `.ryter/`.
    TrustProject(bool),
    /// Write `~/.ryter/spend-<session>.csv`.
    ExportSpend,
    /// Write `~/.ryter/doctor-report.txt`.
    SaveDoctorReport,
    /// Write a bug report (`/doctor` → `b`): the transcript only when
    /// `transcript`, into `folder` (empty: `~/.ryter/bug-reports`).
    SaveBugReport {
        /// The box was ticked.
        transcript: bool,
        /// The folder typed.
        folder: String,
    },
    /// Rewind the session to before turn `turn` (0.73.0): the
    /// conversation, the files or both. Once it went ahead, the turn's
    /// text waits in the prompt to be edited and sent again.
    Rewind {
        /// The turn's number.
        turn: u64,
        /// What it takes back.
        scope: ryter_core::rewind::RewindScope,
        /// Even over the user's later edits to the files.
        force: bool,
    },
    /// Fork a session and go on in the fork: `id` `None` is this one, and
    /// `upto` `None` the whole conversation.
    Fork {
        /// The session, by id or prefix.
        id: Option<String>,
        /// Fork before this turn.
        upto: Option<u64>,
    },
    /// Export a session as `md` or `json` into `~/.ryter/exports/`.
    Export {
        /// The session, by id or prefix; `None`: this one.
        id: Option<String>,
        /// The format.
        format: ryter_core::rewind::ExportFormat,
    },
    /// Ask the worker for this session's turns (the rewind picker).
    ListTurns,
    /// Ask the worker for this session's checkpoints.
    ListCheckpoints,
    /// `/changes` since a checkpoint: the open `/changes` takes that
    /// scope, or one opens on it.
    ChangesSince {
        /// The checkpoint's commit.
        sha: String,
        /// The turn it was taken in, when known.
        turn: Option<u64>,
    },
    /// Several in order.
    Many(Vec<Action>),
}
