//! Commands as data (`R-PAL-19`). `/help` and the palette are generated from here.

use crate::action::{Action, PanelId, SessionsMode};
use crate::panel::modal::Confirm;
use crate::view::View;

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
        "Choose models: one for every mode, or one each for plan, build, audit and scribe",
        Some("[id]"),
        true,
        None,
        false,
        run_models,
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
        "scribe",
        &["docs"],
        Category::Hats,
        "Scribe mode: write documentation only, change no code",
        None,
        false,
        None,
        false,
        |_, _| Action::SetMode(ryter_core::Role::Scribe),
    ),
    spec(
        "review",
        &[],
        Category::Session,
        "/review is /audit now: the audit mode audits your uncommitted changes",
        None,
        false,
        None,
        true,
        |view, _| {
            view.system("/review is /audit now · the audit mode audits the uncommitted changes");
            Action::ReviewNow
        },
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
        "audit",
        &["second", "second-opinion"],
        Category::Hats,
        "The audit mode audits your uncommitted changes now, against the approved plan",
        None,
        false,
        None,
        false,
        |_, _| Action::ReviewNow,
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
        "Summarize and shrink the transcript",
        None,
        false,
        None,
        false,
        |_, _| Action::Compact,
    ),
    spec(
        "spend",
        &[],
        Category::Context,
        "Spend by mode, connection, and turn",
        None,
        true,
        None,
        false,
        |_, _| Action::OpenPanel(PanelId::Spend),
    ),
    spec(
        "budget",
        &[],
        Category::Context,
        "A budget for this session: Ryter asks when spend reaches it",
        Some("[amount|+amount|off]"),
        true,
        None,
        false,
        run_budget,
    ),
    // Configuration
    spec(
        "settings",
        &[],
        Category::Config,
        "Budget, audit limit, sandbox, inbound MCP, web, updates, the screen",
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
        "auto",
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
    if let Some(expanded) = view.catalog.expand(cmd, rest) {
        view.note_recent(cmd);
        let shown = if rest.is_empty() {
            format!("/{cmd}")
        } else {
            format!("/{cmd} {rest}")
        };
        return view.submit_user(shown, expanded);
    }
    // The test hat's command, for someone who had it in their hands.
    if cmd == "test" {
        view.warn(
            "/test went with the test mode · the build mode starts the product (run_project) \
             and runs its tests, build, check, lint and format, /audit checks the work",
        );
        return Action::None;
    }
    // Crew mode's commands, for someone who had them in their hands.
    if matches!(cmd, "crew" | "crews" | "solo" | "agents" | "auditor") {
        view.warn(format!(
            "/{cmd} was part of crew mode, which was removed · the plan, build and audit modes \
             do the work now (Tab) · /models gives each mode its model"
        ));
        return Action::None;
    }
    view.warn(format!("unknown command /{cmd}"));
    Action::None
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

fn run_sessions(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Browse))
    } else {
        Action::Resume(rest.to_string())
    }
}

fn run_rename(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Rename))
    } else {
        Action::RenameSession(rest.to_string())
    }
}

/// `/budget` opens the panel; `/budget 5`, `/budget +2`, and `/budget off`
/// change the cap directly.
fn run_budget(view: &mut View, rest: &str) -> Action {
    let arg = rest.trim().trim_start_matches('$');
    if arg.is_empty() {
        return Action::OpenPanel(PanelId::Budget);
    }
    if matches!(arg, "off" | "none" | "0") {
        return Action::SetBudget(0.0);
    }
    let (add, num) = match arg.strip_prefix('+') {
        Some(n) => (true, n.trim().trim_start_matches('$')),
        None => (false, arg),
    };
    match num.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => {
            // Raising a cap you just hit: add to what's set, or to what's spent
            // when nothing is.
            let base = if view.budget_usd > 0.0 {
                view.budget_usd
            } else {
                view.spend.unwrap_or(0.0)
            };
            Action::SetBudget(if add { base + v } else { v })
        }
        _ => {
            view.warn("usage: /budget [amount|+amount|off]   e.g. /budget 5, /budget +2");
            Action::None
        }
    }
}

fn run_delete(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Sessions(SessionsMode::Delete))
    } else {
        Action::DeleteSession(rest.to_string())
    }
}

fn run_models(_view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        Action::OpenPanel(PanelId::Models)
    } else {
        Action::SetModel {
            connection: None,
            model: rest.to_string(),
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

/// Built-in commands that are the way in to a skill of the same name:
/// the palette lists the command, and not the skill a second time.
pub const FRONTS_SKILL: &[&str] = &["rules"];

/// `/rules` opens the panel. `/rules <what to remember>` hands that to the
/// model with the built-in `rules` skill, which saves it only after the
/// user has seen the change and said yes.
fn run_rules(view: &mut View, rest: &str) -> Action {
    if rest.is_empty() {
        return Action::OpenPanel(PanelId::Rules);
    }
    match view.catalog.expand("rules", rest) {
        Some(expanded) => view.submit_user(format!("/rules {rest}"), expanded),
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
    match view.catalog.expand(name, args) {
        Some(expanded) => {
            let shown = if args.is_empty() {
                format!("/{name}")
            } else {
                format!("/{name} {args}")
            };
            view.submit_user(shown, expanded)
        }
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

    #[test]
    fn budget_sets_raises_and_turns_off() {
        let mut v = View::new("c".into(), "m".into(), "/tmp".into());
        v.budget_usd = 5.0;
        v.spend = Some(5.2);
        let set = |v: &mut View, arg: &str| match run_budget(v, arg) {
            Action::SetBudget(x) => Some(x),
            _ => None,
        };
        assert_eq!(set(&mut v, "10"), Some(10.0));
        assert_eq!(set(&mut v, "$2.50"), Some(2.5));
        assert_eq!(set(&mut v, "+2"), Some(7.0), "raise the cap you hit");
        assert_eq!(set(&mut v, "off"), Some(0.0));
        assert_eq!(set(&mut v, "-3"), None);
        assert_eq!(set(&mut v, "lots"), None);
        assert!(v.messages.last().unwrap().body.contains("usage: /budget"));
        // With no cap, "+2" means two more than already spent.
        v.budget_usd = 0.0;
        assert_eq!(set(&mut v, "+2"), Some(7.2));
        // Bare `/budget` opens the panel.
        assert_eq!(run_budget(&mut v, ""), Action::OpenPanel(PanelId::Budget));
    }
}
