//! Commands as data (`R-PAL-19`). `/help` and the palette are generated from here.

use crate::action::{Action, PanelId, SessionsMode};
use crate::panel::modal::Confirm;
use crate::view::View;
use ryter_app::{Expansion, Slash};

/// Palette category, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Session lifecycle.
    Session,
    /// The hats: a command puts one on.
    Hats,
    /// Model & providers.
    Model,
    /// Context & spend.
    Context,
    /// Configuration.
    Config,
    /// Extensions.
    Extensions,
    /// Help & diagnostics.
    Help,
    /// Skills and user commands.
    User,
}

impl Category {
    /// All categories in order.
    pub const ALL: [Category; 8] = [
        Category::Session,
        Category::Hats,
        Category::Model,
        Category::Context,
        Category::Config,
        Category::Extensions,
        Category::Help,
        Category::User,
    ];

    /// Uppercase header text.
    pub fn title(self) -> &'static str {
        match self {
            Category::Session => "SESSION",
            Category::Hats => "MODES",
            Category::Model => "MODEL & PROVIDERS",
            Category::Context => "CONTEXT",
            Category::Config => "CONFIGURATION",
            Category::Extensions => "EXTENSIONS",
            Category::Help => "HELP & DIAGNOSTICS",
            Category::User => "YOUR COMMANDS",
        }
    }
}

/// One built-in command.
pub struct CommandSpec {
    /// Name without the slash.
    pub name: &'static str,
    /// Matchable and runnable alternates.
    pub aliases: &'static [&'static str],
    /// Group.
    pub category: Category,
    /// One line.
    pub description: &'static str,
    /// Argument hint.
    pub usage: Option<&'static str>,
    /// Shows `▸` and supports `→`.
    pub opens_panel: bool,
    /// Keybinding column.
    pub keybinding: Option<&'static str>,
    /// Matchable but not listed.
    pub hidden: bool,
    /// Runner: receives the argument tail.
    pub run: fn(&mut View, &str) -> Action,
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "/{}", self.name)
    }
}

#[allow(clippy::too_many_arguments)]
const fn spec(
    name: &'static str,
    aliases: &'static [&'static str],
    category: Category,
    description: &'static str,
    usage: Option<&'static str>,
    opens_panel: bool,
    keybinding: Option<&'static str>,
    hidden: bool,
    run: fn(&mut View, &str) -> Action,
) -> CommandSpec {
    CommandSpec {
        name,
        aliases,
        category,
        description,
        usage,
        opens_panel,
        keybinding,
        hidden,
        run,
    }
}

/// The inventory (§10.4). Every 0.1 function survives.
pub const COMMANDS: &[CommandSpec] = &[
    // Session
    spec(
        "new",
        &[],
        Category::Session,
        "Start a fresh session",
        None,
        false,
        None,
        false,
        run_new,
    ),
    spec(
        "sessions",
        &["resume"],
        Category::Session,
        "Browse, resume, rename, or delete sessions",
        Some("[id]"),
        true,
        None,
        false,
        run_sessions,
    ),
    spec(
        "storage",
        &["cleanup"],
        Category::Session,
        "What sessions and checkpoints take up, and a cleanup shown before it is done",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Storage),
    ),
    spec(
        "rename",
        &[],
        Category::Session,
        "Set the session title",
        Some("<title>"),
        true,
        None,
        false,
        run_rename,
    ),
    spec(
        "delete",
        &[],
        Category::Session,
        "Delete a saved session",
        Some("[id]"),
        true,
        None,
        false,
        run_delete,
    ),
    spec(
        "quit",
        &["exit"],
        Category::Session,
        "Leave Ryter",
        None,
        false,
        Some("Ctrl+D"),
        false,
        |_, _| Action::Quit,
    ),
    // Model & providers
    spec(
        "models",
        &["model"],
        Category::Model,
        "Choose models: one for every mode, or one each for plan and build",
        Some("[id]"),
        true,
        None,
        false,
        run_models,
    ),
    spec(
        "effort",
        &[],
        Category::Model,
        ryter_app::effort::SUMMARY,
        Some("<level> [session]"),
        false,
        None,
        false,
        run_effort,
    ),
    spec(
        "provider",
        &["providers", "connections"],
        Category::Model,
        "Switch or add a connection, set API keys",
        Some("[use <name> | set-key [name]]"),
        true,
        None,
        false,
        run_provider,
    ),
    spec(
        "build",
        &[],
        Category::Hats,
        "Build mode: make changes in your files",
        None,
        false,
        None,
        false,
        |_, _| Action::SetMode(ryter_core::Role::Build),
    ),
    spec(
        "plan",
        &[],
        Category::Hats,
        "Plan mode: read and propose, change nothing",
        None,
        false,
        None,
        false,
        |_, _| Action::SetMode(ryter_core::Role::Plan),
    ),
    spec(
        "auto",
        &[],
        Category::Hats,
        "Auto mode: plan and build on its own, working down a todo list",
        None,
        false,
        None,
        false,
        |_, _| Action::SetAuto,
    ),
    spec(
        "undo",
        &[],
        Category::Session,
        "Put back what the last build turn changed; your own edits stay",
        Some("/undo [force]"),
        false,
        None,
        false,
        |_, args| Action::Undo {
            force: args.trim() == "force",
        },
    ),
    spec(
        "redo",
        &[],
        Category::Session,
        "Reverse the last /undo",
        Some("/redo [force]"),
        false,
        None,
        false,
        |_, args| Action::Redo {
            force: args.trim() == "force",
        },
    ),
    spec(
        "rewind",
        &[],
        Category::Session,
        "Go back to before a turn of yours: the conversation, the files or both (Esc Esc)",
        Some("/rewind [turn [both|conversation|files] [force]]"),
        true,
        Some("Esc Esc"),
        false,
        run_rewind,
    ),
    spec(
        "fork",
        &[],
        Category::Session,
        "Go on in a copy of this session, whole or from before a turn; this one stays as it is",
        Some("/fork [turn]"),
        false,
        None,
        false,
        run_fork,
    ),
    spec(
        "export",
        &[],
        Category::Session,
        "Write this session to ~/.ryter/exports as markdown or json",
        Some("/export [md|json]"),
        false,
        None,
        false,
        run_export,
    ),
    spec(
        "checkpoints",
        &[],
        Category::Session,
        "The checkpoints build turns took, with what changed since each",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Checkpoints),
    ),
    spec(
        "stop",
        &[],
        Category::Session,
        "Stop the product Ryter started, with the project's own stop command",
        None,
        false,
        None,
        false,
        |_, _| Action::StopProduct,
    ),
    spec(
        "benchmark",
        &["bench"],
        Category::Model,
        "Run the bench's tasks on a model and see tasks solved per dollar",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Benchmark),
    ),
    spec(
        "changes",
        &["diff"],
        Category::Session,
        "What changed, file by file, with diffs; undo one file",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Changes),
    ),
    spec(
        "commit",
        &[],
        Category::Session,
        "Commit your changes with a drafted message and a receipt",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Commit),
    ),
    spec(
        "copy",
        &[],
        Category::Session,
        "Copy the model's last reply, or the nth from the end, to the clipboard",
        Some("/copy [n]"),
        false,
        None,
        false,
        run_copy,
    ),
    spec(
        "attach",
        &[],
        Category::Session,
        "Send an image or PDF with your next message (^v pastes one from the clipboard)",
        Some("/attach <path>"),
        false,
        Some("Ctrl+V"),
        false,
        run_attach,
    ),
    spec(
        "cancel",
        &[],
        Category::Session,
        "Stop the in-flight turn",
        None,
        false,
        Some("Esc"),
        false,
        |_, _| Action::Cancel,
    ),
    // Context
    spec(
        "context",
        &[],
        Category::Context,
        "Inspect window use, message counts, largest contributors",
        None,
        true,
        None,
        false,
        |_, _| Action::Many(vec![Action::Context, Action::OpenPanel(PanelId::Context)]),
    ),
    spec(
        "compact",
        &[],
        Category::Context,
        ryter_app::wording::COMPACT_SUMMARY,
        None,
        false,
        None,
        false,
        |_, _| Action::Compact,
    ),
    spec(
        "btw",
        &[],
        Category::Context,
        ryter_app::wording::BTW_SUMMARY,
        Some("/btw <question>"),
        false,
        None,
        false,
        run_btw,
    ),
    spec(
        "spend",
        // `/budget` was the spend limits' command until 0.56.2; the habit
        // lands on what is spent.
        &["budget"],
        Category::Context,
        "Spend by mode, connection, and turn",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Spend),
    ),
    // Configuration
    spec(
        "settings",
        &[],
        Category::Config,
        "Rounds a turn, sandbox, inbound MCP, web, updates, the screen",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Settings),
    ),
    spec(
        "theme",
        &[],
        Category::Config,
        "Switch and preview themes",
        Some("[name]"),
        true,
        None,
        false,
        run_theme,
    ),
    spec(
        "tools",
        &[],
        Category::Config,
        "Tool permission mode for this session",
        Some("[ask|always|yolo]"),
        true,
        None,
        false,
        run_tools,
    ),
    spec(
        "permissions",
        &[],
        Category::Config,
        "Durable allow/ask/deny bash rules from the TUI",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Permissions),
    ),
    spec(
        "ask",
        &[],
        Category::Config,
        "Tools: confirm destructive calls",
        None,
        false,
        None,
        true,
        |_, _| Action::SetTools {
            mode: ryter_core::ToolsMode::Ask,
        },
    ),
    spec(
        "always",
        &[],
        Category::Config,
        "Tools: auto-approve",
        None,
        false,
        None,
        true,
        |_, _| Action::SetTools {
            mode: ryter_core::ToolsMode::Always,
        },
    ),
    spec(
        "yolo",
        &[],
        Category::Config,
        "Tools: a yes to every question, outside the project too",
        None,
        false,
        None,
        true,
        |_, _| Action::SetTools {
            mode: ryter_core::ToolsMode::Yolo,
        },
    ),
    // Extensions
    spec(
        "mcp",
        &[],
        Category::Extensions,
        "Inbound and outbound MCP servers, tokens, client links",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Mcp),
    ),
    spec(
        "skills",
        &[],
        Category::Extensions,
        "Browse, run, create, and remove skills and user commands",
        Some("[name args]"),
        true,
        None,
        false,
        run_skills,
    ),
    spec(
        "rules",
        &[],
        Category::Extensions,
        "Your rules for every project and for this one",
        Some("[what to remember]"),
        true,
        None,
        false,
        run_rules,
    ),
    spec(
        "hooks",
        &[],
        Category::Extensions,
        "Lifecycle hooks",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Hooks),
    ),
    // Help & diagnostics
    spec(
        "help",
        &["?"],
        Category::Help,
        "Keymap and command reference",
        None,
        true,
        Some("F1"),
        false,
        |_, _| Action::OpenPanel(PanelId::Help),
    ),
    spec(
        "doctor",
        &[],
        Category::Help,
        "Environment, keys, sandbox, and provider checks",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Doctor),
    ),
    spec(
        "update",
        &[],
        Category::Help,
        "Install a newer release of Ryter now, as `ryter update` does",
        None,
        false,
        None,
        false,
        |_, _| Action::UpdateNow,
    ),
];

/// Find a spec by name or alias.
pub fn find(name: &str) -> Option<&'static CommandSpec> {
    let n = name.trim().trim_start_matches('/').to_ascii_lowercase();
    COMMANDS
        .iter()
        .find(|c| c.name == n || c.aliases.iter().any(|a| *a == n))
}

/// Run a finished slash line (leading slash optional). Built-ins win over
/// user commands (`R-PAL-18`).
/// `/attach <path>`: the file onto the tray beside the prompt.
fn run_attach(view: &mut View, rest: &str) -> Action {
    let rest = rest.trim();
    if rest.is_empty() {
        view.warn("/attach <path> · an image (PNG, JPEG, GIF, WebP) or a PDF; ^v pastes an image from the clipboard");
        return Action::None;
    }
    let dir = view.attach_dir();
    // Quotes, `file://`, `\ ` and `~/` as a pasted path has them; a file
    // of another kind is still tried, so its refusal says why.
    let path = ryter_app::attach::pasted_path(rest, &dir).unwrap_or_else(|| {
        let p = std::path::PathBuf::from(rest);
        if p.is_absolute() { p } else { dir.join(p) }
    });
    attach(view, &path);
    Action::None
}

/// Put the file at `path` on the tray and say so, or say why not: `/attach`
/// and a pasted or dropped path.
pub fn attach(view: &mut View, path: &std::path::Path) {
    match view.attachments.attach_path(path) {
        Ok(a) => {
            let line = View::attachment_line(a);
            view.flash(format!("attached {line}"));
        }
        Err(e) => view.warn(e),
    }
}

pub fn run_command(view: &mut View, raw: &str) -> Action {
    let raw = raw.trim().trim_start_matches('/');
    let (cmd, rest) = raw
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .unwrap_or((raw, ""));
    if cmd.is_empty() {
        return Action::None;
    }
    if let Some(spec) = find(cmd) {
        view.note_recent(spec.name);
        return (spec.run)(view, rest);
    }
    // Removed commands' names, then the user's commands and skills: read
    // as every other way in reads them (ryter-app's `slash`).
    match ryter_app::slash::resolve(&view.catalog, &format!("/{raw}")) {
        Slash::Run(e) => {
            view.note_recent(cmd);
            run_expansion(view, e)
        }
        Slash::Removed(hint) => {
            view.warn(hint);
            Action::None
        }
        // A prompt from an MCP server: the worker gets its text.
        Slash::McpPrompt(call) => {
            view.note_recent(cmd);
            view.submit_mcp_prompt(call)
        }
        // The window's own (`/open`).
        Slash::BuiltIn { name, .. } => {
            view.warn(format!(
                "/{name} is the window's; the terminal has no /{name}"
            ));
            Action::None
        }
        // The first word isn't a command's name (`/etc/hosts is wrong`):
        // an ordinary message, as the window, `-p` and inbound send it.
        Slash::Text => {
            let line = format!("/{raw}");
            view.submit_user(line.clone(), line)
        }
        Slash::Unknown(_) => {
            view.warn(ryter_app::slash::unknown(cmd));
            Action::None
        }
    }
}

/// Send a user command or skill, with its notices said first.
pub fn run_expansion(view: &mut View, e: Expansion) -> Action {
    for n in e.notices {
        view.system(n);
    }
    view.submit_user(e.shown, e.prompt)
}

fn run_new(view: &mut View, _rest: &str) -> Action {
    if view.has_content() {
        view.panels.push(Box::new(Confirm::new(
            "new session",
            "start a fresh session? the current one stays saved on disk.",
            Action::New,
        )));
        Action::None
    } else {
        Action::New
    }
}

/// `/copy [n]`: the model's nth-last reply (1, the last, by default) as
/// it wrote it, markdown and all, onto the clipboard, and a line saying
/// which and how long.
fn run_copy(view: &mut View, rest: &str) -> Action {
    let back = match rest.trim() {
        "" => 1,
        n => match n.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => {
                view.warn("/copy takes how many replies back: /copy, /copy 2");
                return Action::None;
            }
        },
    };
    match reply_back(view, back) {
        Ok(text) => {
            let lines = text.lines().count().max(1);
            view.system(ryter_app::wording::copied_reply(back, lines));
            Action::Clipboard(text)
        }
        Err(e) => {
            view.warn(e);
            Action::None
        }
    }
}

/// The text of the model's reply `back` from the end (1 is the last):
/// what it said, not a step that only called tools.
pub fn reply_back(view: &View, back: usize) -> Result<String, String> {
    let replies: Vec<&str> = view
        .messages
        .iter()
        .filter(|m| matches!(m.kind, crate::chat::MessageKind::Assistant { .. }))
        .map(|m| m.body.trim())
        .filter(|b| !b.is_empty())
        .collect();
    replies
        .len()
        .checked_sub(back.max(1))
        .map(|i| replies[i].to_string())
        .ok_or_else(|| ryter_app::wording::no_reply_to_copy(back, replies.len()))
}

fn run_btw(view: &mut View, rest: &str) -> Action {
    let question = rest.trim();
    if view.busy {
        view.warn(ryter_app::wording::BTW_BUSY);
        Action::None
    } else if question.is_empty() {
        view.warn(ryter_app::wording::BTW_EMPTY);
        Action::None
    } else {
        Action::Btw(question.to_string())
    }
}

fn run_sessions(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Browse))
    } else {
        Action::Resume(rest.to_string())
    }
}

/// `/rewind` opens the picker; `/rewind 3 files force` rewinds at once,
/// which is how a rewind refused over your edits is forced by hand.
fn run_rewind(view: &mut View, rest: &str) -> Action {
    if view.busy {
        view.warn("wait for the turn to finish before rewinding, or stop it with esc");
        return Action::None;
    }
    let mut words = rest.split_whitespace();
    let Some(first) = words.next() else {
        return Action::OpenPanel(PanelId::Rewind);
    };
    let Ok(turn) = first.trim_start_matches('#').parse::<u64>() else {
        view.warn(format!("/rewind takes a turn's number, not {first}"));
        return Action::None;
    };
    let mut scope = ryter_core::rewind::RewindScope::Both;
    let mut force = false;
    for w in words {
        if w == "force" {
            force = true;
            continue;
        }
        match w.parse() {
            Ok(s) => scope = s,
            Err(e) => {
                view.warn(e.to_string());
                return Action::None;
            }
        }
    }
    Action::Rewind { turn, scope, force }
}

fn run_fork(view: &mut View, rest: &str) -> Action {
    let rest = rest.trim();
    if rest.is_empty() {
        return Action::Fork {
            id: None,
            upto: None,
        };
    }
    match rest.trim_start_matches('#').parse::<u64>() {
        Ok(n) => Action::Fork {
            id: None,
            upto: Some(n),
        },
        Err(_) => {
            view.warn(format!("/fork takes a turn's number, not {rest}"));
            Action::None
        }
    }
}

fn run_export(view: &mut View, rest: &str) -> Action {
    match rest.parse() {
        Ok(format) => Action::Export { id: None, format },
        Err(e) => {
            view.warn(e.to_string());
            Action::None
        }
    }
}

fn run_rename(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Rename))
    } else {
        Action::RenameSession(rest.to_string())
    }
}

fn run_delete(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Delete))
    } else {
        Action::DeleteSession(rest.to_string())
    }
}

/// `/effort <level> [session]` (0.77.0); alone, what is chosen and how
/// to choose.
fn run_effort(view: &mut View, rest: &str) -> Action {
    if rest.trim().is_empty() {
        view.system(
            view.effort_status()
                .unwrap_or_else(|| ryter_app::effort::NONE_CHOSEN.to_string()),
        );
        view.system(format!("Usage: {}", ryter_app::effort::USAGE));
        return Action::None;
    }
    match ryter_app::effort::parse(rest) {
        Ok((scope, choice)) => Action::SetEffort { scope, choice },
        Err(e) => {
            view.warn(e);
            Action::None
        }
    }
}

/// `/model` alone opens the picker; `/model <id>` sets every mode to the
/// id, the rest of the line whole: an id may have spaces in it
/// (`/model Qwen 3 8B Instruct`). Checked as the picker's typed id is.
fn run_models(view: &mut View, rest: &str) -> Action {
    if rest.trim().is_empty() {
        return Action::OpenPanel(PanelId::Models);
    }
    match ryter_app::typed_model_id(rest) {
        Ok(model) => Action::SetModel {
            connection: None,
            model,
        },
        Err(why) => {
            view.warn(format!("That model wasn't chosen: {why}."));
            Action::None
        }
    }
}

fn run_provider(view: &mut View, rest: &str) -> Action {
    let rest = rest.trim();
    if rest.is_empty() {
        return Action::OpenPanel(PanelId::Providers);
    }
    let (sub, arg) = rest
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim()))
        .unwrap_or((rest, ""));
    match sub {
        "use" => {
            if arg.is_empty() {
                view.warn("usage: /provider use <name>");
                Action::None
            } else {
                Action::UseConnection(arg.to_string())
            }
        }
        "set-key" | "setkey" | "key" => {
            let name = if arg.is_empty() {
                view.connection.clone()
            } else {
                arg.to_string()
            };
            Action::BeginSetKey(name)
        }
        "list" => {
            for c in &view.connections.clone() {
                let mark = if c.name == view.connection {
                    "●"
                } else {
                    "○"
                };
                let key = if c.has_key { "key set" } else { "no key" };
                view.system(format!("{mark} {}  {}  {}  {key}", c.name, c.kind, c.model));
            }
            Action::None
        }
        other => Action::UseConnection(other.to_string()),
    }
}

fn run_theme(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Theme)
    } else {
        Action::SetTheme(rest.to_string())
    }
}

fn run_tools(_view: &mut View, rest: &str) -> Action {
    match ryter_core::ToolsMode::parse(rest) {
        Some(mode) => Action::SetTools { mode },
        None => Action::OpenPanel(PanelId::Tools),
    }
}

/// `/rules` opens the panel. `/rules <what to remember>` hands that to the
/// model with the built-in `rules` skill, which saves it only after the
/// user has seen the change and said yes.
fn run_rules(view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        return Action::OpenPanel(PanelId::Rules);
    }
    match ryter_app::slash::run(&view.catalog, "rules", rest) {
        Some(e) => run_expansion(view, e),
        None => Action::OpenPanel(PanelId::Rules),
    }
}

fn run_skills(view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        return Action::OpenPanel(PanelId::Skills);
    }
    let (name, args) = rest
        .split_once(char::is_whitespace)
        .map(|(n, a)| (n, a.trim()))
        .unwrap_or((rest, ""));
    match ryter_app::slash::run(&view.catalog, name, args) {
        Some(e) => run_expansion(view, e),
        None => Action::OpenPanel(PanelId::Skills),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// `/rules` opens the panel; `/rules <what to remember>` gives that to
    /// the model with the built-in skill, as it did before the panel.
    #[test]
    fn rules_opens_the_panel_or_runs_the_skill() {
        let home = tempfile::TempDir::new().unwrap();
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.catalog = ryter_core::load_catalog(home.path(), None, false);
        assert!(matches!(
            run_rules(&mut v, ""),
            Action::OpenPanel(PanelId::Rules)
        ));
        let sent = run_rules(&mut v, "always answer in British spelling");
        assert!(!matches!(sent, Action::OpenPanel(_)), "{sent:?}");
        assert!(v.busy, "a turn was started");
        // The palette lists the command once, not the skill beside it.
        let listed = crate::palette::entries(&v)
            .iter()
            .filter(|e| e.name == "rules")
            .count();
        assert_eq!(listed, 1);
    }

    /// The shared list of built-ins (ryter-app's `slash::BUILT_IN`) is
    /// this palette's names and aliases, and the window's `/open`: what
    /// `-p`, inbound MCP and the window refuse to hand a user command.
    #[test]
    fn the_shared_built_in_list_is_this_palettes() {
        let mine: Vec<&str> = COMMANDS
            .iter()
            .flat_map(|c| std::iter::once(c.name).chain(c.aliases.iter().copied()))
            .collect();
        for n in &mine {
            assert!(ryter_app::slash::BUILT_IN.contains(n), "/{n} missing");
        }
        for n in ryter_app::slash::BUILT_IN {
            assert!(mine.contains(n) || *n == "open", "/{n} is no TUI command");
        }
    }

    /// `~/.ryter/commands/tidy.md` runs as `/tidy x`; a user command named
    /// `review` never runs: `/review` says the audit mode is gone.
    #[test]
    fn a_user_command_runs_and_review_is_the_removed_hint() {
        let home = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(home.path().join("commands")).unwrap();
        std::fs::write(home.path().join("commands/tidy.md"), "Tidy $ARGUMENTS.\n").unwrap();
        std::fs::write(home.path().join("commands/review.md"), "mine\n").unwrap();
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.catalog = ryter_core::load_catalog(home.path(), None, false);
        let a = run_command(&mut v, "/tidy x");
        assert_eq!(a, Action::Submit("Tidy x.\n".into()));
        assert!(v.busy);
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.catalog = ryter_core::load_catalog(home.path(), None, false);
        assert_eq!(run_command(&mut v, "/review"), Action::None);
        assert!(!v.busy, "nothing was sent");
        let said = crate::draw::render_to_string(&v, 160, 30);
        assert!(
            said.contains("went with the audit and scribe modes"),
            "{said}"
        );
    }

    /// `/init` starts a turn with the built-in skill, read by ryter-app's
    /// `slash` as the window reads it, and the palette lists it.
    #[test]
    fn init_runs_the_built_in_skill() {
        let home = tempfile::TempDir::new().unwrap();
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.catalog = ryter_core::load_catalog(home.path(), None, false);
        let Action::Submit(prompt) = run_command(&mut v, "/init") else {
            panic!("a turn is started");
        };
        assert!(prompt.starts_with("# Skill: init"), "{prompt}");
        assert!(v.busy);
        assert!(crate::palette::entries(&v).iter().any(|e| e.name == "init"));
    }

    /// A slash line whose first word is no command's name is a message, as
    /// every other way in reads it; a name that is no command is unknown.
    #[test]
    fn a_path_is_a_message_and_a_stray_name_is_unknown() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        let a = run_command(&mut v, "/etc/hosts is wrong, why?");
        assert_eq!(a, Action::Submit("/etc/hosts is wrong, why?".into()));
        assert!(v.busy);
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        assert_eq!(run_command(&mut v, "/tdy"), Action::None);
        assert!(!v.busy, "nothing was sent");
        let said = crate::draw::render_to_string(&v, 160, 30);
        assert!(said.contains("/tdy"), "{said}");
    }

    #[test]
    fn specs_are_described_unique_and_reachable() {
        let mut names: HashSet<&str> = HashSet::new();
        for c in COMMANDS {
            assert!(!c.description.is_empty(), "/{} has no description", c.name);
            assert!(names.insert(c.name), "duplicate name /{}", c.name);
            for a in c.aliases {
                assert!(names.insert(a), "duplicate alias /{a} on /{}", c.name);
            }
        }
        // Every non-hidden spec is reachable from an empty palette filter.
        for c in COMMANDS.iter().filter(|c| !c.hidden) {
            assert!(
                crate::palette::matcher::score("", c.name, c.aliases, c.description, false)
                    .is_some()
            );
            assert!(find(c.name).is_some());
        }
    }
}
